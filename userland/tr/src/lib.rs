#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::process::ExitCode;

const HELP: &str = r#"Usage: tr [OPTION]... ARRAY1 [ARRAY2]
Translate bytes using paired arrays of literals, ranges, escapes and classes.
  -c, -C complement the first array   -d delete its members
  -s squeeze adjacent copies from the last array after processing
  -t stop translation at the shorter array
Use [:lower:] [:upper:] to capitalize, or [x*] to fill with x.
  --help  Show usage     --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("complement", Some('c'), Arg::Flag),
    Spec::new("", Some('C'), Arg::Flag),
    Spec::new("delete", Some('d'), Arg::Flag),
    Spec::new("squeeze-repeats", Some('s'), Arg::Flag),
    Spec::new("truncate-set1", Some('t'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

#[derive(Debug)]
struct Reported;
impl std::fmt::Display for Reported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid range")
    }
}
impl std::error::Error for Reported {}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("tr");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    // Options end at the first array, so that the second one can start with a dash.
    let parsed = match bu_opt::parse(OPTIONS, &args, true) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.report_help(HELP, 0),
            "version" => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed) {
        Ok(status) => status.into(),
        Err(e) if e.get_ref().is_some_and(|e| e.is::<Reported>()) => ExitCode::FAILURE,
        Err(e) => diag.error(e, 1),
    }
}

use bu_bytes::ByteSlice;
use bu_locale::Class::*;
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

fn byte(s: &mut &[u8]) -> u8 {
    let b = s[0];
    *s = &s[1..];
    if b != b'\\' || s.is_empty() {
        return b;
    }
    if matches!(s[0], b'0'..=b'7') {
        let mut n = 0u16;
        for _ in 0..3 {
            let Some(&d @ b'0'..=b'7') = s.first() else {
                break;
            };
            if n * 8 + u16::from(d - b'0') > 255 {
                break;
            }
            n = n * 8 + u16::from(d - b'0');
            *s = &s[1..];
        }
        return n as u8;
    }
    let escaped = s[0];
    *s = &s[1..];
    match escaped {
        b'a' => 7,
        b'b' => 8,
        b'f' => 12,
        b'n' => 10,
        b'r' => 13,
        b't' => 9,
        b'v' => 11,
        c => c,
    }
}

fn miscounted(count: &[u8]) -> io::Error {
    let count = bu_diag::option_value(std::ffi::OsStr::from_bytes(count));
    io::Error::other(format!("invalid repeat count ‘{count}’ in [c*n] construct"))
}

/// Say what in an array may not mean what its writer had in mind.
fn doubts(mut s: &[u8]) {
    while let Some(at) = s.iter().position(|&b| b == b'\\') {
        s = &s[at + 1..];
        let text = match *s {
            [] => "an unescaped backslash at end of string is not portable".into(),
            [a @ b'4'..=b'7', b @ b'0'..=b'7', c @ b'0'..=b'7', ..] => {
                let [a, b, c] = [a, b, c].map(char::from);
                format!(
                    "the ambiguous octal escape \\{a}{b}{c} is being\n\
                     \tinterpreted as the 2-byte sequence \\0{a}{b}, {c}"
                )
            }
            _ => {
                s = &s[1..];
                continue;
            }
        };
        Diagnostics("tr").error(format!("warning: {text}"), 0);
    }
}

/// The bytes of an array, and what matters about how it was written.
#[derive(Default)]
struct Array {
    bytes: Vec<u8>,
    /// Where each [:lower:] and [:upper:] starts, and whether it is the second.
    cases: Vec<(usize, bool)>,
    /// Where each [c*] stands, and its byte.
    fills: Vec<(usize, u8)>,
    has_class: bool,
    /// There is a class other than [:lower:] and [:upper:].
    has_other_class: bool,
    has_equivalent: bool,
    ends_in_class: bool,
}

