//! Variables for --expand-NAME: what --variable sets, and "{{name:function}}".
use super::{console, split};
use std::{
    io::{self, Read},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

/// The variables so far. A later one replaces an earlier one.
#[derive(Default)]
pub(crate) struct Variables(Vec<(Vec<u8>, Vec<u8>)>);

/// Why a variable or its use is an error.
pub(crate) enum Wrong {
    Expansion,
    Unread,
}

fn letter(byte: &u8) -> bool {
    byte.is_ascii_alphanumeric() || *byte == b'_'
}
fn shown(text: &[u8]) -> String {
    String::from_utf8_lossy(text).into_owned()
}

impl Variables {
    /// Take NAME=TEXT, NAME@FILE, or %NAME for a variable of the environment,
    /// which TEXT or FILE stands in for. NAME[A-B] keeps only those bytes.
    pub(crate) fn set(&mut self, given: &[u8]) -> Result<(), Wrong> {
        let imported = given.strip_prefix(b"%");
        let text = imported.unwrap_or(given);
        let (name, mut rest) = text.split_at(text.iter().take_while(|b| letter(b)).count());
        if name.is_empty() || name.len() >= 128 {
            let length = name.len();
            console::warn(&format!("Bad variable name length ({length}), skipping"));
            return Ok(());
        }
        let skip = || {
            let text = shown(text);
            console::warn(&format!("Bad --variable syntax, skipping: {text}"));
            Ok(())
        };
        let mut span = None;
        if let Some(inner) = rest.strip_prefix(b"[") {
            let (inner, after) = split(inner, b']');
            let (from, to) = split(inner, b'-');
            let number = |text: &[u8]| std::str::from_utf8(text).ok()?.parse::<usize>().ok();
            let end = if to.is_empty() {
                Some(usize::MAX)
            } else {
                number(to)
            };
            let (Some(from), Some(to), true) = (number(from), end, inner.contains(&b'-')) else {
                return skip();
            };
            span = Some((from, to));
            rest = after;
        }
        let found = imported.and_then(|_| std::env::var_os(std::ffi::OsStr::from_bytes(name)));
        let mut value = match (found, rest.split_first()) {
            (Some(value), _) => value.into_vec(),
            (None, Some((b'=', text))) => text.to_vec(),
            (None, Some((b'@', file))) => match read(file) {
                Ok(value) => value,
                Err(error) => {
                    let (file, why) = (shown(file), super::reason(&error));
                    console::detail(&format!("Failed to open {file}: {why}"));
                    return Err(Wrong::Unread);
                }
            },
            (None, None) if imported.is_some() => {
                let name = shown(name);
                let text = format!("Variable '{name}' import fail, not set");
                console::detail(&text);
                return Err(Wrong::Expansion);
            }
            (None, _) => return skip(),
        };
        if let Some((from, to)) = span {
            value.truncate(to.saturating_add(1));
            value.drain(..from.min(value.len()));
        }
        self.0.retain(|(old, _)| old != name);
        self.0.push((name.to_vec(), value));
        Ok(())
    }

    /// Put the values in the place of the names. "\{{" stands for "{{".
    pub(crate) fn expand(&self, text: &[u8]) -> Result<Vec<u8>, Wrong> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(at) = rest.windows(2).position(|pair| pair == b"{{") {
            if rest[..at].ends_with(b"\\") {
                out.extend(&rest[..at - 1]);
                out.extend(b"{{");
                rest = &rest[at + 2..];
                continue;
            }
            out.extend(&rest[..at]);
            let inner = &rest[at + 2..];
            let Some(end) = inner.windows(2).position(|pair| pair == b"}}") else {
                let text = shown(text);
                console::warn(&format!("missing close '}}}}' in '{text}'"));
                rest = &rest[at..];
                break;
            };
            let whole = &rest[at..at + end + 4];
            rest = &inner[end + 2..];
            let mut parts = inner[..end].splitn(2, |b| *b == b':');
            let name = parts.next().unwrap_or_default();
            if name.is_empty() || name.len() >= 128 {
                let text = shown(whole);
                console::warn(&format!("bad variable name length '{text}'"));
                out.extend(whole);
                continue;
            }
            if !name.iter().all(|b| letter(b)) {
                console::warn(&format!("bad variable name: {}", shown(name)));
                out.extend(whole);
                continue;
            }
            let value = self.0.iter().find(|(own, _)| own == name);
            let mut value = value.map(|(_, value)| value.clone()).unwrap_or_default();
            if let Some(functions) = parts.next() {
                for (at, function) in functions.split(|b| *b == b':').enumerate() {
                    let Some(new) = apply(function, &value) else {
                        let before: usize = functions
                            .split(|b| *b == b':')
                            .take(at)
                            .map(|word| word.len() + 1)
                            .sum();
                        let left = shown(&functions[before..]);
                        console::detail(&format!("unknown variable function in ':{left}'"));
                        return Err(Wrong::Expansion);
                    };
                    value = new;
                }
            }
            if value.contains(&0) {
                console::detail("variable contains null byte");
                return Err(Wrong::Expansion);
            }
            out.extend(value);
        }
        out.extend(rest);
        Ok(out)
    }
}

