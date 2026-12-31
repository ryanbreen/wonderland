//! What the strings that start and reset a terminal do (infocmp -i): each part
//! by the capability that sends it, or by what the standards call it.
use super::*;
use source::{escape, Style};

/// The strings that -i explains.
const TARGETS: [&[u8]; 10] = [
    b"is1", b"is2", b"is3", b"rs1", b"rs2", b"rs3", b"smcup", b"rmcup", b"smkx", b"rmkx",
];

/// Sequences with a name in ECMA-48 or in the manuals of DEC's terminals.
const FIXED: [(&[u8], &str); 16] = [
    (b"\x1b7", "SC"),
    (b"\x1b8", "RC"),
    (b"\x1b<", "DECANSI"),
    (b"\x1b=", "DECPAM"),
    (b"\x1b>", "DECPNM"),
    (b"\x1bc", "RIS"),
    (b"\x1b[!p", "DECSTR"),
    (b"\x1b F", "S7C1T"),
    (b"\x1b(0", "ISO DEC G0"),
    (b"\x1b(A", "ISO UK G0"),
    (b"\x1b(B", "ISO US G0"),
    (b"\x1b)0", "ISO DEC G1"),
    (b"\x1b)A", "ISO UK G1"),
    (b"\x1b)B", "ISO US G1"),
    (b"\x1b[m", "SGR0"),
    (b"\x1b[2J", "ED2"),
];

/// DEC's modes, and those of ECMA-48.
const PRIVATE: [(&str, &str); 8] = [
    ("1", "CKM"),
    ("2", "ANM"),
    ("3", "COLM"),
    ("4", "SCLM"),
    ("5", "SCNM"),
    ("6", "OM"),
    ("7", "AWM"),
    ("8", "ARM"),
];
const PUBLIC: [(&str, &str); 4] = [("2", "AM"), ("4", "IRM"), ("12", "SRM"), ("20", "LNM")];

const COLORS: usize = 30;
/// What each number of an SGR sequence sets, up to the colors.
const LOOKS: [&str; COLORS] = [
    "NORMAL",
    "+BOLD",
    "+DIM",
    "+ITALIC",
    "+UNDERLINE",
    "+BLINK",
    "+FASTBLINK",
    "+REVERSE",
    "+INVISIBLE",
    "+DELETED",
    "MAIN-FONT",
    "ALT-FONT-1",
    "ALT-FONT-2",
    "ALT-FONT-3",
    "ALT-FONT-4",
    "ALT-FONT-5",
    "ALT-FONT-6",
    "ALT-FONT-7",
    "ALT-FONT-8",
    "ALT-FONT-9",
    "FRAKTUR",
    "DOUBLEUNDER",
    "-DIM",
    "-ITALIC",
    "-UNDERLINE",
    "-BLINK",
    "-FASTBLINK",
    "-REVERSE",
    "-INVISIBLE",
    "-DELETED",
];

/// Whether a capability may stand for a part of the string `target`: one that
/// comes before it where the target starts or resets the terminal, and else
/// one that is no such string itself.
fn serves(k: &Name, target: &Name) -> bool {
    if k.kind != 2 || k.short == target.short || k.short.starts_with(b"kf") {
        return false;
    }
    if target.short.starts_with(b"is") || target.short.starts_with(b"rs") {
        return k.index < target.index;
    }
    let starts = matches!(k.short, b"is1" | b"is2" | b"is3");
    let screen = target.short.ends_with(b"cup");
    k.short != b"box1" && !k.short.starts_with(b"rs") && !(screen && starts)
}

/// A control sequence: its parameters, its last character, and how long it is.
/// It starts with `\E[`, or with the one character that stands for that.
fn control(rest: &[u8], private: &[u8]) -> Option<(Vec<String>, u8, usize)> {
    let starts = [b"\x1b[".as_slice(), b"\x9b"];
    let body = starts.iter().find_map(|s| rest.strip_prefix(*s))?;
    let body = body.strip_prefix(private)?;
    let n = body
        .iter()
        .take_while(|c| c.is_ascii_digit() || **c == b';')
        .count();
    let text = std::str::from_utf8(&body[..n]).ok()?;
    let numbers = text.split(';').map(str::to_owned).collect();
    Some((numbers, *body.get(n)?, rest.len() - body.len() + n + 1))
}

/// The modes that a sequence sets or resets.
fn modes(
    rest: &[u8],
    private: &[u8],
    what: &str,
    names: &[(&str, &str)],
) -> Option<(String, usize)> {
    let (numbers, end, length) = control(rest, private)?;
    let sign = match end {
        b'h' => '+',
        b'l' => '-',
        _ => return None,
    };
    if numbers.iter().any(String::is_empty) {
        return None;
    }
    let name = |n: &String| {
        let known = names.iter().find(|(number, _)| number == n);
        known.map_or_else(|| n.clone(), |(_, name)| (*name).to_owned())
    };
    let modes: Vec<_> = numbers.iter().map(name).collect();
    Some((format!("{what}{sign}{}", modes.join(";")), length))
}

