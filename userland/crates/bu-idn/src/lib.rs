//! Names of hosts in other letters than those of ASCII, as DNS spells them:
//! ToASCII of UTS 46, with the Punycode of RFC 3492. As the originals do, it
//! checks hyphens and the characters that join others, and not the order of
//! letters that run from right to left, unless the caller asks a name server.
#![forbid(unsafe_code)]
mod tables;
use std::iter::successors;
use tables::{CLASSES, DIRECTIONS, JOINS, MARKS, PAIRS, RULES, TEXT};

/// What becomes of a character.
#[derive(Clone, Copy)]
enum Rule {
    /// No name has it.
    Never,
    Stays,
    Goes,
    /// Capitals, each before its small letter.
    Pairs,
    /// The distance to the character in its place.
    Moves(i32),
    /// Where [`TEXT`] has what takes its place, and how long that is.
    Reads(u16, u8),
}

/// The name for DNS, or None when it is not UTF-8, is too long, or has what no
/// name can have. ASCII stays as it is: it can be an address in brackets.
pub fn ascii(name: &[u8]) -> Option<Vec<u8>> {
    if name.is_ascii() {
        return Some(name.to_vec());
    }
    // Some characters stand for others that end the name in a URL.
    let fits = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
    named(name, |_| true).filter(|name| name.iter().copied().all(fits))
}
/// The same for the tools that ask name servers. DNS holds a label of any
/// ASCII, and one in other letters is held to the rules of names of hosts.
pub fn question(name: &[u8]) -> Option<Vec<u8>> {
    let fits = |c: char| !c.is_ascii() || c.is_ascii_alphanumeric() || "-_".contains(c);
    named(name, |label| {
        label.is_ascii() || label.chars().all(fits) && ordered(label)
    })
}
fn named(name: &[u8], fits: impl Fn(&str) -> bool) -> Option<Vec<u8>> {
    /// A name of 253 letters can take more before some of it goes.
    const LONGEST: usize = 4096;
    if name.is_ascii() {
        return Some(name.to_vec());
    }
    let name = std::str::from_utf8(name).ok();
    let name = spell(name.filter(|name| name.len() <= LONGEST)?, fits)?;
    let size = name.strip_suffix('.').unwrap_or(&name).len();
    (size <= 253).then(|| name.into_bytes())
}
/// A label in its own letters, when it stands for some that a name can have.
pub fn letters(label: &[u8]) -> Option<String> {
    let label = std::str::from_utf8(label).ok()?;
    let (start, spelled) = label.split_at_checked(4)?;
    let fits = |b: u8| b.is_ascii_alphanumeric() || b"-_".contains(&b);
    if !start.eq_ignore_ascii_case("xn--") || !spelled.bytes().all(fits) {
        return None;
    }
    // The letters of ASCII keep their case, which the digits have no use for.
    let digits = spelled.rfind('-').map_or(0, |at| at + 1);
    let (plain, digits) = spelled.split_at(digits);
    let text = decoded(&(plain.to_owned() + &digits.to_ascii_lowercase()))?;
    let small = text.to_ascii_lowercase();
    (!small.is_ascii() && composed(&small) == small && valid(&small)).then_some(text)
}
/// The rule of RFC 5893 section 2 for a label with letters that run from right
/// to left. A label without them has no need of it.
fn ordered(label: &str) -> bool {
    let kinds: Vec<u8> = label.chars().map(|char| found(DIRECTIONS, char)).collect();
    if !kinds.iter().any(|kind| matches!(kind, b'R' | b'N')) {
        return true;
    }
    let last = kinds.iter().rev().find(|kind| **kind != b'M');
    kinds[0] == b'R'
        && kinds.iter().all(|kind| b"RNEOM".contains(kind))
        && last.is_some_and(|kind| b"RNE".contains(kind))
        && !(kinds.contains(&b'N') && kinds.contains(&b'E'))
}