fn parse(mut s: &[u8]) -> io::Result<Array> {
    doubts(s);
    let mut array = Array::default();
    while !s.is_empty() {
        let v = &mut array.bytes;
        array.ends_in_class = false;
        if let Some(rest) = s.strip_prefix(b"[:") {
            if let Some(end) = rest.windows(2).position(|w| w == b":]") {
                let mut name = Vec::new();
                let mut raw = &rest[..end];
                while !raw.is_empty() {
                    name.push(byte(&mut raw));
                }
                let name = name.as_slice();
                let class = match name {
                    b"alnum" => Alnum,
                    b"alpha" => Alpha,
                    b"blank" => Blank,
                    b"cntrl" => Cntrl,
                    b"digit" => Digit,
                    b"graph" => Graph,
                    b"lower" => Lower,
                    b"print" => Print,
                    b"punct" => Punct,
                    b"space" => Space,
                    b"upper" => Upper,
                    b"xdigit" => Xdigit,
                    b"" => {
                        let text = "missing character class name '[::]'";
                        return Err(io::Error::other(text));
                    }
                    _ => {
                        let name = bu_quote::locale(OsStr::from_bytes(name));
                        let text = format!("invalid character class {name}");
                        return Err(io::Error::other(text));
                    }
                };
                array.has_class = true;
                array.ends_in_class = true;
                if matches!(name, b"lower" | b"upper") {
                    array.cases.push((v.len(), name == b"upper"));
                } else {
                    array.has_other_class = true;
                }
                v.extend((0..=127u8).filter(|&b| class.matches(char::from(b))));
                s = &rest[end + 2..];
                continue;
            }
        }
        if let Some(mut rest) = s.strip_prefix(b"[=") {
            if let Some(end) = rest.windows(2).position(|w| w == b"=]") {
                let mut item = &rest[..end];
                if !item.is_empty() {
                    byte(&mut item);
                }
                if end == 0 {
                    let text = "missing equivalence class character '[==]'";
                    return Err(io::Error::other(text));
                }
                if !item.is_empty() {
                    return Err(io::Error::other(format!(
                        "{}: equivalence class operand must be a single character",
                        rest[..end].diagnostic()
                    )));
                }
            }
            if !rest.is_empty() {
                let b = byte(&mut rest);
                if let Some(tail) = rest.strip_prefix(b"=]") {
                    array.has_equivalent = true;
                    v.push(b);
                    s = tail;
                    continue;
                }
            }
        }
        if let Some(mut rest) = s.strip_prefix(b"[") {
            if !rest.is_empty() {
                let b = byte(&mut rest);
                if let Some(count) = rest.strip_prefix(b"*") {
                    // An escape in the count makes this plain text.
                    let end = count.iter().position(|&c| matches!(c, b']' | b'\\'));
                    if let Some(end) = end.filter(|&end| count[end] == b']') {
                        let digits = std::str::from_utf8(&count[..end])
                            .map_err(|_| miscounted(&count[..end]))?;
                        let n = if digits.is_empty() {
                            0
                        } else {
                            usize::from_str_radix(
                                digits,
                                if digits.starts_with('0') { 8 } else { 10 },
                            )
                            .map_err(|_| miscounted(&count[..end]))?
                        };
                        if n == 0 {
                            array.fills.push((v.len(), b));
                        } else {
                            v.try_reserve(n).map_err(io::Error::other)?;
                            v.resize(v.len() + n, b);
                        }
                        s = &count[end + 1..];
                        continue;
                    }
                }
            }
        }
        let a = byte(&mut s);
        if s.len() > 1 && s[0] == b'-' {
            s = &s[1..];
            let b = byte(&mut s);
            if b < a {
                let mut err = io::stderr().lock();
                err.write_all(b"tr: range-endpoints of '")?;
                for endpoint in [a, b'-', b] {
                    if endpoint.is_ascii_graphic() || endpoint == b' ' {
                        err.write_all(&[endpoint])?;
                    } else {
                        write!(err, "\\{endpoint:03o}")?;
                    }
                }
                err.write_all(b"' are in reverse collating sequence order\n")?;
                return Err(io::Error::other(Reported));
            }
            v.extend(a..=b);
        } else {
            v.push(a)
        }
    }
    Ok(array)
}

impl Array {
    /// Let the [c*] of the second array make it as long as the first one.
    fn fill(&mut self, target: usize) {
        if let Some(&(at, b)) = self.fills.first() {
            let n = target.saturating_sub(self.bytes.len());
            self.bytes.splice(at..at, std::iter::repeat_n(b, n));
            for (case, _) in &mut self.cases {
                *case += if *case >= at { n } else { 0 };
            }
        }
    }
}