/// The bytes of a file, or of standard input for "-".
fn read(name: &[u8]) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    if name == b"-" {
        return io::stdin().read_to_end(&mut data).map(|_| data);
    }
    std::fs::read(std::ffi::OsStr::from_bytes(name))
}

fn apply(function: &[u8], value: &[u8]) -> Option<Vec<u8>> {
    Some(match function {
        b"trim" => value.trim_ascii().to_vec(),
        b"json" => json(value),
        b"url" => escape(value),
        b"b64" => bu_http::auth::base64(value),
        b"64dec" => decode(value).unwrap_or_else(|| b"[64dec-fail]".to_vec()),
        _ => return None,
    })
}

/// The inside of a JSON string (RFC 8259 section 7).
pub(crate) fn json(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in text {
        match byte {
            b'"' => out.extend(b"\\\""),
            b'\\' => out.extend(b"\\\\"),
            8 => out.extend(b"\\b"),
            12 => out.extend(b"\\f"),
            b'\n' => out.extend(b"\\n"),
            b'\r' => out.extend(b"\\r"),
            b'\t' => out.extend(b"\\t"),
            0..32 => out.extend(format!("\\u{byte:04x}").bytes()),
            _ => out.push(byte),
        }
    }
    out
}

/// Every byte but the unreserved ones as an escape (RFC 3986 section 2).
pub(crate) fn escape(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in text {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte);
        } else {
            out.extend(format!("%{byte:02X}").bytes());
        }
    }
    out
}

/// The bytes behind base64 (RFC 4648 section 4), or None for other text.
pub(crate) fn decode(text: &[u8]) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() % 4 != 0 {
        return None;
    }
    let digits = text.strip_suffix(b"=").unwrap_or(text);
    let digits = digits.strip_suffix(b"=").unwrap_or(digits);
    let mut out = Vec::new();
    let (mut bits, mut held) = (0_u32, 0);
    for &byte in digits {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
            bits &= (1 << held) - 1;
        }
    }
    Some(out)
}

/// What the reference sends for each of these.
#[test]
fn values_and_functions() {
    let mut variables = Variables::default();
    for text in ["x=a b/c", "v[1-3]=line", "w[2-]=abcdef", "b=YWI=", "x y=1"] {
        assert!(variables.set(text.as_bytes()).is_ok());
    }
    for (text, want) in [
        ("{{x:url}}", "a%20b%2Fc"),
        ("{{v}}{{w}}", "inecdef"),
        ("{{b:64dec}} {{ b }} {{b:trim", "ab {{ b }} {{b:trim"),
        ("\\{{x}}|{{nope}}|", "{{x}}||"),
        ("{{x:trim:b64}}", "YSBiL2M="),
        ("{{x:64dec}}", "[64dec-fail]"),
        ("{{}}", "{{}}"),
    ] {
        let found = variables.expand(text.as_bytes()).ok();
        assert_eq!(found.as_deref(), Some(want.as_bytes()), "{text}");
    }
    assert!(variables.expand(b"{{x:foo}}").is_err());
    assert_eq!(json(b"a\"\\\n\x01"), b"a\\\"\\\\\\n\\u0001");
}