/// UTS 46 section 4.2. `fits` has more to say of a label in its own letters.
fn spell(name: &str, fits: impl Fn(&str) -> bool) -> Option<String> {
    let mut plain = String::new();
    for char in name.chars() {
        change(char, &mut plain)?;
    }
    let plain = composed(&plain);
    let labels = plain.split('.').map(|label| {
        let own = label.strip_prefix("xn--").map(decoded);
        let (text, spelled) = match own {
            Some(text) => {
                let text = text?;
                if text.is_ascii() || composed(&text) != text {
                    return None;
                }
                (text, label.to_owned())
            }
            // Each character takes a letter or more, and to spell a long label
            // takes the square of its length.
            None if label.chars().nth(63).is_some() => return None,
            None if label.is_ascii() => (label.to_owned(), label.to_owned()),
            None => (label.to_owned(), format!("xn--{}", punycode(label)?)),
        };
        (valid(&text) && fits(&text) && spelled.len() < 64).then_some(spelled)
    });
    Some(labels.collect::<Option<Vec<_>>>()?.join("."))
}
/// Add what stands for a character in a name.
fn change(char: char, out: &mut String) -> Option<()> {
    let code = u32::from(char);
    let (start, rule) = RULES[RULES.partition_point(|(start, _)| *start <= code) - 1];
    match rule {
        Rule::Never => return None,
        Rule::Goes => {}
        Rule::Stays => out.push(char),
        Rule::Pairs => out.push(char::from_u32(code + 1 - (code - start) % 2)?),
        Rule::Moves(by) => out.push(char::from_u32(code.checked_add_signed(by)?)?),
        Rule::Reads(at, size) => out.push_str(TEXT.get(at.into()..)?.get(..size.into())?),
    }
    Some(())
}
/// Section 4.1 for a label in its own letters.
fn valid(label: &str) -> bool {
    let chars: Vec<char> = label.chars().collect();
    let hyphen = |at: usize| chars.get(at) == Some(&'-');
    if hyphen(0) || chars.last() == Some(&'-') || hyphen(2) && hyphen(3) {
        return false;
    }
    if chars.first().is_some_and(|char| found(MARKS, *char) > 0) {
        return false;
    }
    let stays = |char: &char| {
        let mut text = String::new();
        change(*char, &mut text).is_some() && text.chars().eq([*char])
    };
    // RFC 5892 appendixes A.1 and A.2.
    let mut places = (0..).zip(&chars);
    chars.iter().all(stays)
        && places.all(|(at, char)| {
            let (before, after) = (&chars[..at], &chars[at + 1..]);
            let halted = before.last().is_some_and(|char| found(CLASSES, *char) == 9);
            let kind = |char: &char| found(JOINS, *char);
            match char {
                '\u{200c}' if !halted => {
                    let first = before.iter().rev().map(kind).find(|kind| *kind != b'T');
                    let last = after.iter().map(kind).find(|kind| *kind != b'T');
                    matches!((first, last), (Some(b'L' | b'D'), Some(b'R' | b'D')))
                }
                '\u{200d}' => halted,
                _ => true,
            }
        })
}
/// What a table has for a character, or 0.
fn found(table: &[(u32, u32, u8)], char: char) -> u8 {
    let code = u32::from(char);
    let row = table.partition_point(|(start, ..)| *start <= code);
    let row = row.checked_sub(1).map(|row| table[row]);
    row.filter(|(_, end, _)| code <= *end)
        .map_or(0, |(.., kind)| kind)
}