/// Whether the arrays can be used together. The first one is complemented already if
/// `complement` is set. The order is that in which the original finds faults.
fn check(
    left: &Array,
    right: &mut Array,
    translate: bool,
    complement: bool,
    truncate: bool,
) -> Result<(), &'static str> {
    if !left.fills.is_empty() {
        return Err("the [c*] repeat construct may not appear in string1");
    }
    if right.fills.len() > 1 {
        return Err("only one [c*] repeat construct may appear in string2");
    }
    if !translate {
        return match right.fills.is_empty() {
            true => Ok(()),
            false => Err("the [c*] construct may appear in string2 only when translating"),
        };
    }
    if right.has_equivalent {
        return Err("[=c=] expressions may not appear in string2 when translating");
    }
    if right.has_other_class {
        return Err(
            "when translating, the only character classes that may appear in\nstring2 are 'upper' and 'lower'",
        );
    }
    let length = left.bytes.len();
    right.fill(length);
    // A class that the first array reaches, or ends at, needs its partner there.
    let alone = |(case, _): &(usize, bool)| {
        *case <= length && !left.cases.iter().any(|(partner, _)| partner == case)
    };
    if !complement && right.cases.iter().any(alone) {
        return Err("misaligned [:upper:] and/or [:lower:] construct");
    }
    if !truncate && length > right.bytes.len() {
        if right.bytes.is_empty() {
            return Err("when not truncating set1, string2 must be non-empty");
        }
        if right.ends_in_class {
            return Err(
                "when translating with string1 longer than string2,\nthe latter string must not end with a character class",
            );
        }
    }
    let covers = match right.bytes.len() {
        n if n < length => !truncate,
        n => n == length,
    };
    let is_one = covers && right.bytes.windows(2).all(|w| w[0] == w[1]);
    if complement && left.has_class && !is_one {
        return Err(
            "when translating with complemented character classes,\nstring2 must map all characters in the domain to one",
        );
    }
    Ok(())
}
/// Move the bytes that stay to the start, and tell how many they are.
#[inline]
fn remove(text: &mut [u8], goes: impl Fn(u8) -> bool) -> usize {
    const PIECE: usize = 32;
    let (mut at, mut used) = (0, 0);
    // Whether the last piece had nothing to remove. The next one likely has not either, and to
    // look at a piece first is a loss where every one has.
    let mut stays = true;
    while at < text.len() {
        let end = text.len().min(at + PIECE);
        if let Some(piece) = text[at..end].first_chunk::<PIECE>().filter(|_| stays) {
            let piece = *piece;
            if !piece.iter().fold(false, |any, &b| any | goes(b)) {
                text[used..used + PIECE].copy_from_slice(&piece);
                (at, used) = (end, used + PIECE);
                continue;
            }
        }
        // Store every byte, and step past only the ones that stay.
        let before = used;
        for i in at..end {
            let c = text[i];
            text[used] = c;
            used += usize::from(!goes(c));
        }
        stays = used - before == end - at;
        at = end;
    }
    used
}

/// Move the bytes that stay to the start, and tell how many they are. One goes if it is in SQUASH
/// and the byte before it, which for the first one is LAST, is the same. ONE is the only byte in
/// SQUASH if it has no other.
fn squeeze_repeats(
    text: &mut [u8],
    squash: &[bool; 256],
    one: Option<u8>,
    last: &mut Option<u8>,
) -> usize {
    const PIECE: usize = 32;
    let Some(&first) = text.first() else {
        return 0;
    };
    let goes = |before: u8, byte: u8| (before == byte) & squash[usize::from(byte)];
    let mut used = usize::from(!last.is_some_and(|last| goes(last, first)));
    *last = text.last().copied();
    let mut at = 1;
    // Whether all of the last piece stayed, as in `remove`.
    let mut stays = true;
    while at < text.len() {
        let end = text.len().min(at + PIECE);
        // No byte has come to the place before this one but the one that was there.
        let before = text[at - 1..].first_chunk::<PIECE>().filter(|_| stays);
        if let (Some(before), Some(piece)) = (before, text[at..].first_chunk::<PIECE>()) {
            let (before, piece) = (*before, *piece);
            let pairs = before.iter().zip(&piece);
            let any = match one {
                Some(one) => pairs.fold(false, |any, (&a, &b)| any | (a == one) & (b == one)),
                None => pairs.fold(false, |any, (a, b)| any | (a == b)),
            };
            if !any {
                if used < at {
                    text[used..used + PIECE].copy_from_slice(&piece);
                }
                (at, used) = (end, used + PIECE);
                continue;
            }
        }
        let (mut before, start) = (text[at - 1], used);
        for i in at..end {
            let byte = text[i];
            text[used] = byte;
            used += usize::from(!goes(before, byte));
            before = byte;
        }
        stays = used - start == end - at;
        at = end;
    }
    used
}

#[test]
fn repeats_go_wherever_they_are() {
    let mut random = 7u32;
    let mut next = |below: u32| {
        random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (random >> 16) % below
    };
    for round in 0..3000 {
        // Few or many repeats, in parts of any length.
        let kinds = [2, 5, 200][round % 3];
        let text: Vec<u8> = (0..next(300)).map(|_| b'a' + next(kinds) as u8 % 26).collect();
        let set: &[u8] = [&b"a"[..], b"abc", b""][round / 3 % 3];
        let squash = std::array::from_fn(|i| set.contains(&(i as u8)));
        let one = set.first().copied().filter(|_| set.len() == 1);
        let (mut want, mut got, mut last) = (Vec::new(), Vec::new(), None);
        for (i, byte) in text.iter().enumerate() {
            if i == 0 || text[i - 1] != *byte || !set.contains(byte) {
                want.push(*byte);
            }
        }
        for part in text.chunks(1 + next(120) as usize) {
            let mut part = part.to_vec();
            let used = squeeze_repeats(&mut part, &squash, one, &mut last);
            got.extend_from_slice(&part[..used]);
        }
        assert_eq!(got, want, "{text:?}");
    }
}

