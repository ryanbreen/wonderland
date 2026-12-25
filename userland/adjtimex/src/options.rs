//! The options, which take one dash or two before a long name, as getopt_long_only(3)
//! reads them.
use bu_sys::klog::Timex;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

#[derive(Clone, Copy, PartialEq)]
enum Takes {
    Nothing,
    Value,
    /// A value in the same word only.
    Maybe,
}
use Takes::{Maybe, Nothing, Value};

/// A long name, its letter or another number, and what it takes.
type Known = (&'static str, u8, Takes);

/// In the order of a message about an abbreviation.
const OPTIONS: [Known; 24] = [
    ("adjust", b'a', Maybe),
    ("force-adjust", 0, Nothing),
    ("compare", b'c', Maybe),
    ("log", b'l', Maybe),
    ("esterror", b'e', Value),
    ("frequency", b'f', Value),
    ("host", b'h', Value),
    ("help", 1, Nothing),
    ("interval", b'i', Value),
    ("maxerror", b'm', Value),
    ("offset", b'o', Value),
    ("print", b'p', Nothing),
    ("review", b'r', Maybe),
    ("singleshot", b's', Value),
    ("status", b'S', Value),
    ("reset", b'R', Nothing),
    ("timeconstant", b'T', Value),
    ("tick", b't', Value),
    ("utc", b'u', Nothing),
    ("directisa", b'd', Nothing),
    ("nointerrupt", b'n', Nothing),
    ("version", b'v', Nothing),
    ("verbose", b'V', Nothing),
    ("watch", b'w', Nothing),
];

pub const LOG: &str = "/var/log/clocks.log";

#[derive(Debug, PartialEq)]
pub struct Options {
    /// What to set, with its modes.
    pub timex: Timex,
    pub print: bool,
    pub reset: bool,
    pub compare: bool,
    pub adjust: bool,
    pub force: bool,
    pub count: i64,
    pub interval: i64,
    pub review: bool,
    pub log: bool,
    pub file: OsString,
    pub host: Option<OsString>,
    pub watch: bool,
    pub utc: bool,
    pub direct: bool,
    pub no_interrupt: bool,
    pub verbose: bool,
}

pub enum Asked {
    Work(Options),
    Help,
    Version,
}

/// The digits that a word starts with, after blanks and a sign, or 0 (strtol(3)).
pub fn integer(word: &OsStr) -> i64 {
    let mut bytes = word.as_bytes().trim_ascii_start();
    let negative = bytes.starts_with(b"-");
    if negative || bytes.starts_with(b"+") {
        bytes = &bytes[1..];
    }
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit());
    digits.fold(0i64, |n, b| {
        let digit = i64::from(b - b'0');
        let n = n.saturating_mul(10);
        if negative {
            n.saturating_sub(digit)
        } else {
            n.saturating_add(digit)
        }
    })
}

fn text(pieces: &[&[u8]]) -> OsString {
    OsString::from_vec(pieces.concat())
}

/// An option and its value, if it has one in its word.
type Found<'a> = (&'static Known, Option<&'a [u8]>);

/// The option that a name after `dashes` stands for. Nothing is a name that is none.
fn long<'a>(dashes: &str, body: &'a [u8]) -> Result<Option<Found<'a>>, OsString> {
    let end = body.iter().position(|&b| b == b'=').unwrap_or(body.len());
    let name = &body[..end];
    let value = (end < body.len()).then(|| &body[end + 1..]);
    let start = |o: &&Known| o.0.as_bytes().starts_with(name);
    let mut found: Vec<_> = OPTIONS.iter().filter(start).collect();
    if let Some(exact) = found.iter().find(|o| o.0.as_bytes() == name) {
        found = vec![*exact];
    }
    let quoted = |name: &[u8]| text(&[b"option '", dashes.as_bytes(), name, b"' "]);
    match found[..] {
        [] => Ok(None),
        [one] if one.2 == Nothing && value.is_some() => {
            let mut error = quoted(one.0.as_bytes());
            error.push("doesn't allow an argument");
            Err(error)
        }
        [one] => Ok(Some((one, value))),
        _ => {
            let mut error = quoted(body);
            error.push("is ambiguous; possibilities:");
            for one in found {
                error.push(format!(" '{dashes}{}'", one.0));
            }
            Err(error)
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            timex: Timex::default(),
            print: false,
            reset: false,
            compare: false,
            adjust: false,
            force: false,
            count: 8,
            interval: 10,
            review: false,
            log: false,
            file: LOG.into(),
            host: None,
            watch: false,
            utc: false,
            direct: false,
            no_interrupt: false,
            verbose: false,
        }
    }
}