/// The first syllable of Hangul and the first letters of each kind, of which
/// there are 19, 21, and 27 (section 3.12 of the Unicode Standard).
const SYLLABLES: u32 = 0xac00;
const LETTERS: [u32; 3] = [0x1100, 0x1161, 0x11a7];
/// The two characters that one stands for.
fn parts(code: u32) -> Option<[u32; 2]> {
    let place = code.wrapping_sub(SYLLABLES);
    if place < 19 * 21 * 28 {
        return Some(match place % 28 {
            0 => [LETTERS[0] + place / 588, LETTERS[1] + place % 588 / 28],
            last => [code - last, LETTERS[2] + last],
        });
    }
    let row = PAIRS.binary_search_by_key(&code, |row| row[0]).ok()?;
    Some([PAIRS[row][1], PAIRS[row][2]])
}
/// The character that stands for two.
fn joined(first: u32, second: u32) -> Option<u32> {
    let place =
        |from: u32, code: u32, most: u32| Some(code.wrapping_sub(from)).filter(|n| *n < most);
    if let (Some(first), Some(second)) =
        (place(LETTERS[0], first, 19), place(LETTERS[1], second, 21))
    {
        return Some(SYLLABLES + (first * 21 + second) * 28);
    }
    let open = place(SYLLABLES, first, 19 * 21 * 28).filter(|place| place % 28 == 0);
    if let (Some(_), Some(last @ 1..)) = (open, place(LETTERS[2], second, 28)) {
        return Some(first + last);
    }
    let row = PAIRS.iter().find(|row| row[1..] == [first, second]);
    row.map(|row| row[0])
}
/// The text with each letter and its marks as one character where there is one
/// (Normalization Form C of UAX 15).
pub fn composed(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let class = |code| char::from_u32(code).map_or(0, |char| found(CLASSES, char));
    let mut apart: Vec<(u32, u8)> = Vec::new();
    for char in text.chars() {
        // The second of two parts has none of its own.
        let firsts = successors(Some([char.into(), 0]), |[code, _]| parts(*code));
        let own: Vec<[u32; 2]> = firsts.collect();
        let first = own.last().map(|pair| pair[0]);
        let marks = own[1..].iter().rev().map(|pair| pair[1]);
        apart.extend(
            first
                .into_iter()
                .chain(marks)
                .map(|code| (code, class(code))),
        );
    }
    for marks in apart.chunk_by_mut(|a, b| a.1 > 0 && b.1 > 0) {
        marks.sort_by_key(|(_, class)| *class);
    }
    let mut out: Vec<(u32, u8)> = Vec::new();
    let mut letter = None;
    for (code, class) in apart {
        if let Some(at) = letter {
            // Another mark of the same class, or a lower one, keeps them apart.
            let near = out.len() - 1 == at || out.last().is_some_and(|last| last.1 < class);
            if let Some(one) = joined(out[at].0, code).filter(|_| near) {
                out[at].0 = one;
                continue;
            }
        }
        if class == 0 {
            letter = Some(out.len());
        }
        out.push((code, class));
    }
    out.iter()
        .filter_map(|(code, _)| char::from_u32(*code))
        .collect()
}

/// The numbers of RFC 3492 section 5.
const BASE: u32 = 36;
const LEAST: u32 = 1;
const MOST: u32 = 26;
/// Section 6.1. `count` is that of the characters so far.
fn adapt(delta: u32, count: u32, first: bool) -> u32 {
    let mut delta = delta / if first { 700 } else { 2 };
    delta += delta / count;
    let mut steps = 0;
    while delta > (BASE - LEAST) * MOST / 2 {
        delta /= BASE - LEAST;
        steps += BASE;
    }
    steps + (BASE - LEAST + 1) * delta / (delta + 38)
}
/// RFC 3492 section 6.3, with the numbers of section 5.
fn punycode(label: &str) -> Option<String> {
    // The letters are the first 26 digits, and 0 to 9 follow them.
    let digit = |n: u32| match n as u8 {
        n @ 0..26 => char::from(b'a' + n),
        n => char::from(b'0' + n - 26),
    };
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let count = u32::try_from(label.chars().count()).ok()?;
    let (mut n, mut delta, mut bias, mut done) = (128_u32, 0_u32, 72_u32, basic);
    while done < count {
        let next = label.chars().map(u32::from).filter(|c| *c >= n).min()?;
        delta = delta.checked_add((next - n).checked_mul(done + 1)?)?;
        n = next;
        for c in label.chars().map(u32::from) {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c != n {
                continue;
            }
            let (mut q, mut k) = (delta, BASE);
            loop {
                let t = k.saturating_sub(bias).clamp(LEAST, MOST);
                if q < t {
                    break;
                }
                out.push(digit(t + (q - t) % (BASE - t)));
                q = (q - t) / (BASE - t);
                k += BASE;
            }
            out.push(digit(q));
            bias = adapt(delta, done + 1, done == basic);
            delta = 0;
            done += 1;
        }
        delta = delta.checked_add(1)?;
        n += 1;
    }
    Some(out)
}

