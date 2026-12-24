//! URL globbing: "{a,b}" stands for each of its words, and "[1-9]", "[a-z]",
//! and "[1-9:2]" for each value of a range.
use super::split;

enum Part {
    Text(Vec<u8>),
    Words(Vec<Vec<u8>>),
    Letters {
        first: u8,
        last: u8,
        step: u8,
    },
    Numbers {
        first: u64,
        last: u64,
        step: u64,
        width: usize,
    },
}
impl Part {
    fn count(&self) -> u64 {
        match self {
            Self::Text(_) => 1,
            Self::Words(words) => words.len() as u64,
            Self::Letters { first, last, step } => u64::from((last - first) / step) + 1,
            Self::Numbers {
                first, last, step, ..
            } => ((last - first) / step).saturating_add(1),
        }
    }
    fn value(&self, at: u64) -> Vec<u8> {
        match self {
            Self::Text(text) => text.clone(),
            Self::Words(words) => words[at as usize].clone(),
            Self::Letters { first, step, .. } => vec![first + step * at as u8],
            Self::Numbers {
                first, step, width, ..
            } => format!("{:0width$}", first + step * at).into_bytes(),
        }
    }
}

/// A pattern, and how many values it stands for.
pub(crate) struct Glob {
    parts: Vec<Part>,
    pub(crate) count: u64,
}

/// What is wrong with a pattern, and the column of it from 1.
#[derive(Debug, PartialEq)]
pub(crate) struct Wrong(pub(crate) &'static str, pub(crate) usize);
const RANGE: &str = "bad range";

/// Whether brackets at the start of `text` hold an IPv6 address, which is no
/// range.
fn address(text: &[u8]) -> Option<usize> {
    let end = text.iter().position(|b| *b == b']')?;
    let inner = split(text.get(1..end)?, b'%').0;
    (inner.contains(&b':') && bu_inet::parse_ip(inner).is_some()).then_some(end + 1)
}

impl Glob {
    /// One value, as it stands.
    pub(crate) fn literal(text: &[u8]) -> Self {
        Self {
            parts: vec![Part::Text(text.to_vec())],
            count: 1,
        }
    }
    pub(crate) fn parse(text: &[u8]) -> Result<Self, Wrong> {
        let mut parts = Vec::new();
        // The reference leaves the end of each list out of a position.
        let place = |parts: &[Part], Wrong(why, at)| {
            let lists = parts.iter().filter(|p| matches!(p, Part::Words(_)));
            Wrong(why, at - lists.count())
        };
        let mut plain = Vec::new();
        let mut at = 0;
        while let Some(&byte) = text.get(at) {
            match (byte, text.get(at + 1)) {
                (b'[', _) if address(&text[at..]).is_some() => {
                    let end = at + address(&text[at..]).unwrap_or_default();
                    plain.extend(&text[at..end]);
                    at = end;
                }
                (b'[', Some(b']')) => {
                    plain.extend(b"[]");
                    at += 2;
                }
                (b'\\', Some(&next @ (b'{' | b'}' | b'[' | b']'))) => {
                    plain.push(next);
                    at += 2;
                }
                (b'}' | b']', _) => {
                    let wrong = Wrong("unmatched close brace/bracket", at + 1);
                    return Err(place(&parts, wrong));
                }
                (b'{' | b'[', _) => {
                    if !plain.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut plain)));
                    }
                    let read = if byte == b'{' { words } else { range };
                    let (part, next) = read(text, at).map_err(|wrong| place(&parts, wrong))?;
                    parts.push(part);
                    at = next;
                }
                _ => {
                    plain.push(byte);
                    at += 1;
                }
            }
        }
        if !plain.is_empty() || parts.is_empty() {
            parts.push(Part::Text(plain));
        }
        let count = parts
            .iter()
            .try_fold(1_u64, |n, p| n.checked_mul(p.count()));
        let count = count.ok_or(Wrong("range overflow", text.len()))?;
        Ok(Self { parts, count })
    }

    /// One of the values, and what each pattern in it stands for. The last
    /// pattern changes first.
    pub(crate) fn value(&self, mut at: u64) -> (Vec<u8>, Vec<Vec<u8>>) {
        let mut values = Vec::new();
        for part in self.parts.iter().rev() {
            values.push(part.value(at % part.count()));
            at /= part.count();
        }
        values.reverse();
        let whole = values.concat();
        let mut parts = self.parts.iter();
        values.retain(|_| !matches!(parts.next(), Some(Part::Text(_))));
        (whole, values)
    }
}

/// The words between braces, and where the text goes on.
fn words(text: &[u8], start: usize) -> Result<(Part, usize), Wrong> {
    let mut words = vec![Vec::new()];
    let mut at = start + 1;
    loop {
        let word = words.last_mut().unwrap_or_else(|| unreachable!());
        match (text.get(at), text.get(at + 1)) {
            (None, _) => return Err(Wrong("unmatched brace", start + 1)),
            (Some(b'{' | b'['), _) => return Err(Wrong("nested brace", at + 1)),
            (Some(b']'), _) => return Err(Wrong("unexpected close bracket", at + 1)),
            (Some(b'}'), _) if at == start + 1 => {
                return Err(Wrong("empty string within braces", at + 1));
            }
            (Some(b'}'), _) => return Ok((Part::Words(words), at + 1)),
            (Some(b','), _) => words.push(Vec::new()),
            (Some(b'\\'), Some(&next)) => {
                word.push(next);
                at += 1;
            }
            (Some(&byte), _) => word.push(byte),
        }
        at += 1;
    }
}

