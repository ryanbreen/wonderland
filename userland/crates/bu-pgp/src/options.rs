//! The words of a command line, and the lines of a file with options, which both programs read the
//! same way: options come first, and what follows the first other word is no option any more.
use std::ffi::{OsStr, OsString};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Takes {
    Nothing,
    Value,
}
#[derive(Clone, Copy, Debug)]
pub struct Known {
    pub name: &'static str,
    pub short: Option<char>,
    pub takes: Takes,
    /// Something to do, which has no place in a file.
    pub is_command: bool,
}
/// An option without a value, and one with it.
pub const fn flag(name: &'static str) -> Known {
    Known {
        name,
        short: None,
        takes: Takes::Nothing,
        is_command: false,
    }
}
pub const fn value(name: &'static str) -> Known {
    Known {
        takes: Takes::Value,
        ..flag(name)
    }
}
pub const fn command(name: &'static str) -> Known {
    Known {
        is_command: true,
        ..flag(name)
    }
}
impl Known {
    pub const fn or(self, short: char) -> Self {
        Self {
            short: Some(short),
            ..self
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Given {
    pub name: &'static str,
    pub value: OsString,
}
/// The option that a word stands for, whole or as far as it is the only one that begins so.
fn long(table: &[Known], word: &str) -> Result<Known, String> {
    if let Some(own) = table.iter().find(|own| own.name == word) {
        return Ok(*own);
    }
    let mut fits = table.iter().filter(|own| own.name.starts_with(word));
    match (fits.next(), fits.next()) {
        (Some(own), None) if !word.is_empty() => Ok(*own),
        (Some(_), Some(_)) => Err(format!("option \"--{word}\" is ambiguous")),
        _ => Err(format!("invalid option \"--{word}\"")),
    }
}
/// The options and the other words of a command line.
pub fn parse(
    table: &[Known],
    args: impl Iterator<Item = OsString>,
) -> Result<(Vec<Given>, Vec<OsString>), String> {
    let mut given = Vec::new();
    let operands = parse_into(table, args, &mut given)?;
    Ok((given, operands))
}
/// The same for whoever wants to know what came before a mistake.
pub fn parse_into(
    table: &[Known],
    args: impl Iterator<Item = OsString>,
    given: &mut Vec<Given>,
) -> Result<Vec<OsString>, String> {
    let mut rest = args.peekable();
    while let Some(word) = rest.next_if(|own| own.len() > 1 && starts(own, b"-")) {
        if word == "--" {
            break;
        }
        let raw = word.as_encoded_bytes();
        if let Some(raw) = raw.strip_prefix(b"--") {
            let end = raw.iter().position(|b| *b == b'=');
            let name = &raw[..end.unwrap_or(raw.len())];
            let own = long(table, &String::from_utf8_lossy(name))?;
            let mut value = OsString::new();
            if own.takes == Takes::Value {
                let next = match end {
                    // Only a passphrase can be an empty one.
                    Some(end) => Some(cut(raw, end + 1))
                        .filter(|value| !value.is_empty() || own.name == "passphrase"),
                    None => rest.next(),
                };
                let missing = || {
                    let word = crate::say::shown(word.as_encoded_bytes());
                    format!("missing argument for option \"{word}\"")
                };
                value = next.ok_or_else(missing)?;
            }
            let name = own.name;
            given.push(Given { name, value });
            continue;
        }
        let mut at = 1;
        while let Some(b) = raw.get(at) {
            let c = char::from(*b);
            at += 1;
            let own = table.iter().find(|own| own.short == Some(c));
            let own = own.ok_or_else(|| {
                let word = crate::say::shown(&[b'-', *b]);
                format!("invalid option \"{word}\"")
            })?;
            let mut value = OsString::new();
            if own.takes == Takes::Value {
                let next = match at < raw.len() {
                    true => Some(cut(raw, at)),
                    false => rest.next(),
                };
                value = next.ok_or_else(|| format!("missing argument for option \"-{c}\""))?;
                at = raw.len();
            }
            let name = own.name;
            given.push(Given { name, value });
        }
    }
    Ok(rest.collect())
}
fn starts(own: &OsStr, with: &[u8]) -> bool {
    own.as_encoded_bytes().starts_with(with)
}
fn cut(raw: &[u8], from: usize) -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(raw[from..].to_vec())
}
/// The options in a file, one for each line. An error has the number of its line.
pub fn file(table: &[Known], raw: &[u8]) -> Result<Vec<Given>, (usize, &'static str)> {
    let mut given = Vec::new();
    // Options of other programs that share the file.
    let mut ignored: Vec<Vec<u8>> = Vec::new();
    for (at, line) in raw.split(|b| *b == b'\n').enumerate() {
        let line = line.trim_ascii();
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let end = line.iter().position(u8::is_ascii_whitespace);
        let (name, rest) = line.split_at(end.unwrap_or(line.len()));
        let mut rest = rest.trim_ascii();
        if name == b"ignore-invalid-option" {
            let names = rest.split(u8::is_ascii_whitespace);
            ignored.extend(names.map(<[u8]>::to_vec));
            continue;
        }
        let own = table.iter().find(|own| own.name.as_bytes() == name);
        let Some(own) = own.filter(|own| !own.is_command) else {
            if ignored.iter().any(|own| own == name) {
                continue;
            }
            return Err((at + 1, "invalid option"));
        };
        if let [b'"', own @ .., b'"'] = rest {
            rest = own;
        }
        match own.takes {
            Takes::Value if rest.is_empty() => return Err((at + 1, "missing argument")),
            Takes::Nothing if !rest.is_empty() => return Err((at + 1, "argument not expected")),
            _ => {}
        }
        given.push(Given {
            name: own.name,
            value: cut(rest, 0),
        });
    }
    Ok(given)
}
/// A number as options have it. Zero for anything else.
pub fn number(text: &OsStr) -> i64 {
    let text = text.to_string_lossy();
    let text = text.trim();
    let (sign, own) = match text.strip_prefix('-') {
        Some(own) => (-1, own),
        None => (1, text),
    };
    let end = own.find(|c: char| !c.is_ascii_digit());
    let own = own[..end.unwrap_or(own.len())].parse();
    sign * own.unwrap_or(0)
}

#[test]
fn options_end_at_the_first_other_word() {
    let table = [
        flag("verbose").or('v'),
        value("output").or('o'),
        command("verify"),
    ];
    let run = |own: &[&str]| {
        let (given, rest) = parse(&table, own.iter().map(OsString::from))?;
        let given = given
            .iter()
            .map(|own| format!("{}={}", own.name, own.value.display()));
        Ok::<_, String>((given.collect::<Vec<_>>().join(" "), rest.len()))
    };
    let all = ["-vofile", "--veri", "--output=x", "-o", "-v", "y", "-v"];
    let told = "verbose= output=file verify= output=x output=-v";
    assert_eq!(run(&all), Ok((told.into(), 2)));
    let bad = run(&["--ver"]).unwrap_err();
    assert_eq!(bad, "option \"--ver\" is ambiguous");
}