fn looks(rest: &[u8]) -> Option<(String, usize)> {
    let (numbers, b'm', length) = control(rest, b"")? else {
        return None;
    };
    if numbers == [""] {
        return Some(("SGR:NORMAL".into(), length));
    }
    let look = |n: &String| {
        // "01" is no number that the table has.
        let known = n.parse::<usize>().ok().filter(|v| v.to_string() == *n);
        let name = known.and_then(|v| LOOKS.get(v));
        name.map_or_else(|| n.clone(), |name| (*name).to_owned())
    };
    let set: Vec<_> = numbers.iter().filter(|n| !n.is_empty()).map(look).collect();
    (!set.is_empty()).then(|| (format!("SGR:{}", set.join(";")), length))
}

/// What the start of a string is by the standards, and how long that is.
fn standard(rest: &[u8], lines: Option<i32>) -> Option<(String, usize)> {
    if let Some((sequence, name)) = FIXED.iter().find(|(s, _)| rest.starts_with(s)) {
        return Some(((*name).to_owned(), sequence.len()));
    }
    // The last line, and a scrolling region that is the whole screen.
    let last = lines.map(|n| n.to_string()).unwrap_or_default();
    if let Some((numbers, end, length)) = control(rest, b"") {
        let whole = numbers == [""] || !last.is_empty() && numbers == ["1", &last];
        if end == b'r' && whole {
            return Some(("RSR".into(), length));
        }
        if end == b'H' && !last.is_empty() && numbers == [&last, "1"] {
            return Some(("LL".into(), length));
        }
    }
    modes(rest, b"?", "DEC", &PRIVATE)
        .or_else(|| modes(rest, b"", "ECMA", &PUBLIC))
        .or_else(|| looks(rest))
}

/// One string of the entry, explained.
fn parts(e: &Entry, target: &Name, text: &[u8]) -> Vec<u8> {
    let mut table: Vec<_> = catalog().iter().filter(|k| serves(k, target)).collect();
    table.sort_by_key(|k| k.index);
    let strings: Vec<_> = table
        .iter()
        .filter_map(|k| match e.caps.get(k.short) {
            Some(Value::Text(t)) if !t.is_empty() => Some((k.short, t, unpadded(t))),
            _ => None,
        })
        .collect();
    let lines = match e.caps.get(b"lines".as_slice()) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    };
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(&c) = rest.first() {
        // The end of the string may differ from a capability by its padding.
        let end = unpadded(rest);
        let sent = strings.iter().find_map(|(name, t, plain)| match () {
            () if rest.starts_with(t) => Some((name, t.len())),
            () if *plain == end => Some((name, rest.len())),
            () => None,
        });
        let (name, n) = match sent {
            Some((name, n)) => (name.to_vec(), n),
            None => match standard(rest, lines) {
                Some((name, n)) => (name.into_bytes(), n),
                None => {
                    out.extend(escape(&[c], Style::Terminfo));
                    rest = &rest[1..];
                    continue;
                }
            },
        };
        out.push(b'{');
        out.extend(name);
        out.push(b'}');
        rest = &rest[n..];
    }
    out
}

/// Print what each of the strings does that the terminal has.
pub(super) fn explain(e: &Entry, out: &mut dyn Write) -> io::Result<()> {
    for target in TARGETS.iter().filter_map(|t| find(t)) {
        if let Some(Value::Text(t)) = e.caps.get(target.short) {
            let line = [target.short, b": ", &parts(e, target, t), b"\n"].concat();
            out.write_all(&line)?;
        }
    }
    Ok(())
}

#[test]
fn a_string_by_what_its_parts_do() {
    let mut e = Entry::default();
    for (name, text) in [
        ("smam", b"\x1b[?7h".as_slice()),
        ("el", b"\x1b[K$<5>"),
        ("kf1", b"\x1bOP"),
    ] {
        e.caps.insert(name.into(), Value::Text(text.to_vec()));
    }
    e.caps.insert(b"lines".to_vec(), Value::Number(24));
    let shown = |name: &str, text: &[u8]| {
        String::from_utf8(parts(&e, find(name.as_bytes()).unwrap(), text)).unwrap()
    };
    for (text, expected) in [
        (
            b"\x1b[?1049;1;6h\x1b[4;5l".as_slice(),
            "{DEC+1049;CKM;OM}{ECMA-IRM;5}",
        ),
        // smam comes after rs2 in the table, and el before it.
        (b"\x1b[?7h\x1b[K", "{DEC+AWM}{el}"),
        (b"\x1b[K\x1b[Kx", "\\E[K\\E[Kx"),
        (b"\x9b?7l\x9b4h\x9bm", "{DEC-AWM}{ECMA+IRM}{SGR:NORMAL}"),
        (b"\x1b[18;19;01;1m", "{SGR:ALT-FONT-8;ALT-FONT-9;01;+BOLD}"),
        (b"\x1b[?h\x1b[?1;h\x1b[?1", "\\E[?h\\E[?1;h\\E[?1"),
        (b"\x1b[24;1H\x1b[25;1H", "{LL}\\E[25;1H"),
        (b"\x1bOP", "\\EOP"),
    ] {
        assert_eq!(shown("rs2", text), expected);
    }
    assert_eq!(shown("smcup", b"\x1b[?7h\x1b[?25h"), "{smam}{DEC+25}");
}
