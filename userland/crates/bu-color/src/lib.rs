//! LS_COLORS on UTF-8 names. Control strings are bytes, including NUL.
//! The caller classifies the entry (di, fi, ln, ex, ...) before rendering.
#![forbid(unsafe_code)]
use std::{collections::BTreeMap, iter::Peekable, slice::Iter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Auto,
    Always,
    Never,
}
impl When {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "always" => Some(Self::Always),
            "never" => Some(Self::Never),
            _ => None,
        }
    }
    pub fn enabled(self, tty: bool) -> bool {
        self == Self::Always || self == Self::Auto && tty
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    MissingEquals,
    UnknownKey,
    BadEscape,
}

type Input<'a> = Peekable<Iter<'a, u8>>;
fn field(input: &mut Input<'_>, key: bool) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    while let Some(&b) = input.next() {
        match b {
            b'=' if key => return Ok(out),
            b':' => break,
            b'^' => out.push(match *input.next().ok_or(Error::BadEscape)? {
                b'?' => 127,
                c @ 64..=126 => c & 31,
                _ => return Err(Error::BadEscape),
            }),
            b'\\' => {
                let code = *input.next().ok_or(Error::BadEscape)?;
                out.push(match code {
                    b'a' => 7,
                    b'b' => 8,
                    b'e' | b'E' => 27,
                    b'f' => 12,
                    b'n' => 10,
                    b'r' => 13,
                    b't' => 9,
                    b'v' => 11,
                    b'_' => 32,
                    b'?' => 127,
                    b'0'..=b'7' | b'x' | b'X' => {
                        let octal = code.is_ascii_digit();
                        let radix = if octal { 8 } else { 16 };
                        let mut n = if octal { u32::from(code - b'0') } else { 0 };
                        let mut any = octal;
                        while let Some(d) = input.peek().and_then(|&&c| (c as char).to_digit(radix))
                        {
                            n = n * radix + d;
                            if n > 255 {
                                return Err(Error::BadEscape);
                            }
                            any = true;
                            input.next();
                        }
                        if !any {
                            return Err(Error::BadEscape);
                        }
                        n as u8
                    }
                    other => other,
                });
            }
            _ => out.push(b),
        }
    }
    if key {
        Err(Error::MissingEquals)
    } else {
        Ok(out)
    }
}

