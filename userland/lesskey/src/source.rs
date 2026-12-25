//! The source form that lesskey(1) documents. less(1) reads it as well.
use super::{COMMAND, EDIT, SPECIAL};

/// The less whose commands these are, which `#version` compares with.
const VERSION: u32 = 668;

/// One key of a binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Byte(u8),
    /// The letter that follows `\k`.
    Special(u8),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Command,
    Edit,
    Env,
}
/// What one line of a source says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Binding {
        section: Section,
        keys: Vec<Key>,
        action: &'static str,
        extra: Option<Vec<u8>>,
    },
    Stop(Section),
    Variable {
        name: Vec<u8>,
        append: bool,
        value: Vec<u8>,
    },
}
/// A line, counted from 1, and what is wrong with it.
#[derive(Debug, PartialEq, Eq)]
pub struct Fault {
    pub line: usize,
    pub what: Vec<u8>,
}

/// The entries of a source in their order, or every fault that it has.
pub fn parse(source: &[u8]) -> Result<Vec<Entry>, Vec<Fault>> {
    let mut entries = Vec::new();
    let mut faults = Vec::new();
    let mut section = Section::Command;
    for (number, line) in source.split(|&c| c == b'\n').enumerate() {
        let mut fault = |what| {
            faults.push(Fault {
                line: number + 1,
                what,
            })
        };
        let end = line.iter().position(|&c| c == 0).unwrap_or(line.len());
        let mut line = &line[..end];
        while let Some(rest) = line.strip_suffix(b"\r") {
            line = rest
        }
        if line.starts_with(b"#command") {
            section = Section::Command
        } else if line.starts_with(b"#line-edit") {
            section = Section::Edit
        } else if line.starts_with(b"#env") {
            section = Section::Env
        } else if line.starts_with(b"#stop") {
            entries.push(Entry::Stop(section))
        } else {
            let line = uncommented(line);
            let line = match line.strip_prefix(b"#version").map(conditional) {
                None => line,
                Some(Ok(rest)) => rest.unwrap_or_default(),
                Some(Err(what)) => {
                    fault(what);
                    continue;
                }
            };
            let line = line.trim_ascii_start();
            let entry = match line {
                [] | [b'#', ..] => continue,
                _ if section == Section::Env => variable(line),
                _ => binding(line, section, &mut fault),
            };
            match entry {
                Ok(entry) => entries.push(entry),
                Err(what) => fault(what),
            }
        }
    }
    if faults.is_empty() {
        Ok(entries)
    } else {
        Err(faults)
    }
}

/// What stands behind `#version` and the comparison, if that is true.
fn conditional(rest: &[u8]) -> Result<Option<&[u8]>, Vec<u8>> {
    let rest = rest.trim_ascii_start();
    let end = match rest {
        [b'<' | b'>' | b'=' | b'!', b'=', ..] => 2,
        [b'<' | b'>' | b'=', ..] => 1,
        _ => {
            let shown = rest.first().copied().unwrap_or(b'\n');
            return Err([
                b"invalid operator '",
                [shown].as_slice(),
                b"' in #version line",
            ]
            .concat());
        }
    };
    let (op, rest) = rest.split_at(end);
    let rest = rest.trim_ascii_start();
    let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
    let (number, rest) = rest.split_at(digits);
    let number = std::str::from_utf8(number)
        .ok()
        .and_then(|s| s.parse().ok());
    let Some(number) = number else {
        return Err(b"non-numeric version number in #version line".to_vec());
    };
    let applies = match op {
        b">" => VERSION > number,
        b">=" => VERSION >= number,
        b"<" => VERSION < number,
        b"<=" => VERSION <= number,
        b"!=" => VERSION != number,
        _ => VERSION == number,
    };
    Ok(applies.then_some(rest))
}

/// A line without the comment at its end. The first character is not looked at.
fn uncommented(line: &[u8]) -> &[u8] {
    let mut escaped = false;
    let end = line.iter().enumerate().position(|(i, &c)| {
        let comment = i > 0 && c == b'#' && !escaped;
        escaped = c == b'\\' && !escaped;
        comment
    });
    &line[..end.unwrap_or(line.len())]
}