/// RFC 3492 section 6.2, for a label without its "xn--".
fn decoded(label: &str) -> Option<String> {
    if label.len() > 63 {
        return None;
    }
    let (basic, digits) = label.rsplit_once('-').unwrap_or(("", label));
    let mut out: Vec<char> = basic.chars().collect();
    let (mut n, mut i, mut bias) = (128_u32, 0_u32, 72_u32);
    let mut digits = digits.bytes().peekable();
    while digits.peek().is_some() {
        let (old, mut weight, mut k) = (i, 1_u32, BASE);
        loop {
            let digit = match digits.next()? {
                b @ b'a'..=b'z' => b - b'a',
                b @ b'0'..=b'9' => b - b'0' + 26,
                _ => return None,
            };
            let digit = u32::from(digit);
            i = i.checked_add(digit.checked_mul(weight)?)?;
            let t = k.saturating_sub(bias).clamp(LEAST, MOST);
            if digit < t {
                break;
            }
            weight = weight.checked_mul(BASE - t)?;
            k += BASE;
        }
        let count = u32::try_from(out.len()).ok()? + 1;
        bias = adapt(i - old, count, old == 0);
        n = n.checked_add(i / count)?;
        i %= count;
        out.insert(i as usize, char::from_u32(n)?);
        i += 1;
    }
    Some(out.into_iter().collect())
}

/// Every line of Unicode's own test for ToASCII, without the transitional way.
#[test]
fn published_test() {
    /// Characters that the file writes as their numbers.
    fn plain(cell: &str) -> Option<String> {
        let cell = cell.trim();
        let mut out = String::new();
        let mut parts = cell.split("\\u");
        out += parts.next()?;
        for part in parts {
            let (code, rest) = part.split_at(4);
            out.push(char::from_u32(u32::from_str_radix(code, 16).unwrap())?);
            out += rest;
        }
        Some(out)
    }
    let file = include_str!("../../../data/unicode/IdnaTestV2.txt");
    let mut lines = 0;
    for line in file.lines() {
        let line = line.split('#').next().unwrap();
        let cells: Vec<&str> = line.split(';').collect();
        if cells.len() < 7 {
            continue;
        }
        // An empty cell stands for another one.
        let or = |cell: usize, other: usize| match cells[cell].trim() {
            "" => cells[other].trim(),
            text => text,
        };
        let shown = or(1, 0);
        let name = match cells[3].trim() {
            "" => shown,
            name => name,
        };
        // Half of a character is no UTF-8.
        let (Some(source), Some(name)) = (plain(&cells[0].replace("\"\"", "")), plain(name)) else {
            continue;
        };
        let name = name.replace("\"\"", "");
        // An empty label is for the caller, and the length of the whole name too.
        // What is an error only with other options is none here.
        let state = or(4, 2).trim_matches(['[', ']']);
        let codes = state.split(',').map(str::trim);
        let other = |code: &&str| {
            !code.is_empty() && !["A4", "B", "U1"].iter().any(|own| code.starts_with(own))
        };
        let wrong =
            codes.filter(other).count() > 0 || name.split('.').any(|label| label.len() > 63);
        let want = (!wrong).then_some(name);
        assert_eq!(spell(&source, |_| true), want, "{line}");
        lines += 1;
    }
    assert!(lines > 6000, "{lines}");
}
#[test]
fn names_that_a_url_can_hold() {
    let ascii = |name: &str| ascii(name.as_bytes()).map(|name| String::from_utf8(name).unwrap());
    // A letter and its mark are one, in either order of the marks.
    assert_eq!(ascii("bu\u{308}cher.test").unwrap(), "xn--bcher-kva.test");
    assert_eq!(ascii("a\u{323}\u{302}"), ascii("a\u{302}\u{323}"));
    assert_eq!(ascii("\u{ff41}\u{3002}\u{212b}.").unwrap(), "a.xn--5ca.");
    assert_eq!(ascii("[fe80::1%25eth0]").unwrap(), "[fe80::1%25eth0]");
    // These would begin a path, a query, a login, and a port.
    for name in [
        "a\u{2100}b",
        "a\u{ff1f}b",
        "a\u{ff20}b",
        "a\u{ff1a}1",
        "a\u{a0}\u{e9}",
    ] {
        assert_eq!(ascii(name), None, "{name}");
    }
    // A name can have more than DNS holds before something goes.
    let soft = "\u{ad}".repeat(1000);
    assert_eq!(ascii(&format!("a{soft}")).unwrap(), "a");
    assert_eq!(ascii(&"\u{e9}.".repeat(60)), None);
}

