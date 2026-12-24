//! less(1) -D color grammar and ECMA-48 SGR. Default palette from the
//! status capture. Only numeric SGR parameters reach the terminal.
use super::{glyph::BOTH, Options};
use std::{
    borrow::Cow,
    ffi::OsString,
    io::{self, Write},
    os::unix::ffi::OsStringExt,
};

/// The value of a variable that has nothing but colors and fonts in it, so that it
/// cannot do anything else to the terminal.
pub fn colors_only(value: OsString) -> Option<Vec<u8>> {
    let value = value.into_vec();
    let mut parts = value.split_inclusive(|&c| c == b'm');
    let plain = parts.all(|part| {
        let body = part
            .strip_prefix(b"\x1b[")
            .and_then(|s| s.strip_suffix(b"m"));
        body.is_some_and(|s| s.iter().all(|c| c.is_ascii_digit() || b";:".contains(c)))
    });
    plain.then_some(value)
}

pub fn color(mut spec: &[u8]) -> io::Result<Vec<u8>> {
    let mut sgr = Vec::new();
    let invalid = || io::Error::other("invalid color");
    if let Some(s) = spec.strip_prefix(b"+") {
        sgr.push(b'+');
        spec = s
    }
    let numeric = spec.iter().any(|b| b.is_ascii_digit() || *b == b'.');
    for bg in [false, true] {
        let Some((&c, rest)) = spec.split_first() else {
            break;
        };
        if numeric {
            let count = spec
                .iter()
                .take_while(|b| b.is_ascii_digit() || **b == b'-')
                .count();
            let num = &spec[..count];
            spec = &spec[count..];
            if !num.is_empty() && num != b"-" {
                let code = std::str::from_utf8(num)
                    .ok()
                    .and_then(|s| s.parse::<u8>().ok())
                    .ok_or_else(invalid)?;
                write!(sgr, "\x1b[{};5;{code}m", if bg { 48 } else { 38 })?;
            }
            if let Some(s) = spec.strip_prefix(b".") {
                spec = s
            } else {
                break;
            }
        } else if c == b'-' {
            spec = rest
        } else if let Some(n) = b"krgybmcw"
            .iter()
            .position(|&x| x == c.to_ascii_lowercase())
        {
            let code = n + if bg { 40 } else { 30 } + if c.is_ascii_uppercase() { 60 } else { 0 };
            write!(sgr, "\x1b[{code}m")?;
            spec = rest;
        } else {
            break;
        }
    }
    for c in spec {
        let n = match c {
            b's' | b'~' => 7,
            b'u' | b'_' => 4,
            b'd' | b'*' => 1,
            b'l' | b'&' => 5,
            _ => return Err(invalid()),
        };
        write!(sgr, "\x1b[{n}m")?;
    }
    Ok(sgr)
}

impl Options {
    /// Lines are cut at the right edge with -S, and always with a header.
    pub fn chops(&self) -> bool {
        self.chop || self.header != 0 || self.columns != 0
    }

    pub fn style(&self, kind: u8) -> Cow<'_, [u8]> {
        if kind == BOTH {
            return Cow::Owned([self.style(b'u'), self.style(b'd')].concat());
        }
        let (class, font, usual): (u8, _, &[u8]) = match kind {
            b'N' | b'd' => (b'd', 0, b"\x1b[1m"),
            b'u' => (b'u', 1, b"\x1b[4m"),
            _ => (b's', 2, b"\x1b[7m"),
        };
        let normal = self.fonts[font].as_deref().unwrap_or(usual);
        if let Some(style) = self.charset.style.filter(|_| matches!(kind, b'B' | b'C')) {
            return Cow::Borrowed(style);
        }
        if self.use_color {
            if let Some(s) = self.colors.get(&kind) {
                return Cow::Owned(
                    [if class == b'd' { normal } else { b"" }, s.as_slice()].concat(),
                );
            }
            // less 668 --use-color, xterm (status and search).
            let palette: &[u8] = match kind {
                b'P' => b"\x1b[30;106m",
                b'S' => b"\x1b[30;102m",
                b'R' => b"\x1b[30;46m",
                b'N' => b"\x1b[1;36m",
                b'W' => b"\x1b[97;45m",
                b'M' => b"\x1b[97;44m",
                b'E' => b"\x1b[30;103m",
                b'C' => b"\x1b[30;101m",
                _ => b"",
            };
            if !palette.is_empty() {
                return Cow::Borrowed(palette);
            }
        }
        if let Some(s) = self.colors.get(&class) {
            return if let Some(extra) = s.strip_prefix(b"+") {
                Cow::Owned([normal, extra].concat())
            } else {
                Cow::Borrowed(s)
            };
        }
        Cow::Borrowed(normal)
    }
}