/// Up to three octal digits, and what follows them.
fn octal(text: &[u8]) -> (u8, &[u8]) {
    let len = text.iter().take(3).take_while(|c| matches!(c, b'0'..=b'7'));
    let (digits, rest) = text.split_at(len.count());
    let value = |n: u8, d: &u8| n.wrapping_mul(8) + (d - b'0');
    (digits.iter().fold(0, value), rest)
}

/// The byte that a description starts with, and the rest. An escape that the
/// line ends in is the byte 0.
fn byte(text: &[u8]) -> (u8, &[u8]) {
    match text {
        [b'^', c, rest @ ..] => (c & 31, rest),
        [b'\\', b'0'..=b'7', ..] => octal(&text[1..]),
        [b'\\', c, rest @ ..] => {
            let c = match c {
                b'b' => 8,
                b'e' => 27,
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                c => *c,
            };
            (c, rest)
        }
        [b'^' | b'\\'] | [] => (0, &[]),
        [c, rest @ ..] => (*c, rest),
    }
}

/// The bytes that a value or an extra string stands for, which end at a 0.
fn string(mut text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while !text.is_empty() {
        let (c, rest) = byte(text);
        if c == 0 {
            break;
        }
        out.push(c);
        text = rest;
    }
    out
}

fn variable(line: &[u8]) -> Result<Entry, Vec<u8>> {
    let end = line
        .iter()
        .position(|&c| c == b'=' || c.is_ascii_whitespace());
    let (name, rest) = line.split_at(end.unwrap_or(line.len()));
    let rest = rest.trim_ascii_start();
    let (name, rest) = match name.strip_suffix(b"+") {
        Some(name) if rest.starts_with(b"=") => (name, Some((true, &rest[1..]))),
        _ => match rest {
            [b'+', b'=', rest @ ..] => (name, Some((true, rest))),
            [b'=', rest @ ..] => (name, Some((false, rest))),
            _ => (name, None),
        },
    };
    let Some((append, value)) = rest.filter(|_| !name.is_empty()) else {
        return Err(b"missing = in variable definition".to_vec());
    };
    Ok(Entry::Variable {
        name: name.to_vec(),
        append,
        value: string(value.trim_ascii_start()),
    })
}

fn binding(
    line: &[u8],
    section: Section,
    fault: &mut impl FnMut(Vec<u8>),
) -> Result<Entry, Vec<u8>> {
    let mut keys = Vec::new();
    let mut rest = line;
    while rest.first().is_some_and(|c| !c.is_ascii_whitespace()) {
        if let Some(tail) = rest.strip_prefix(b"\\k") {
            let name = tail.first().copied().unwrap_or(0);
            if name != b' ' && SPECIAL.contains(&name) {
                keys.push(Key::Special(name))
            } else {
                fault([b"invalid escape sequence \"\\k", [name].as_slice(), b"\""].concat())
            }
            rest = tail.get(1..).unwrap_or_default();
        } else {
            let (c, tail) = byte(rest);
            keys.push(Key::Byte(c));
            rest = tail;
        }
    }
    let rest = rest.trim_ascii_start();
    if rest.is_empty() {
        return Err(b"missing action".to_vec());
    }
    let end = rest.iter().position(u8::is_ascii_whitespace);
    let (name, extra) = rest.split_at(end.unwrap_or(rest.len()));
    let extra = extra.trim_ascii_start();
    let actions = if section == Section::Edit {
        EDIT
    } else {
        COMMAND
    };
    let action = actions.iter().find(|(known, _)| known.as_bytes() == name);
    let Some(&(action, _)) = action else {
        return Err([b"unknown action: \"", name, b"\""].concat());
    };
    Ok(Entry::Binding {
        section,
        keys,
        action,
        extra: (!extra.is_empty()).then(|| string(extra)),
    })
}