impl Options {
    fn set(&mut self, letter: u8, value: Option<&OsStr>) {
        let number = || integer(value.unwrap_or_default());
        let t = &mut self.timex;
        let (mode, field) = match letter {
            0 => return self.force = true,
            b'a' | b'c' => {
                if letter == b'a' {
                    self.adjust = true;
                } else {
                    self.compare = true;
                }
                return self.count = value.map_or(self.count, integer);
            }
            b'd' => return self.direct = true,
            b'h' => return self.host = value.map(Into::into),
            b'i' => return self.interval = number(),
            b'l' | b'r' => {
                if letter == b'l' {
                    self.log = true;
                } else {
                    self.review = true;
                }
                if let Some(value) = value {
                    self.file = value.into();
                }
                return;
            }
            b'n' => return self.no_interrupt = true,
            b'p' => return self.print = true,
            b'R' => return self.reset = true,
            b'u' => return self.utc = true,
            b'V' => return self.verbose = true,
            b'w' => return self.watch = true,
            b'S' => {
                t.modes |= Timex::STATUS;
                // An int, as in the record.
                return t.status = number() as i32;
            }
            b'e' => (Timex::ESTIMATED_ERROR, &mut t.estimated_error),
            b'f' => (Timex::FREQUENCY, &mut t.frequency),
            b'm' => (Timex::MAX_ERROR, &mut t.max_error),
            b'o' => (Timex::OFFSET, &mut t.offset),
            b's' => (Timex::SINGLESHOT, &mut t.offset),
            b'T' => (Timex::CONSTANT, &mut t.constant),
            _ => (Timex::TICK, &mut t.tick),
        };
        t.modes |= mode;
        *field = number();
    }

    fn check(mut self) -> Result<Asked, OsString> {
        let sets = self.timex.modes;
        let what = if self.review {
            return Ok(Asked::Work(self));
        } else if sets & Timex::SINGLESHOT == Timex::SINGLESHOT && sets != Timex::SINGLESHOT {
            // -o and -s share the value and a bit, so both together are -s.
            "-singleshot cannot be used with any other option except -print"
        } else if (self.compare || self.adjust) && (sets != 0 || self.print) {
            "-adjust or -compare cannot be used with any other options that set values"
        } else if !(1..=i64::from(i32::MAX)).contains(&self.count) {
            "loop count out of range"
        } else if !(2..=3599).contains(&self.interval) {
            "repeat interval out of range"
        } else {
            self.compare |= self.adjust;
            return Ok(Asked::Work(self));
        };
        Err(what.into())
    }

    /// Whether to write to the log.
    pub fn logging(&self) -> bool {
        self.log || self.watch || self.host.is_some()
    }
}

fn unknown(why: OsString, word: &OsStr) -> OsString {
    let mut error = OsString::from("adjtimex: ");
    error.push(why);
    error.push("\nUnrecognized option ");
    error.push(word);
    error.push("\nFor valid options, try 'adjtimex --help'");
    error
}

fn short(letter: u8) -> Option<&'static Known> {
    let known = |o: &&Known| letter.is_ascii_alphabetic() && o.1 == letter;
    OPTIONS.iter().find(known)
}

/// Read the words. Operands do nothing, as with the original.
pub fn parse(args: &[OsString]) -> Result<Asked, OsString> {
    let mut options = Options::default();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let bytes = word.as_bytes();
        let (dashes, name) = match bytes {
            b"--" => break,
            [b'-', b'-', name @ ..] => ("--", name),
            [b'-', name @ ..] if !name.is_empty() => ("-", name),
            _ => continue,
        };
        // One letter is a short option, and so are the letters of a word that is no name.
        let one = dashes == "-" && name.len() == 1 && short(name[0]).is_some();
        let found = if one { Ok(None) } else { long(dashes, name) };
        let found = found.map_err(|e| unknown(e, word))?;
        let mut letters: &[u8] = &[];
        let (mut option, mut value) = match found {
            Some(found) => found,
            None if dashes == "-" && short(name[0]).is_some() => {
                letters = name;
                (&OPTIONS[0], None)
            }
            None => {
                let e = text(&[b"unrecognized option '", bytes, b"'"]);
                return Err(unknown(e, word));
            }
        };
        let cluster = !letters.is_empty();
        loop {
            if let Some((&letter, rest)) = letters.split_first() {
                option = short(letter).ok_or_else(|| {
                    unknown(text(&[b"invalid option -- '", &[letter], b"'"]), word)
                })?;
                letters = if option.2 == Nothing { rest } else { &[] };
                value = Some(rest).filter(|rest| option.2 != Nothing && !rest.is_empty());
            }
            let value = match value.map(OsStr::from_bytes) {
                None if option.2 == Value => {
                    let next = words.next().ok_or_else(|| {
                        let e = if cluster {
                            format!("option requires an argument -- '{}'", option.1 as char)
                        } else {
                            format!("option '{dashes}{}' requires an argument", option.0)
                        };
                        unknown(e.into(), word)
                    })?;
                    Some(next.as_os_str())
                }
                value => value,
            };
            match option.1 {
                1 => return Ok(Asked::Help),
                b'v' => return Ok(Asked::Version),
                letter => options.set(letter, value),
            }
            if letters.is_empty() {
                break;
            }
        }
    }
    options.check()
}
