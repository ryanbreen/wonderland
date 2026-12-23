use super::{leading_int, Bytes};
use bu_regex::{Options, Regex};

pub fn translit(input: &[u8], from: &[u8], to: &[u8]) -> Bytes {
    fn ranges(mut bytes: &[u8]) -> Bytes {
        let mut result = Vec::new();
        while !bytes.is_empty() {
            if let [start, b'-', stop, rest @ ..] = bytes {
                if start > stop {
                    result.extend((*stop..=*start).rev())
                } else {
                    result.extend(*start..=*stop)
                }
                bytes = rest;
            } else {
                result.push(bytes[0]);
                bytes = &bytes[1..];
            }
        }
        result
    }
    let mut table: [Option<u8>; 256] = std::array::from_fn(|n| Some(n as u8));
    let to = ranges(to);
    for (idx, &from) in ranges(from).iter().enumerate().rev() {
        table[from as usize] = to.get(idx).copied();
    }
    input.iter().filter_map(|&n| table[n as usize]).collect()
}

// Empty matches advance by one character or one invalid byte.
pub fn step(bytes: &[u8]) -> usize {
    let head = &bytes[..bytes.len().min(4)];
    let valid = std::str::from_utf8(head)
        .unwrap_or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()]).unwrap());
    valid.chars().next().map_or(1, char::len_utf8)
}

/// The syntax has no intervals, so a brace after a backslash is only a brace.
fn plain_braces(pattern: &[u8]) -> Bytes {
    let mut result = Vec::new();
    let mut input = pattern.iter().copied();
    let mut set = false;
    while let Some(c) = input.next() {
        match c {
            b'\\' if !set => match input.next() {
                Some(brace @ (b'{' | b'}')) => result.push(brace),
                Some(next) => result.extend([c, next]),
                None => result.push(c),
            },
            _ => {
                set = if set { c != b']' } else { c == b'[' };
                result.push(c);
            }
        }
    }
    result
}

pub fn regex(
    global: bool,
    text: &[u8],
    pat: &[u8],
    replacement: Option<&[u8]>,
    notes: &mut Vec<String>,
) -> Result<Bytes, String> {
    let re = Regex::new_bytes(
        &bu_regex::emacs(&plain_braces(pat)),
        Options {
            extended: false,
            ..Options::default()
        },
    )
    .map_err(|e| match e {
        bu_regex::Error::Parenthesis => {
            let count = |text: &[u8]| pat.windows(2).filter(|w| *w == text).count();
            if count(br"\)") > count(br"\(") {
                r"Unmatched ) or \)".into()
            } else {
                r"Unmatched ( or \(".into()
            }
        }
        bu_regex::Error::Escape => "Trailing backslash".into(),
        bu_regex::Error::Reference => "Invalid back reference".into(),
        bu_regex::Error::Repetition => "Invalid preceding regular expression".into(),
        bu_regex::Error::Bracket if pat.ends_with(b"[") => "Invalid regular expression".into(),
        bu_regex::Error::Bracket => "Unmatched [, [^, [:, [., or [=".into(),
        bu_regex::Error::Class => "Invalid character class name".into(),
        bu_regex::Error::Collation => "Invalid collation character".into(),
        bu_regex::Error::Range => "Invalid range end".into(),
        e => e.to_string(),
    })?;
    let mut result = Vec::new();
    let mut pos = 0;
    while let Some(groups) = re.captures_at_bytes(text, pos).map_err(|e| e.to_string())? {
        let hit = groups[0].as_ref().unwrap();
        if !global && replacement.is_none() {
            return Ok(super::decimal(hit.start));
        }
        if global {
            result.extend(&text[pos..hit.start]);
        }
        let mut tpl = replacement.unwrap_or_default().iter().copied();
        while let Some(c) = tpl.next() {
            if c != b'\\' {
                result.push(c);
                continue;
            }
            let next = tpl.next();
            if next == Some(b'0') {
                notes.push("\\0 will disappear, use \\& instead in replacements".into());
            }
            let n = match next {
                Some(b'&') => 0,
                Some(d @ b'0'..=b'9') => (d - b'0') as usize,
                Some(b) => {
                    result.push(b);
                    continue;
                }
                None => {
                    notes.push("trailing \\ ignored in replacement".into());
                    break;
                }
            };
            if n >= groups.len() {
                notes.push(format!("sub-expression {n} not present"));
            }
            if let Some(Some(span)) = groups.get(n) {
                result.extend(&text[span.clone()]);
            }
        }
        if !global {
            return Ok(result);
        }
        pos = hit.end;
        if hit.is_empty() {
            if pos == text.len() {
                break;
            }
            let step = step(&text[pos..]);
            result.extend(&text[pos..pos + step]);
            pos += step;
        }
    }
    if global {
        result.extend(&text[pos..]);
    } else if replacement.is_none() {
        result.extend(b"-1");
    }
    Ok(result)
}