/// The range between brackets, and where the text goes on.
fn range(text: &[u8], start: usize) -> Result<(Part, usize), Wrong> {
    let mut at = start + 1;
    // The column after what was read so far.
    let bad = |at: usize| Wrong(RANGE, at + 1);
    let number = |at: &mut usize| {
        let digits = text[*at..].iter().take_while(|b| b.is_ascii_digit());
        let end = *at + digits.count();
        let value = std::str::from_utf8(&text[*at..end]).ok();
        let value = value.and_then(|n| n.parse::<u64>().ok());
        let value = value.filter(|n| *n <= i64::MAX as u64).ok_or(bad(*at))?;
        *at = end;
        Ok(value)
    };
    let step = |at: &mut usize| {
        if text.get(*at) != Some(&b':') {
            return Ok(1);
        }
        *at += 1;
        number(at)
    };
    let close = |at: &mut usize| {
        let closed = text.get(*at) == Some(&b']');
        *at += usize::from(closed);
        closed.then_some(()).ok_or(bad(*at))
    };
    match text.get(at) {
        Some(first) if first.is_ascii_alphabetic() => {
            let last = text.get(at + 2).filter(|b| b.is_ascii_alphanumeric());
            let dash = text.get(at + 1) == Some(&b'-');
            let ends = matches!(text.get(at + 3), Some(b']' | b':'));
            let Some(last) = last.filter(|_| dash && ends) else {
                return Err(bad(at));
            };
            at += 3;
            let step = step(&mut at)?;
            close(&mut at)?;
            let step = u8::try_from(step).unwrap_or(0);
            let alike = first.is_ascii_lowercase() == last.is_ascii_lowercase()
                && last.is_ascii_alphabetic();
            // One letter needs no step.
            if !alike || last < first || step == 0 || step > (last - first).max(1) {
                return Err(bad(at));
            }
            let (first, last) = (*first, *last);
            Ok((Part::Letters { first, last, step }, at))
        }
        Some(byte) if byte.is_ascii_digit() => {
            let from = at;
            let first = number(&mut at)?;
            // A leading zero asks for a fixed width.
            let width = if *byte == b'0' { at - from } else { 1 };
            if text.get(at) != Some(&b'-') {
                return Err(bad(at));
            }
            at += 1;
            let last = number(&mut at)?;
            let step = step(&mut at)?;
            close(&mut at)?;
            if last < first || step == 0 || step > (last - first).max(1) {
                return Err(bad(at));
            }
            let part = Part::Numbers {
                first,
                last,
                step,
                width,
            };
            Ok((part, at))
        }
        _ => Err(Wrong("bad range specification", at + 1)),
    }
}

/// The name of an output, where #1 stands for the value of the first pattern
/// of the URL. A number without a pattern stays.
pub(crate) fn name(template: &[u8], values: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some((&byte, tail)) = rest.split_first() {
        let digits = tail.iter().take_while(|b| b.is_ascii_digit()).count();
        let number = std::str::from_utf8(&tail[..digits]).ok();
        let number = number.and_then(|n| n.parse::<usize>().ok());
        let value = number.and_then(|n| values.get(n.checked_sub(1)?));
        if let Some(value) = value.filter(|_| byte == b'#') {
            out.extend(value);
            rest = &tail[digits..];
        } else {
            out.push(byte);
            rest = tail;
        }
    }
    out
}

/// The reference's answers.
#[test]
fn patterns() {
    let all = |text: &str| {
        let glob = Glob::parse(text.as_bytes())?;
        let values = (0..glob.count).map(|at| glob.value(at).0);
        let values: Vec<_> = values.map(|v| String::from_utf8(v).unwrap()).collect();
        Ok(values.join(" "))
    };
    for (text, want) in [
        ("{a,b}[1-3]", "a1 a2 a3 b1 b2 b3"),
        ("[001-100:50]", "001 051"),
        ("[a-e:2]", "a c e"),
        ("x{,y}", "x xy"),
        ("\\{a\\}{b\\,c,d}", "{a}b,c {a}d"),
        ("http://[::1]/[5-5][]", "http://[::1]/5[]"),
        ("[fe80::1%25en0]:80/a", "[fe80::1%25en0]:80/a"),
    ] {
        assert_eq!(all(text), Ok(want.to_owned()));
    }
    for (text, why, column) in [
        ("[3-1]", RANGE, 6),
        ("[1-", RANGE, 4),
        ("[1-3", RANGE, 5),
        ("[1x3]", RANGE, 3),
        ("[1-3x]", RANGE, 5),
        ("[1-3:]", RANGE, 6),
        ("[1-3:9]", RANGE, 8),
        ("[foo]", RANGE, 2),
        ("[a-c", RANGE, 2),
        ("[a-3]", RANGE, 6),
        ("[A-c]", RANGE, 6),
        ("[-1-3]", "bad range specification", 2),
        ("a]", "unmatched close brace/bracket", 2),
        ("{a,b", "unmatched brace", 1),
        ("{}", "empty string within braces", 2),
        ("{a{b}}", "nested brace", 3),
    ] {
        assert_eq!(all(text), Err(Wrong(why, column)), "{text}");
    }
    let values = [b"p".to_vec(), b"2".to_vec()];
    assert_eq!(name(b"#2_#1_#3_##_#", &values), b"2_p_#3_##_#");
}
