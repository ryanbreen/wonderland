use super::{report_error, Format, Job, Result};
use bu_diff::Diff;
use std::{borrow::Cow, io::Write, ops::Range, os::unix::fs::MetadataExt};

use std::{
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};
fn label(file: &Path, context: bool, zone: &bu_time::Zone) -> std::ffi::OsString {
    let m = std::fs::metadata(file).ok();
    let stdin = file == Path::new("-");
    let path = super::header_path(file.as_os_str().as_bytes());
    let mut file = std::ffi::OsString::from_vec(path.into_owned());
    let now = if stdin {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
    } else {
        None
    };
    let stamp = bu_time::Timestamp::new(
        now.map_or_else(
            || m.as_ref().map_or(0, |s| s.mtime()),
            |t| t.as_secs() as i64,
        ),
        now.map_or_else(
            || m.as_ref().map_or(0, |s| s.mtime_nsec() as u32),
            |t| t.subsec_nanos(),
        ),
    );
    // Context output has the traditional date in the POSIX locale only.
    let format = if context && super::posix_locale("LC_TIME") {
        "%a %b %e %T %Y"
    } else {
        "%Y-%m-%d %H:%M:%S.%N %z"
    };
    if let Ok(s) = stamp.and_then(|t| zone.format(t, format)) {
        file.push(format!("\t{s}"));
    }
    file
}
/// The group format that `-D name` gives to a kind of group.
pub(super) fn ifdef(kind: &str, name: &[u8]) -> Vec<u8> {
    match kind {
        "new" => [
            b"#ifdef ".as_slice(),
            name,
            b"\n%>#endif /* ",
            name,
            b" */\n",
        ]
        .concat(),
        "old" => [
            b"#ifndef ".as_slice(),
            name,
            b"\n%<#endif /* ! ",
            name,
            b" */\n",
        ]
        .concat(),
        "changed" => [
            b"#ifndef ".as_slice(),
            name,
            b"\n%<#else /* ",
            name,
            b" */\n%>#endif /* ",
            name,
            b" */\n",
        ]
        .concat(),
        _ => b"%=".to_vec(),
    }
}
/// Report what is wrong with a --palette value. Its colors then stay off.
pub(super) fn check_palette(palette: &[u8]) -> bool {
    for entry in palette.split(|&b| b == b':').filter(|e| !e.is_empty()) {
        let key = match entry {
            [a, b, b'=', ..] => [*a, *b],
            _ => {
                report_error(b"unparsable value for --palette");
                return false;
            }
        };
        if ![b"rs", b"hd", b"ad", b"de", b"ln"].contains(&&key) {
            report_error(&[b"unrecognized prefix: ".as_slice(), &key].concat());
            report_error(b"unparsable value for --palette");
            return false;
        }
    }
    true
}
/// A line without the steps back that would go beyond its start.
fn steps(line: &[u8]) -> Cow<'_, [u8]> {
    if !line.contains(&8) {
        return line.into();
    }
    let mut out = Vec::new();
    let mut col = 0usize;
    for &c in line {
        col = match c {
            8 if col == 0 => continue,
            8 => col - 1,
            b'\t' => col + 8 - col % 8,
            _ => col + usize::from(c >= b' '),
        };
        out.push(c);
    }
    out.into()
}
/// The lines of each page of `text`, which holds 56. A form feed ends its line and its page,
/// with a newline after it, but adds no page to one that is full.
fn pages(mut text: &[u8]) -> Vec<Vec<Cow<'_, [u8]>>> {
    let mut pages = Vec::new();
    let mut full = false;
    while !text.is_empty() {
        let mut page = Vec::new();
        let mut feed = false;
        while !feed && page.len() < 56 && !text.is_empty() {
            let end = text.iter().position(|&c| c == b'\n' || c == 12);
            let at = end.unwrap_or(text.len());
            feed = text.get(at) == Some(&12);
            if at > 0 || !feed {
                page.push(steps(&text[..at]));
            } else if std::mem::take(&mut full) {
                feed = false;
            }
            let fed = text.get(at) == Some(&12) && text.get(at + 1) == Some(&b'\n');
            text = text.get(at + 1 + usize::from(fed)..).unwrap_or_default();
        }
        full = page.len() == 56;
        if feed || !page.is_empty() {
            pages.push(page);
        }
    }
    pages
}
fn color_prefix(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let rest = line.strip_prefix(b"\x1b[")?;
    let end = rest.iter().position(|&b| b == b'm')?;
    Some((&rest[..end], &rest[end + 1..]))
}
impl Job<'_> {
    /// The --palette code for a key, or the usual one.
    fn color_code<'a>(&'a self, key: &[u8], usual: &'a [u8]) -> &'a [u8] {
        self.raw("palette")
            .and_then(|p| {
                p.as_bytes()
                    .split(|&b| b == b':')
                    .rev()
                    .find_map(|entry| entry.strip_prefix(key)?.strip_prefix(b"="))
            })
            .unwrap_or(usual)
    }
    /// The time zone, which is read once.
    fn zone(&self) -> &bu_time::Zone {
        self.zone.get_or_init(|| {
            bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
                .unwrap_or_else(|_| bu_time::Zone::utc())
        })
    }
    pub(super) fn render(&self, d: &Diff, a: &Path, b: &Path) -> Vec<u8> {
        let mut out = vec![];
        if self.has("rcs") {
            for (l, r) in d.edits() {
                if !l.is_empty() {
                    writeln!(out, "d{} {}", l.start + 1, l.len()).unwrap()
                }
                if !r.is_empty() {
                    writeln!(out, "a{} {}", l.end, r.len()).unwrap();
                    out.extend_from_slice(d.lines(false).text(r));
                }
            }
            return out;
        }
        if self.has("ifdef") || self.p.options.iter().any(|o| o.name.ends_with("-format")) {
            let (mut i, mut j) = (0, 0);
            for (l, r) in d.edits() {
                self.group(d, i..l.start, j..r.start, true, &mut out);
                i = l.end;
                j = r.end;
                self.group(d, l, r, false, &mut out);
            }
            self.group(
                d,
                i..d.lines(true).len(),
                j..d.lines(false).len(),
                true,
                &mut out,
            );
            return out;
        }
        let mut labels = self
            .p
            .options
            .iter()
            .filter(|o| o.name == "label")
            .filter_map(|o| o.value)
            .map(|s| s.as_bytes().to_vec());
        let context = matches!(self.format, Format::Context(_));
        // The other formats do not name the files.
        let named = context || matches!(self.format, Format::Unified(_));
        let mut name = |file| match labels.next() {
            Some(label) => label,
            None if named => label(file, context, self.zone()).into_vec(),
            None => Vec::new(),
        };
        let (x, y) = (name(a), name(b));
        let raw = if let Format::SideBySide(w) = self.format {
            d.columns(
                w,
                self.has("left-column"),
                self.has("suppress-common-lines"),
                self.color,
                self.tab,
                self.has("expand-tabs"),
            )
        } else {
            d.render(self.format, [&x, &y], self.color)
                .expect("a script has complete lines")
        };
        let context = match self.format {
            Format::Context(n) | Format::Unified(n) => n,
            _ => 0,
        };
        // Nothing below changes what these leave as it is.
        let plain = !["suppress-blank-empty", "initial-tab", "expand-tabs"]
            .iter()
            .any(|name| self.has(name));
        if plain && !self.color && self.functions.is_empty() {
            return raw;
        }
        let mut starts = d.hunk_starts(context);
        for line in raw.split_inclusive(|&c| c == b'\n') {
            let mut line = line;
            let colored;
            // Columns put the reset after the newline, so before the next color.
            while let Some((code, body)) = color_prefix(line).filter(|_| self.color) {
                let key = match code {
                    b"31" => b"de",
                    b"32" => b"ad",
                    b"36" => b"ln",
                    b"1" => b"hd",
                    b"0" => b"rs",
                    _ => b"  ",
                };
                out.extend(b"\x1b[");
                out.extend_from_slice(self.color_code(key, code));
                out.push(b'm');
                line = body;
                if code != b"0" {
                    break;
                }
            }
            if let Some(text) = line.strip_suffix(b"\x1b[0m\n").filter(|_| self.color) {
                colored = [text, b"\x1b[", self.color_code(b"rs", b"0"), b"m\n"].concat();
                line = &colored;
            }
            let hunk = line.starts_with(b"@@ ") || line.starts_with(b"***************");
            if hunk && !self.functions.is_empty() {
                if let Some(start) = starts.next() {
                    if let Some(s) = d.lines(true).iter(0..start).rev().find(|s| {
                        self.functions.iter().any(|re| {
                            re.is_match_bytes(s.strip_suffix(b"\n").unwrap_or(s))
                                .unwrap_or(false)
                        })
                    }) {
                        out.extend_from_slice(line.strip_suffix(b"\n").unwrap_or(line));
                        out.push(b' ');
                        out.extend(s.iter().copied().take_while(|&c| c != b'\n').take(40));
                        out.push(b'\n');
                        continue;
                    }
                }
            }
            let prefix = match self.format {
                Format::Normal if line.starts_with(b"< ") || line.starts_with(b"> ") => 2,
                Format::Unified(_)
                    if !line.starts_with(b"--- ")
                        && !line.starts_with(b"+++ ")
                        && b"+- ".contains(&line[0]) =>
                {
                    1
                }
                Format::Context(_) if line.get(1) == Some(&b' ') && b" +-!".contains(&line[0]) => 2,
                _ => 0,
            };
            let data = &line[prefix..];
            let blank = || {
                data == b"\n"
                    || self.color
                        && data == [b"\x1b[", self.color_code(b"rs", b"0"), b"m\n"].concat()
            };
            if prefix > 0 && self.has("suppress-blank-empty") && blank() {
                if line[0] != b' ' {
                    out.push(line[0]);
                }
                out.extend_from_slice(data);
                continue;
            }
            let start = out.len();
            if prefix > 0 && self.has("initial-tab") {
                if prefix == 2 || line[0] != b' ' {
                    out.push(line[0]);
                }
                out.push(b'\t')
            } else {
                out.extend_from_slice(&line[..prefix])
            }
            let flag = (prefix == 2).then(|| out[start..].to_vec());
            if self.has("expand-tabs")
                && (prefix > 0 || matches!(self.format, Format::Ed | Format::ForwardEd))
            {
                self.expand_tabs(data, &flag.unwrap_or_default(), &mut out);
            } else {
                out.extend_from_slice(data)
            }
        }
        out
    }
    /// Write spaces for the tabs of a line. After a carriage return, which goes back over what
    /// stands before the line, `flag` is written again.
    fn expand_tabs(&self, line: &[u8], flag: &[u8], out: &mut Vec<u8>) {
        let mut col = 0;
        for (at, &c) in line.iter().enumerate() {
            if c == b'\t' {
                let pad = self.tab - col % self.tab;
                out.resize(out.len() + pad, b' ');
                col += pad;
            } else if c == b'\r' {
                out.push(c);
                if line.get(at + 1).is_some_and(|&next| next != b'\n') {
                    out.extend(flag);
                }
                col = 0;
            } else if c == 8 {
                // No step back goes beyond the start.
                if col > 0 {
                    out.push(c);
                    col -= 1;
                }
            } else {
                out.push(c);
                col += usize::from(c.is_ascii_graphic() || c == b' ');
            }
        }
    }
    pub(super) fn paginate(&self, bytes: &[u8], a: &[u8], b: &[u8]) -> Result<Vec<u8>> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "clock before epoch")?;
        let zone = self.zone();
        let date = bu_time::Timestamp::new(now.as_secs() as i64, 0)
            .and_then(|t| zone.format(t, "%Y-%m-%d %H:%M"))
            .map_err(|_| "invalid page date")?;
        let title = [self.header.as_slice(), b" ", a, b" ", b].concat();
        let width = if super::posix_locale("LC_CTYPE") {
            title.len()
        } else {
            bu_screen::columns(&title)
        };
        let mut out = Vec::new();
        for (i, page) in pages(bytes).iter().enumerate() {
            let label = format!("Page {}", i + 1);
            let gap = 72usize
                .saturating_sub(date.len() + width + label.len())
                .max(2);
            write!(out, "\n\n{date}").unwrap();
            out.resize(out.len() + gap / 2, b' ');
            out.extend(&title);
            out.resize(out.len() + gap - gap / 2, b' ');
            writeln!(out, "{label}\n\n").unwrap();
            for line in page {
                out.extend_from_slice(line);
                out.push(b'\n');
            }
            out.resize(out.len() + 61 - page.len(), b'\n');
        }
        Ok(out)
    }
    fn group(&self, d: &Diff, l: Range<usize>, r: Range<usize>, common: bool, out: &mut Vec<u8>) {
        if l.is_empty() && r.is_empty() {
            return;
        }
        let (key, default) = if common {
            ("unchanged", "%=")
        } else if l.is_empty() {
            ("new", "%>")
        } else if r.is_empty() {
            ("old", "%<")
        } else {
            ("changed", "%<%>")
        };
        let group = |kind: &str| {
            self.raw(&format!("{kind}-group-format"))
                .map(OsStrExt::as_bytes)
        };
        let conditional;
        let fmt = if let Some(name) = self.raw("ifdef").filter(|_| !common) {
            conditional = ifdef(key, name.as_bytes());
            conditional.as_slice()
        } else if key == "changed" && group(key).is_none() {
            conditional = [group("old").unwrap_or(b"%<"), group("new").unwrap_or(b"%>")].concat();
            &conditional
        } else {
            group(key)
                .or_else(|| if common { None } else { group("changed") })
                .unwrap_or(default.as_bytes())
        };
        let number = |c: u8| {
            let side = if c.is_ascii_uppercase() { &r } else { &l };
            Some(match c.to_ascii_lowercase() {
                b'f' => side.start + 1,
                b'l' => side.end,
                b'n' => side.len(),
                b'e' => side.start,
                b'm' => side.end + 1,
                _ => return None,
            })
        };
        expand(fmt, out, true, number, |c, out| {
            let (kind, old, range) = match c {
                b'<' => ("old", true, &l),
                b'>' => ("new", false, &r),
                b'=' => ("unchanged", true, &l),
                _ => return false,
            };
            let line = self
                .p
                .options
                .iter()
                .rev()
                .find(|o| o.name == "line-format" || o.name == format!("{kind}-line-format"))
                .and_then(|o| o.value.map(OsStrExt::as_bytes));
            for i in range.clone() {
                let mut expanded = Vec::new();
                let s = if self.has("expand-tabs") {
                    self.expand_tabs(&d.lines(old)[i], b"", &mut expanded);
                    &expanded
                } else {
                    &d.lines(old)[i]
                };
                let Some(line) = line else {
                    // Without a format of its own, each line is a whole one.
                    out.extend_from_slice(s);
                    if !s.ends_with(b"\n") {
                        out.push(b'\n');
                    }
                    continue;
                };
                let number = |c| (c == b'n').then_some(i + 1);
                expand(line, out, false, number, |c, out| {
                    match c {
                        b'L' => out.extend_from_slice(s),
                        b'l' => out.extend_from_slice(s.strip_suffix(b"\n").unwrap_or(s)),
                        _ => return false,
                    }
                    true
                });
            }
            true
        });
    }
}
/// Expand a line or group format into `out`. A `%` that starts no directive
/// stands for itself.
fn expand(
    fmt: &[u8],
    out: &mut Vec<u8>,
    conditions: bool,
    number: impl Fn(u8) -> Option<usize>,
    item: impl Fn(u8, &mut Vec<u8>) -> bool,
) {
    let mut rest = fmt;
    let mut branches: Vec<(bool, bool)> = Vec::new();
    let mut enabled = true;
    let mut skipped = Vec::new();
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        if let Some(&(parent, yes)) = branches.last() {
            if c == b':' {
                enabled = parent && !yes;
                continue;
            }
            if c == b')' {
                enabled = parent;
                branches.pop();
                continue;
            }
        }
        skipped.clear();
        let out = if enabled { &mut *out } else { &mut skipped };
        if c == b'%' {
            if let Some((yes, after)) = condition(tail, &number).filter(|_| conditions) {
                branches.push((enabled, yes));
                enabled &= yes;
                rest = after;
                continue;
            }
            if let Some(after) = directive(tail, out, &number, &item) {
                rest = after;
                continue;
            }
        }
        out.push(c);
    }
}
/// Take the leading digits. A number that is too large becomes the largest.
fn digits(s: &[u8]) -> (Option<usize>, &[u8]) {
    let end = s.iter().take_while(|b| b.is_ascii_digit()).count();
    let n = s[..end].iter().fold(0usize, |n, d| {
        n.saturating_mul(10).saturating_add(usize::from(d - b'0'))
    });
    ((end > 0).then_some(n), &s[end..])
}
/// Read `(A=B?`, where A and B are numbers or the letters that stand for one.
fn condition<'a>(s: &'a [u8], number: impl Fn(u8) -> Option<usize>) -> Option<(bool, &'a [u8])> {
    let operand = |s: &'a [u8], end: u8| {
        let (n, rest) = match digits(s) {
            (Some(n), rest) => (n, rest),
            (None, s) => (number(*s.first()?)?, &s[1..]),
        };
        Some((n, rest.strip_prefix(&[end])?))
    };
    let (a, rest) = operand(s.strip_prefix(b"(")?, b'=')?;
    let (b, rest) = operand(rest, b'?')?;
    Some((a == b, rest))
}
/// Print what follows a `%`, and return the text after it. `None` when it is
/// no directive.
fn directive<'a>(
    s: &'a [u8],
    out: &mut Vec<u8>,
    number: impl Fn(u8) -> Option<usize>,
    item: impl Fn(u8, &mut Vec<u8>) -> bool,
) -> Option<&'a [u8]> {
    let (&first, tail) = s.split_first()?;
    if first == b'%' {
        out.push(b'%');
        return Some(tail);
    }
    if first == b'c' {
        let (&c, rest) = tail.strip_prefix(b"'")?.split_first()?;
        let (c, rest) = if c == b'\\' {
            let octal = |b: &&u8| matches!(b, b'0'..=b'7');
            let end = rest.iter().take(3).take_while(octal).count();
            let c = rest[..end]
                .iter()
                .fold(0u8, |c, d| c.wrapping_mul(8) + (d - b'0'));
            ((end > 0).then_some(c)?, &rest[end..])
        } else {
            (c, rest)
        };
        let rest = rest.strip_prefix(b"'")?;
        out.push(c);
        return Some(rest);
    }
    if item(first, out) {
        return Some(tail);
    }
    // The flag for thousands changes nothing in the POSIX locale.
    let end = s.iter().take_while(|b| b"-'0".contains(b)).count();
    let (flags, s) = s.split_at(end);
    let left = flags.contains(&b'-');
    let zero = flags.contains(&b'0');
    let (width, s) = digits(s);
    let (precision, s) = match s.strip_prefix(b".") {
        Some(s) => {
            let (n, s) = digits(s);
            (Some(n.unwrap_or(0)), s)
        }
        None => (None, s),
    };
    let [radix, letter, rest @ ..] = s else {
        return None;
    };
    let (width, zeros) = (width.unwrap_or(0), precision.unwrap_or(0));
    if width > 65535 || zeros > 65535 {
        return None;
    }
    let n = number(*letter)?;
    let digits = match radix {
        b'd' | b'o' | b'x' | b'X' if precision == Some(0) && n == 0 => String::new(),
        b'd' => format!("{n:0zeros$}"),
        b'o' => format!("{n:0zeros$o}"),
        b'x' => format!("{n:0zeros$x}"),
        b'X' => format!("{n:0zeros$X}"),
        _ => return None,
    };
    match (left, zero && precision.is_none()) {
        (true, _) => write!(out, "{digits:<width$}"),
        (_, true) => write!(out, "{digits:0>width$}"),
        _ => write!(out, "{digits:>width$}"),
    }
    .unwrap();
    Some(rest)
}

#[test]
fn header_name_bytes() {
    let path = Path::new(std::ffi::OsStr::from_bytes(b"a\xff"));
    let utc = bu_time::Zone::utc();
    assert!(label(path, false, &utc).as_bytes().starts_with(b"a\xff\t"));
}