/// A remark about a format, which -Q hides when it is a warning.
pub enum Note {
    Warning(Bytes),
    Plain(Bytes),
}
struct Values<'a> {
    rest: std::slice::Iter<'a, Bytes>,
    notes: Vec<Note>,
}
impl Values<'_> {
    fn note(&mut self, parts: &[&[u8]]) {
        self.notes.push(Note::Plain(parts.concat()));
    }
    /// Leave out leading blanks, and remark on them and on an empty value.
    fn next(&mut self) -> Option<&[u8]> {
        let value = self.rest.next()?.as_slice();
        let text = value.trim_ascii_start();
        if value.is_empty() {
            self.note(&[b"empty string treated as 0"]);
            return None;
        }
        if text.len() < value.len() {
            self.note(&[b"leading whitespace ignored"]);
        }
        Some(text)
    }
    fn int(&mut self) -> i64 {
        let Some(text) = self.next().map(<[u8]>::to_vec) else {
            return 0;
        };
        let (value, rest) = leading_int(&text);
        if !rest.is_empty() {
            self.note(&[b"non-numeric argument ", &text]);
        } else if std::str::from_utf8(&text).is_ok_and(|s| s.parse::<i32>().is_err()) {
            self.note(&[b"numeric overflow detected"]);
        }
        value.into()
    }
    fn float(&mut self) -> f64 {
        let Some(text) = self.next().map(<[u8]>::to_vec) else {
            return 0.0;
        };
        let all = std::str::from_utf8(&text).unwrap_or_default();
        if let Some((value, used)) = bu_fmt::hex_prefix(all).filter(|v| v.1 == all.len()) {
            let _ = used;
            return value;
        }
        // The longest prefix that is a number counts.
        let found = (1..=all.len())
            .rev()
            .filter_map(|n| all.get(..n))
            .find_map(|s| Some((s.len(), s.parse::<f64>().ok()?)));
        let (used, value) = found.unwrap_or((0, 0.0));
        if used < text.len() {
            self.note(&[b"non-numeric argument ", &text]);
        } else if value.is_infinite() && text.iter().any(u8::is_ascii_digit) {
            self.note(&[b"numeric overflow detected"]);
        }
        value
    }
}

/// Expand a format as printf(3) does, with values taken from macro arguments.
pub fn format(whole: &[u8], args: &[Bytes]) -> (Bytes, Vec<Note>) {
    let mut fmt = whole;
    let mut out = Vec::new();
    let mut values = Values {
        rest: args.iter(),
        notes: vec![],
    };
    while let Some((&c, rest)) = fmt.split_first() {
        fmt = rest;
        if c != b'%' {
            out.push(c);
            continue;
        }
        if let Some(rest) = fmt.strip_prefix(b"%") {
            out.push(b'%');
            fmt = rest;
            continue;
        }
        let count = fmt.iter().take_while(|b| b" +-0#".contains(b)).count();
        let mut flags = String::from_utf8_lossy(&fmt[..count]).into_owned();
        fmt = &fmt[count..];
        let mut size = |fmt: &mut &[u8]| {
            if let Some(rest) = fmt.strip_prefix(b"*") {
                *fmt = rest;
                return values.int();
            }
            let (n, rest) = match fmt.first() {
                Some(b'0'..=b'9') => leading_int(fmt),
                _ => (0, *fmt),
            };
            *fmt = rest;
            n.into()
        };
        let width = size(&mut fmt);
        if width < 0 {
            flags.push('-');
        }
        let precision = match fmt.strip_prefix(b".") {
            None => None,
            Some(rest) => {
                fmt = rest;
                usize::try_from(size(&mut fmt)).ok()
            }
        };
        let (long, bits) = if let Some(rest) = fmt.strip_prefix(b"l") {
            (rest, 64)
        } else if let Some(rest) = fmt.strip_prefix(b"hh") {
            (rest, 8)
        } else if let Some(rest) = fmt.strip_prefix(b"h") {
            (rest, 16)
        } else {
            (fmt, 32)
        };
        let (kind, rest) = long.split_first().map_or((0, long), |(&k, r)| (k, r));
        let allowed: &[u8] = match kind {
            b'c' | b's' => b"-",
            b'd' | b'i' => b"-+ 0",
            b'u' => b"-0",
            b'o' | b'x' | b'X' => b"-0#",
            b'a' | b'A' | b'e' | b'E' | b'f' | b'F' | b'g' | b'G' => b"-+ 0#",
            _ => b"",
        };
        let known = !allowed.is_empty() && flags.bytes().all(|f| allowed.contains(&f));
        let short = matches!(kind, b'c' | b's') && bits != 32;
        let width = width.unsigned_abs();
        if !known || short || width > 1_000_000 || precision.is_some_and(|n| n > 1_000_000) {
            let what = [b"unrecognized specifier in `", whole, b"'"].concat();
            values.notes.push(Note::Warning(what));
            fmt = rest;
            continue;
        }
        fmt = rest;
        let mut spec = format!("%{flags}{width}");
        if let Some(n) = precision {
            spec.push_str(&format!(".{n}"));
        }
        let plain = match kind {
            b's' => {
                let value = values.rest.next().map(Vec::as_slice).unwrap_or_default();
                value[..precision.unwrap_or(value.len()).min(value.len())].to_vec()
            }
            b'c' => {
                if values.rest.len() == 0 {
                    vec![]
                } else {
                    vec![values.int() as u8]
                }
            }
            _ => {
                spec.push(kind.into());
                let value = if allowed == b"-+ 0#" {
                    let n = if values.rest.len() == 0 {
                        0.0
                    } else {
                        values.float()
                    };
                    n.to_string()
                } else {
                    let n = if values.rest.len() == 0 {
                        0
                    } else {
                        values.int()
                    };
                    match (matches!(kind, b'd' | b'i'), bits) {
                        (true, 8) => (n as i8).to_string(),
                        (true, 16) => (n as i16).to_string(),
                        (true, _) => n.to_string(),
                        (false, 8) => (n as u8).to_string(),
                        (false, 16) => (n as u16).to_string(),
                        (false, 32) => (n as u32).to_string(),
                        (false, _) => (n as u64).to_string(),
                    }
                };
                out.extend(bu_fmt::number(&spec, &value).unwrap_or_default().bytes());
                continue;
            }
        };
        let fill = (width as usize).saturating_sub(plain.len());
        let left = flags.contains('-');
        if !left {
            out.resize(out.len() + fill, b' ');
        }
        out.extend(plain);
        if left {
            out.resize(out.len() + fill, b' ');
        }
    }
    (out, values.notes)
}