/// As Debian's dig 9.20 has them.
#[test]
fn names_that_a_name_server_can_hold() {
    let ask = |name: &str| question(name.as_bytes()).map(|name| String::from_utf8(name).unwrap());
    for (name, want) in [
        ("*.b\u{fc}cher.TEST", "*.xn--bcher-kva.test"),
        ("a b.\u{fc}", "a b.xn--tda"),
        ("a\\.\u{fc}", "a\\.xn--tda"),
        ("b_\u{fc}", "xn--b_-yka"),
        ("\u{5d0}1.x", "xn--1-zhc.x"),
        ("1.\u{5d0}", "1.xn--4db"),
        ("WWW.test", "WWW.test"),
    ] {
        assert_eq!(ask(name).as_deref(), Some(want), "{name}");
    }
    for name in [
        "*\u{fc}",
        "a!\u{fc}",
        "a \u{fc}",
        "\u{fc}-",
        "ab--\u{fc}",
        "a\u{5d0}",
        "1\u{5d0}",
        "\u{663}",
        "\u{5d0}1\u{663}",
        "\u{5d0}-.\u{fc}",
        "\u{fc}.xn--a",
    ] {
        assert_eq!(ask(name), None, "{name}");
    }
}
#[test]
fn labels_in_their_own_letters() {
    for (label, want) in [
        ("xn--bcher-kva", Some("b\u{fc}cher")),
        ("XN--BCHER-KVA", Some("B\u{fc}CHER")),
        ("xn--tda", Some("\u{fc}")),
        ("bcher", None),
        ("xn--", None),
        ("xn--a", None),
        ("xn--abc-", None),
        ("xn--9999999999", None),
        // A mark that comes first, a control character, and a full stop.
        ("xn--a-ecb", None),
        ("xn--a-gfa", None),
        ("xn--a.b-kva", None),
    ] {
        assert_eq!(letters(label.as_bytes()).as_deref(), want, "{label}");
    }
}

#[test]
fn published_names() {
    // The samples of RFC 3492 section 7.1 with their marks, in small letters.
    for (name, want) in [
        ("example.test", "example.test"),
        ("\u{e9}.test", "xn--9ca.test"),
        ("B\u{fc}cher.test", "xn--bcher-kva.test"),
        (
            "porqu\u{e9}nopuedensimplementehablarenespa\u{f1}ol",
            "xn--porqunopuedensimplementehablarenespaol-fmd56a",
        ),
        (
            "\u{4ed6}\u{4eec}\u{4e3a}\u{4ec0}\u{4e48}\u{4e0d}\u{8bf4}\u{4e2d}\u{6587}",
            "xn--ihqwcrb4cv8a8dqg056pqjye",
        ),
        (
            "3\u{5e74}b\u{7d44}\u{91d1}\u{516b}\u{5148}\u{751f}",
            "xn--3b-ww4c5e180e575a65lsy2b",
        ),
    ] {
        let found = ascii(name.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(found).unwrap(), want);
    }
    assert!(ascii(b"\xff.test").is_none());
    assert!(ascii("\u{e9}".repeat(200).as_bytes()).is_none());
    // The time does not grow with the square of the length.
    let long: String = ('\u{4e00}'..'\u{9e00}').cycle().take(1 << 20).collect();
    assert!(ascii(long.as_bytes()).is_none());
}
