//! Options as openssl(1ssl) has them: one or two hyphens, a word, and its value in the next
//! argument or behind an equals sign.
use super::{fault, Fault, Result};
use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

/// What follows an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Flag,
    /// Anything, and the word for it in the help.
    Any(&'static str),
    Number,
    /// One that is more than zero.
    Count,
    /// PEM, DER, or one of the others by their first letters.
    Form,
    /// The title of a group in the help, and no option.
    Title,
    /// One of the original that is not built.
    Missing,
}
pub use Kind::{Any, Count, Flag, Form, Missing, Number, Title};
/// The name, what follows it, and a line of help.
pub type Row = (&'static str, Kind, &'static str);

/// The formats of files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pem,
    Der,
    /// PKCS #12.
    Package,
    /// One that a command can name and nothing here reads or writes.
    Other,
}
fn format(word: &str) -> Option<Format> {
    Some(match &word.to_ascii_lowercase()[..] {
        "pem" | "p" => Format::Pem,
        "der" | "d" => Format::Der,
        "p12" | "pkcs12" | "1" => Format::Package,
        "b64" | "http" | "smime" | "engine" | "msblob" | "pvk" | "text" | "txt" | "t" | "e"
        | "h" | "s" | "nss" | "n" | "b" => Format::Other,
        _ => return None,
    })
}

/// What chooses other sources of cryptography or of random numbers, which there is no way to do
/// here.
pub const SOURCES: &[Row] = &[
    ("engine", Missing, ""),
    ("provider", Missing, ""),
    ("provider-path", Missing, ""),
    ("provparam", Missing, ""),
    ("propquery", Missing, ""),
    ("rand", Missing, ""),
    ("writerand", Missing, ""),
];

/// What a command calls an option that is not in its table.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Rest {
    None,
    Cipher,
    Digest,
    /// Each digest counts for what is behind it: it goes among the options, under a star.
    Digests,
}

