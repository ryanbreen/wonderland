//! fb.modes(5), the file of modes. The words, and what is an error, are those of
//! Debian's fbset 2.1, which reads the whole file before it looks for a mode. But
//! it refuses two things that it prints itself, and this one takes them: a number
//! below 0, and true or false for gsync.
use crate::work::{colors, number, one_scan, set, NAMED_SYNC, SYNC};
use bu_sys::console::frame::{Settings, DOUBLE, INTERLACED};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

/// The file without -db.
pub const DATABASE: &str = "/etc/fb.modes";

/// A mode's name and settings.
pub type Entry = (Vec<u8>, Settings);

const WORDS: [&str; 21] = [
    "mode",
    "endmode",
    "geometry",
    "timings",
    "hsync",
    "vsync",
    "csync",
    "gsync",
    "extsync",
    "bcast",
    "sync",
    "laced",
    "double",
    "accel",
    "nonstd",
    "grayscale",
    "rgba",
    "low",
    "high",
    "true",
    "false",
];

/// One piece of the file. A word is in lower case.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Token<'a> {
    Word(String),
    Name(&'a [u8]),
    Number(u32),
    /// Digits with a slash or a comma.
    Colors(&'a [u8]),
    End,
}

struct Reader<'a> {
    rest: &'a [u8],
    line: usize,
    token: Token<'a>,
}

/// What is wrong, after the file and the line if it is the form.
enum Fault {
    Form(String),
    Colors(String),
}
type Result<T> = std::result::Result<T, Fault>;

fn syntax<T>() -> Result<T> {
    Err(Fault::Form("syntax error".to_owned()))
}