fn run(p: bu_opt::Parsed) -> io::Result<u8> {
    let has = |name| p.options.iter().any(|o| o.name == name);
    let (delete, squeeze) = (has("delete"), has("squeeze-repeats"));
    let translate = !delete && (!squeeze || p.operands.len() > 1);
    let need = if translate || delete && squeeze { 2 } else { 1 };
    if p.operands.len() != need {
        let given = p.operands.len();
        let named = |at: usize| bu_quote::locale(p.operands[at]);
        let text = match given {
            0 => "missing operand".to_owned(),
            1 if translate => format!(
                "missing operand after {}\nTwo strings must be given when translating.",
                named(0)
            ),
            1 => format!(
                "missing operand after {}\n\
                 Two strings must be given when both deleting and squeezing repeats.",
                named(0)
            ),
            2 => format!(
                "extra operand {}\n\
                 Only one string may be given when deleting without squeezing repeats.",
                named(need)
            ),
            _ => format!("extra operand {}", named(need)),
        };
        let text = format!("{text}\nTry 'tr --help' for more information.");
        return Err(io::Error::other(text));
    }
    let (complement, truncate) = (has("complement") || has(""), has("truncate-set1"));
    let mut left = parse(p.operands[0].as_bytes())?;
    let mut right = match need {
        2 => parse(p.operands[1].as_bytes())?,
        _ => Array::default(),
    };
    if complement {
        let mut set = [false; 256];
        for &b in &left.bytes {
            set[usize::from(b)] = true
        }
        left.bytes = (0..=255u8).filter(|&b| !set[usize::from(b)]).collect()
    }
    check(&left, &mut right, translate, complement, truncate).map_err(io::Error::other)?;
    // A class whose partner is the same one changes nothing: what an earlier part of the
    // arrays says of its bytes stays, but for the first.
    let mut same = left.cases.clone();
    same.retain(|case| !complement && right.cases.contains(case));
    let (mut a, b) = (left.bytes, right.bytes);
    let mut map: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut keep = [true; 256];
    let mut squash = [false; 256];
    if squeeze {
        for &c in if need == 2 { &b } else { &a } {
            squash[c as usize] = true
        }
    }
    if translate && truncate {
        a.truncate(b.len())
    }
    for (i, c) in a.into_iter().enumerate() {
        if delete {
            keep[c as usize] = false
        } else if translate && !same.iter().any(|(at, _)| (at + 1..at + 26).contains(&i)) {
            // Without -t the last byte serves the rest.
            if let Some(&to) = b.get(i).or(b.last()) {
                map[c as usize] = to
            }
        }
    }
    // The one byte that goes, which is most often an end of a line.
    let mut gone = (0..=255u8).filter(|&b| !keep[usize::from(b)]);
    let gone = gone.next().filter(|_| gone.next().is_none());
    let mut squashed = (0..=255u8).filter(|&b| squash[usize::from(b)]);
    let squashed = squashed.next().filter(|_| squashed.next().is_none());
    let unread = |e| io::Error::other(format!("read error: {}", bu_diag::file_error(&e)));
    // Std reports a standard input that it cannot read as an empty one.
    let mut input = bu_sys::stdin()
        .and_then(|f| f.as_fd().try_clone_to_owned())
        .map(File::from)
        .map_err(unread)?;
    bu_diag::stdout(|w| {
        let mut buf = vec![0; 64 * 1024];
        // The byte before, once there is one.
        let mut last = None;
        loop {
            let n = match input.read(&mut buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                result => result.map_err(unread)?,
            };
            if n == 0 {
                return Ok(());
            }
            let mut used = n;
            if translate {
                for b in &mut buf[..n] {
                    *b = map[usize::from(*b)]
                }
            }
            if delete {
                used = match gone {
                    Some(gone) => remove(&mut buf[..n], |b| b == gone),
                    None => remove(&mut buf[..n], |b| !keep[usize::from(b)]),
                };
            }
            if squeeze {
                used = squeeze_repeats(&mut buf[..used], &squash, squashed, &mut last);
            }
            w.write_all(&buf[..used])?
        }
    })?;
    Ok(0)
}