pub struct Args {
    pub name: &'static str,
    tables: Vec<&'static [Row]>,
    pub given: Vec<(&'static str, OsString)>,
    /// The names of ciphers or digests that stand as options of their own.
    pub others: Vec<String>,
    pub rest: Vec<OsString>,
}
pub enum Asked {
    Help,
    Run(Args),
}

fn number(text: &str) -> Option<i64> {
    let (minus, own) = match text.strip_prefix('-') {
        Some(own) => (true, own),
        None => (false, text),
    };
    if own.starts_with(['-', '+']) {
        return None;
    }
    let value = match own.strip_prefix("0x").or_else(|| own.strip_prefix("0X")) {
        Some(own) => i64::from_str_radix(own, 16),
        None if own.len() > 1 && own.starts_with('0') => i64::from_str_radix(own, 8),
        None => own.parse(),
    };
    value.ok().map(|own| if minus { -own } else { own })
}

impl Args {
    /// Read the arguments behind the name of a command. `most` is how many can stand after the
    /// options.
    pub fn read(
        name: &'static str,
        tables: &[&'static [Row]],
        other: Rest,
        most: usize,
        args: &[OsString],
    ) -> Result<Asked> {
        let mut own = Self {
            name,
            tables: tables.to_vec(),
            given: Vec::new(),
            others: Vec::new(),
            rest: Vec::new(),
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let raw = arg.as_bytes();
            if raw == b"--" {
                break;
            }
            if raw == b"-" && other == Rest::Cipher {
                // A hyphen alone is no file here. It names no cipher either, and counts for nothing.
                continue;
            }
            if raw == b"-" || !raw.starts_with(b"-") {
                own.rest.push(arg.clone());
                break;
            }
            let word = &raw[1..];
            let word = word.strip_prefix(b"-").unwrap_or(word);
            let equals = word.iter().position(|b| *b == b'=');
            let (word, value) = match equals {
                Some(at) => (&word[..at], Some(OsStr::from_bytes(&word[at + 1..]))),
                None => (word, None),
            };
            let word = String::from_utf8_lossy(word);
            if word == "help" {
                return Ok(Asked::Help);
            }
            let mut rows = own.tables.iter().flat_map(|own| own.iter());
            let row = rows.find(|own| own.0 == word && own.1 != Title);
            let Some(&(option, kind, _)) = row else {
                let what = match other {
                    Rest::Cipher if super::ciphers::is(&word) => {
                        own.others.push(word.into());
                        continue;
                    }
                    Rest::Digest if super::digests::is(&word) => {
                        own.others.push(word.into());
                        continue;
                    }
                    Rest::Digests if super::digests::is(&word) => {
                        own.given.push(("*", word.as_ref().into()));
                        continue;
                    }
                    Rest::Cipher => format!("option or cipher: {word}"),
                    Rest::Digest | Rest::Digests => format!("option or message digest: {word}"),
                    Rest::None => format!("option: -{word}"),
                };
                return Err(own.wrong(&format!("Unknown {what}")));
            };
            if kind == Missing {
                return Err(fault(format!("{name}: The option -{option} is not built")));
            }
            if kind == Flag {
                if value.is_some() {
                    return Err(own.wrong(&format!("Option -{option} does not take a value")));
                }
                own.given.push((option, OsString::new()));
                continue;
            }
            let value = value.or_else(|| args.next().map(OsString::as_os_str));
            let Some(value) = value.filter(|own| !own.is_empty() || matches!(kind, Any(_))) else {
                return Err(own.wrong(&format!("Option -{option} needs a value")));
            };
            own.check(option, kind, &value.to_string_lossy())?;
            own.given.push((option, value.to_owned()));
        }
        own.rest.extend(args.cloned());
        if let [first, second, ..] = &own.others[..] {
            let what = if other == Rest::Digest {
                "digest"
            } else {
                "cipher"
            };
            return Err(own.wrong(&format!(
                "Multiple {what} or unknown options: -{first} and -{second}"
            )));
        }
        if own.rest.len() > most {
            let extra = own.rest[0].to_string_lossy();
            return Err(own.wrong(&format!("Extra option: \"{extra}\"")));
        }
        Ok(Asked::Run(own))
    }
    fn check(&self, option: &str, kind: Kind, value: &str) -> Result<()> {
        let bad = |text: &str| Err(self.wrong(text));
        match kind {
            Number | Count => match number(value) {
                None => bad(&format!("Can't parse \"{value}\" as a number")),
                Some(..1) if kind == Count => bad(&format!(
                    "Non-positive number \"{value}\" for option -{option}"
                )),
                Some(_) => Ok(()),
            },
            Form if format(value).is_none() => {
                let name = self.name;
                let own = format!("Bad format \"{value}\"\n{name}: Invalid format");
                bad(&format!("{own} \"{value}\" for option -{option}"))
            }
            _ => Ok(()),
        }
    }
    /// Take what a file of settings says about options. What is given already counts more.
    pub fn settle(&mut self, find: impl Fn(&str) -> Option<String>) -> Result<()> {
        let mut all = Vec::new();
        for (option, kind, _) in self.tables.iter().flat_map(|own| own.iter()) {
            let value = find(option).filter(|own| !own.is_empty());
            let Some(value) = value.filter(|_| *kind != Title) else {
                continue;
            };
            match (kind, number(&value)) {
                (Flag, None | Some(0)) | (Missing, Some(0)) => continue,
                (Flag, Some(_)) => {}
                (Missing, _) => {
                    let name = self.name;
                    return Err(fault(format!("{name}: The option -{option} is not built")));
                }
                _ => self.check(option, *kind, &value)?,
            }
            all.push((*option, value.into()));
        }
        self.given.splice(0..0, all);
        Ok(())
    }
    /// What went wrong with the options.
    pub fn wrong(&self, text: &str) -> Fault {
        let name = self.name;
        fault(format!("{name}: {text}\n{name}: Use -help for summary."))
    }
    /// The same where there is no more to say.
    pub fn usage(&self) -> Fault {
        fault(format!("{}: Use -help for summary.", self.name))
    }
    fn known(&self, option: &str) -> bool {
        let mut rows = self.tables.iter().flat_map(|own| own.iter());
        rows.any(|own| own.0 == option)
    }
    pub fn value(&self, option: &str) -> Option<&OsStr> {
        debug_assert!(self.known(option), "{option}");
        let mut own = self.given.iter().rev();
        own.find(|own| own.0 == option).map(|own| &own.1[..])
    }
    pub fn has(&self, option: &str) -> bool {
        self.value(option).is_some()
    }
    /// The last one of options that exclude each other.
    pub fn last(&self, options: &[&str]) -> Option<&'static str> {
        debug_assert!(options.iter().all(|own| self.known(own)));
        let mut own = self.given.iter().rev().map(|own| own.0);
        own.find(|own| options.contains(own))
    }
    pub fn text(&self, option: &str) -> Option<Cow<'_, str>> {
        self.value(option).map(OsStr::to_string_lossy)
    }
    pub fn number(&self, option: &str) -> Option<i64> {
        number(&self.text(option)?)
    }
    /// The format that an option names, which is PEM without it.
    pub fn form(&self, option: &str) -> Format {
        self.told_form(option).unwrap_or(Format::Pem)
    }
    pub fn told_form(&self, option: &str) -> Option<Format> {
        format(&self.text(option)?)
    }
    /// The values of an option that can stand there more than once.
    pub fn all(&self, option: &str) -> Vec<Cow<'_, str>> {
        debug_assert!(self.known(option), "{option}");
        let own = self.given.iter().filter(|own| own.0 == option);
        own.map(|own| own.1.to_string_lossy()).collect()
    }
}

/// The help of a command: how to call it, what it does, and its options.
pub fn help(usage: &str, about: &str, tables: &[&[Row]]) -> String {
    let mut out = format!("Usage: openssl {usage}\n{about}\n");
    let title = |own: &&[Row]| own.first().is_some_and(|row| row.1 == Title);
    if !tables.iter().any(title) {
        out += "\nOptions:\n";
    }
    for (name, kind, text) in tables.iter().flat_map(|own| own.iter()) {
        let value = match kind {
            Title => {
                out += &format!("\n{text}:\n");
                continue;
            }
            Missing => continue,
            Flag => "",
            Any(word) => word,
            Number | Count => "NUMBER",
            Form => "FORMAT",
        };
        let own = format!("-{name} {value}");
        out += &format!("  {own:<27} {text}\n");
    }
    out + "  -help                       show this summary\n"
}

#[test]
fn numbers_have_a_base() {
    for (text, value) in [
        ("30", Some(30)),
        ("-3", Some(-3)),
        ("0x1F", Some(31)),
        ("010", Some(8)),
        ("0", Some(0)),
        ("--3", None),
        ("+3", None),
        ("3k", None),
        ("", None),
        ("99999999999999999999", None),
    ] {
        assert_eq!(number(text), value, "{text}");
    }
}