impl<'a> Reader<'a> {
    /// Take the bytes for which `f` holds.
    fn run(&mut self, f: impl Fn(&u8) -> bool) -> &'a [u8] {
        let count = self.rest.iter().take_while(|b| f(b)).count();
        let (run, rest) = self.rest.split_at(count);
        self.rest = rest;
        run
    }

    fn read(&mut self) -> Result<Token<'a>> {
        loop {
            match self.rest.first() {
                Some(b' ' | b'\t') => drop(self.run(|b| matches!(b, b' ' | b'\t'))),
                Some(b'#') => drop(self.run(|b| *b != b'\n')),
                Some(b'\n') => {
                    self.line += 1;
                    self.rest = &self.rest[1..];
                }
                _ => break,
            }
        }
        let start = self.rest;
        let Some(first) = start.first() else {
            return Ok(Token::End);
        };
        if first.is_ascii_alphabetic() {
            let text = String::from_utf8_lossy(self.run(u8::is_ascii_alphanumeric));
            let word = text.to_ascii_lowercase();
            return match WORDS.contains(&word.as_str()) {
                true => Ok(Token::Word(word)),
                false => Err(Fault::Form(format!("Unknown keyword `{text}'"))),
            };
        }
        if let [b'-', b'0'..=b'9', ..] = start {
            self.rest = &start[1..];
            let digits = self.run(u8::is_ascii_digit);
            return Ok(Token::Number(number(&start[..=digits.len()]).0));
        }
        if matches!(first, b'0'..=b'9' | b'/' | b',') {
            let run = self.run(|b| matches!(b, b'0'..=b'9' | b'/' | b','));
            if run.iter().any(|b| !b.is_ascii_digit()) {
                return Ok(Token::Colors(run));
            }
            if run == b"0" && matches!(self.rest.first(), Some(b'x' | b'X')) {
                self.rest = &self.rest[1..];
                let digits = self.run(u8::is_ascii_hexdigit);
                return Ok(Token::Number(number(&start[..2 + digits.len()]).0));
            }
            return Ok(Token::Number(number(run).0));
        }
        self.rest = &self.rest[1..];
        if *first == b'"' {
            let name = self.run(|b| !matches!(b, b'"' | b'\n'));
            if self.rest.first() == Some(&b'"') {
                self.rest = &self.rest[1..];
                return Ok(Token::Name(name));
            }
        }
        let shown = match first.is_ascii_control() {
            true => first.escape_ascii().to_string(),
            false => String::from_utf8_lossy(&[*first]).into_owned(),
        };
        Err(Fault::Form(format!("Invalid token `{shown}'")))
    }

    /// Give the token that is next, and read the one after it.
    fn take(&mut self) -> Result<Token<'a>> {
        let next = self.read()?;
        Ok(std::mem::replace(&mut self.token, next))
    }

    fn is(&self, word: &str) -> bool {
        matches!(&self.token, Token::Word(found) if found == word)
    }

    fn word(&mut self, word: &str) -> Result<()> {
        if !self.is(word) {
            return syntax();
        }
        self.take().map(drop)
    }

    fn number(&mut self) -> Result<u32> {
        let Token::Number(n) = self.token else {
            return syntax();
        };
        self.take()?;
        Ok(n)
    }

    fn numbers<const N: usize>(&mut self) -> Result<[u32; N]> {
        let mut numbers = [0; N];
        for n in &mut numbers {
            *n = self.number()?;
        }
        Ok(numbers)
    }

    /// One of two words, and whether it is the second.
    fn either(&mut self, words: [&str; 2]) -> Result<bool> {
        let second = self.is(words[1]);
        self.word(words[usize::from(second)])?;
        Ok(second)
    }

    /// One line of a mode after its timings. False says that there is none.
    fn option(&mut self, mode: &mut Settings) -> Result<bool> {
        const LEVEL: [&str; 2] = ["low", "high"];
        const TRUTH: [&str; 2] = ["false", "true"];
        let Token::Word(word) = self.token.clone() else {
            return syntax();
        };
        let bit = SYNC.iter().find(|(name, _)| *name == word);
        match (word.as_str(), bit) {
            ("gsync", Some((_, bit))) => {
                self.take()?;
                let words = if self.is("true") || self.is("false") {
                    TRUTH
                } else {
                    LEVEL
                };
                set(&mut mode.sync, *bit, self.either(words)?);
            }
            ("extsync" | "bcast", Some((_, bit))) => {
                self.take()?;
                set(&mut mode.sync, *bit, self.either(TRUTH)?);
            }
            (_, Some((_, bit))) => {
                self.take()?;
                set(&mut mode.sync, *bit, self.either(LEVEL)?);
            }
            ("sync", _) => {
                self.take()?;
                mode.sync = (mode.sync & NAMED_SYNC) | self.number()?;
            }
            ("nonstd", _) => {
                self.take()?;
                mode.nonstd = self.number()?;
            }
            ("laced" | "double", _) => {
                self.take()?;
                let bit = if word == "laced" { INTERLACED } else { DOUBLE };
                set(&mut mode.scan, bit, self.either(TRUTH)?);
            }
            ("accel", _) => {
                self.take()?;
                mode.accel = self.either(TRUTH)?.into();
            }
            ("grayscale", _) => {
                self.take()?;
                mode.grayscale = self.either(TRUTH)?.into();
            }
            ("rgba", _) => {
                self.take()?;
                let Token::Colors(text) = self.token else {
                    return syntax();
                };
                mode.colors = colors(text).map_err(Fault::Colors)?;
                self.take()?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn mode(&mut self, timed: bool) -> Result<Entry> {
        self.word("mode")?;
        let Token::Name(name) = self.token else {
            return syntax();
        };
        self.take()?;
        // The manual page calls false the default of accel, and the original
        // has true.
        let mut mode = Settings {
            accel: 1,
            ..Settings::default()
        };
        self.word("geometry")?;
        mode.geometry = self.numbers()?;
        if timed || self.is("timings") {
            self.word("timings")?;
            mode.timings = self.numbers()?;
        }
        while self.option(&mut mode)? {}
        mode.scan = one_scan(mode.scan);
        match self.is("endmode") {
            true => Ok((name.to_owned(), mode)),
            false => syntax(),
        }
    }

    fn modes(&mut self, timed: bool) -> Result<Vec<Entry>> {
        let mut modes: Vec<Entry> = Vec::new();
        self.take()?;
        while self.token != Token::End {
            let (name, mode) = self.mode(timed)?;
            if modes.iter().any(|(other, _)| *other == name) {
                let name = String::from_utf8_lossy(&name).replace(char::is_control, "?");
                return Err(Fault::Form(format!("Duplicate mode name `{name}'")));
            }
            modes.push((name, mode));
            self.word("endmode")?;
        }
        Ok(modes)
    }
}

/// The modes in `text`, which is the file `shown`. `timed` says that each one
/// needs its timings.
pub fn read(text: &[u8], shown: &str, timed: bool) -> std::result::Result<Vec<Entry>, String> {
    let mut reader = Reader {
        rest: text,
        line: 1,
        token: Token::End,
    };
    reader.modes(timed).map_err(|fault| match fault {
        Fault::Form(reason) => format!("{shown}:{}: {reason}", reader.line),
        Fault::Colors(reason) => reason,
    })
}

/// The modes of a file.
pub fn load(path: &OsStr) -> std::result::Result<Vec<Entry>, String> {
    let shown = path.to_string_lossy();
    let text =
        std::fs::read(path).map_err(|e| format!("fopen {shown}: {}", bu_diag::file_error(&e)))?;
    read(&text, &shown, true)
}

pub fn find(modes: &[Entry], name: &OsStr) -> Option<Settings> {
    let mut modes = modes.iter();
    let found = modes.find(|(other, _)| other == name.as_bytes());
    found.map(|(_, mode)| *mode)
}