#[derive(Debug)]
pub struct Colors {
    codes: BTreeMap<Vec<u8>, Vec<u8>>,
    suffixes: Vec<(Vec<u8>, Vec<u8>)>,
}
impl Colors {
    pub fn parse(spec: &str) -> Result<Self, Error> {
        let mut codes = BTreeMap::new();
        for (key, value) in [
            ("lc", "\x1b["),
            ("rc", "m"),
            ("rs", "0"),
            ("di", "01;34"),
            ("ln", "01;36"),
            ("pi", "33"),
            ("so", "01;35"),
            ("bd", "01;33"),
            ("cd", "01;33"),
            ("ex", "01;32"),
            ("su", "37;41"),
            ("sg", "30;43"),
            ("tw", "30;42"),
            ("ow", "34;42"),
            ("st", "37;44"),
        ] {
            codes.insert(key.as_bytes().to_vec(), value.as_bytes().to_vec());
        }
        let mut suffixes = Vec::new();
        let mut input = spec.as_bytes().iter().peekable();
        while let Some(&&next) = input.peek() {
            if next == b':' {
                input.next();
                continue;
            }
            let key = field(&mut input, true)?;
            let value = field(&mut input, false)?;
            if let Some(suffix) = key.strip_prefix(b"*") {
                suffixes.push((suffix.to_vec(), value));
            } else if codes.contains_key(&key)
                || matches!(
                    key.as_slice(),
                    b"no" | b"fi" | b"ec" | b"or" | b"mi" | b"mh" | b"ca" | b"do" | b"cl"
                )
            {
                codes.insert(key, value);
            } else {
                return Err(Error::UnknownKey);
            }
        }
        Ok(Self { codes, suffixes })
    }
    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.codes.get(key.as_bytes()).map(Vec::as_slice)
    }
    /// Whether a key has a color. An empty code and 0 are none.
    pub fn is_set(&self, key: &str) -> bool {
        self.get(key)
            .is_some_and(|code| !matches!(code, b"" | b"0" | b"00"))
    }
    pub fn link_target(&self) -> bool {
        self.get("ln") == Some(b"target")
    }
    /// Last matching suffix wins. Different colors for case variants request
    /// case-sensitive matching for that suffix.
    pub fn for_name(&self, kind: &str, name: impl AsRef<[u8]>) -> Option<&[u8]> {
        let name = name.as_ref();
        if kind == "fi" {
            for (suffix, color) in self.suffixes.iter().rev() {
                let Some(start) = name.len().checked_sub(suffix.len()) else {
                    continue;
                };
                let tail = &name[start..];
                if tail == suffix
                    || (tail.eq_ignore_ascii_case(suffix)
                        && !self.suffixes.iter().any(|(s, c)| {
                            s != suffix && s.eq_ignore_ascii_case(suffix) && c != color
                        }))
                {
                    return Some(color);
                }
            }
        }
        if kind == "ln" && self.link_target() {
            return None;
        }
        self.get(kind)
    }
    pub fn stream(&self, enabled: bool) -> Stream<'_> {
        Stream {
            colors: self,
            enabled,
            started: false,
            normal: false,
        }
    }
}
pub struct Stream<'a> {
    colors: &'a Colors,
    enabled: bool,
    started: bool,
    /// Whether the text around the names has a color of its own.
    normal: bool,
}
impl Stream<'_> {
    /// Write what gives the text around a name the color of `no`, if that has one. It
    /// ends with the name.
    pub fn normal(&mut self, out: &mut Vec<u8>) {
        self.normal = self.enabled && self.colors.is_set("no");
        if self.normal {
            self.first(out);
            self.code(out, &["lc", "no", "rc"]);
        }
    }
    /// The first color has the code that ends one before it.
    fn first(&mut self, out: &mut Vec<u8>) {
        if !std::mem::replace(&mut self.started, true) {
            self.end(out);
        }
    }
    fn code(&self, out: &mut Vec<u8>, keys: &[&str]) {
        for key in keys {
            out.extend_from_slice(self.colors.get(key).unwrap_or_default());
        }
    }
    /// Write the last code after all names, which a terminal of another kind needs.
    pub fn finish(&self, out: &mut Vec<u8>) {
        let ends = ["lc", "rc"].map(|key| self.colors.get(key));
        if self.started && ends != [Some(&b"\x1b["[..]), Some(b"m")] {
            self.code(out, &["lc", "rc"]);
        }
    }
    pub fn paint(&mut self, kind: &str, name: impl AsRef<[u8]>) -> Vec<u8> {
        let name = name.as_ref();
        let mut out = Vec::new();
        let is_colored = self.start(&mut out, kind, name);
        out.extend_from_slice(name);
        if is_colored {
            self.end(&mut out);
        }
        out
    }
    /// Write what turns the color of a file on, if it has one, or if the text around it
    /// has. A program can show the name in another form, which has no part in its color.
    pub fn start(&mut self, out: &mut Vec<u8>, kind: &str, name: &[u8]) -> bool {
        let c = self.colors;
        if !self.enabled {
            return false;
        }
        let Some(code) = c.for_name(kind, name) else {
            return self.normal;
        };
        if self.normal {
            self.code(out, &["lc", "rc"]);
        }
        self.first(out);
        self.code(out, &["lc"]);
        out.extend_from_slice(code);
        self.code(out, &["rc"]);
        true
    }
    /// Whether a name with a color was written. The first one has the code that
    /// ends a color before it too, which the caller writes itself where that
    /// name is not the first one that it shows.
    pub fn replace_started(&mut self, started: bool) -> bool {
        std::mem::replace(&mut self.started, started)
    }
    /// Write what turns the color off.
    pub fn end(&self, out: &mut Vec<u8>) {
        let c = self.colors;
        if let Some(ec) = c.get("ec") {
            out.extend_from_slice(ec)
        } else {
            self.code(out, &["lc", "rs", "rc"]);
        }
    }
}
