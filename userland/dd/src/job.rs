//! The operands and options, as one job.
use bu_quote::{diagnostic, locale};
use bu_sys::OpenFlags;
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

/// The status flags that some systems lack. dd refuses the words for them there.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub const DIRECT: Option<i32> = Some(OpenFlags::DIRECT as i32);
#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
pub const DIRECT: Option<i32> = None;
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const NOATIME: Option<i32> = Some(OpenFlags::NOATIME as i32);
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
const NOATIME: Option<i32> = None;

/// The words of iflag= or oflag=.
#[derive(Default)]
pub struct Flags {
    /// Flags for open(2) and fcntl(2).
    pub open: i32,
    pub append: bool,
    pub direct: bool,
    pub directory: bool,
    pub sync: bool,
    pub dsync: bool,
    pub nocache: bool,
    pub full: bool,
    /// Whether skip= or seek= counts bytes, and whether count= does.
    pub start_bytes: bool,
    pub count_bytes: bool,
}
impl Flags {
    /// `None` is a word that means nothing on this side.
    fn add(&mut self, word: &str, input: bool) -> Option<()> {
        match word {
            "append" => self.append = true,
            "direct" => {
                self.open |= DIRECT?;
                self.direct = true;
            }
            "directory" => {
                self.open |= OpenFlags::DIRECTORY as i32;
                self.directory = true;
            }
            "dsync" => self.dsync = true,
            "sync" => self.sync = true,
            "noatime" => self.open |= NOATIME?,
            "nocache" => self.nocache = true,
            "noctty" => self.open |= bu_sys::terminal::O_NOCTTY,
            "nofollow" => self.open |= OpenFlags::NOFOLLOW as i32,
            "nonblock" => self.open |= OpenFlags::NONBLOCK as i32,
            "fullblock" if input => self.full = true,
            // The reference takes these three on both sides, and ignores each
            // on the side that it does not count.
            "count_bytes" => self.count_bytes = true,
            "skip_bytes" => self.start_bytes |= input,
            "seek_bytes" => self.start_bytes |= !input,
            _ => return None,
        }
        Some(())
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub enum Status {
    #[default]
    All,
    None,
    NoTransfer,
    Progress,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub struct Amount {
    pub n: u64,
    pub bytes: bool,
}

#[derive(Default)]
pub struct Job {
    pub input: Option<OsString>,
    pub output: Option<OsString>,
    pub ibs: usize,
    pub obs: usize,
    pub bs: Option<usize>,
    pub cbs: usize,
    pub skip: Amount,
    pub seek: Amount,
    pub count: Option<Amount>,
    pub block: bool,
    pub unblock: bool,
    pub ascii: bool,
    pub ebcdic: bool,
    pub ibm: bool,
    pub pad: bool,
    pub swab: bool,
    pub upper: bool,
    pub lower: bool,
    pub notrunc: bool,
    pub fsync: bool,
    pub fdatasync: bool,
    pub excl: bool,
    pub nocreat: bool,
    pub sparse: bool,
    pub noerror: bool,
    pub iflags: Flags,
    pub oflags: Flags,
    pub status: Status,
}

#[derive(Debug, Eq, PartialEq)]
enum BadNumber {
    Invalid,
    TooLarge,
}

/// What the letters after a number multiply it by, and whether they end in the
/// B that makes it a count of bytes.
fn unit(suffix: &str) -> Option<(u128, bool)> {
    let (letters, bytes) = suffix
        .strip_suffix('B')
        .map_or((suffix, false), |letters| (letters, true));
    let small = match letters {
        "" | "c" => Some(1),
        "w" => Some(2),
        "b" => Some(512),
        _ => None,
    };
    if let Some(n) = small {
        return Some((n, bytes));
    }
    let (letter, binary) = match letters.strip_suffix('i') {
        Some(letter) if bytes => (letter, true),
        _ => (letters, !bytes),
    };
    let power = match letter {
        "k" | "K" => 1,
        "M" => 2,
        "G" => 3,
        "T" => 4,
        "P" => 5,
        "E" => 6,
        "Z" => 7,
        "Y" => 8,
        "R" => 9,
        "Q" => 10,
        _ => return None,
    };
    Some((if binary { 1024u128 } else { 1000 }.pow(power), bytes))
}

fn number(text: &str) -> Result<Amount, BadNumber> {
    let text = text.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let text = text.strip_prefix('+').unwrap_or(text);
    let mut total = Amount::default();
    let mut product = 1u128;
    for part in text.split('x') {
        let end = part
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(part.len());
        let (digits, suffix) = part.split_at(end);
        if part.is_empty() || part == "B" {
            return Err(BadNumber::Invalid);
        }
        let (scale, bytes) = unit(suffix).ok_or(BadNumber::Invalid)?;
        // More digits than fit are too large, unless a zero follows.
        let n = if digits.is_empty() {
            1
        } else {
            digits.parse().unwrap_or(u128::MAX)
        };
        product = product.saturating_mul(n).saturating_mul(scale);
        total.bytes |= bytes;
    }
    // Every number becomes a file offset or a length, which are signed.
    total.n = i64::try_from(product).map_err(|_| BadNumber::TooLarge)? as u64;
    if text.split('x').rev().skip(1).any(|part| part == "0") {
        bu_sys::eprintln!(
            "dd: {}",
            bu_quote::marks("warning: ‘0x’ is a zero multiplier; use ‘00x’ if that is intended")
        );
    }
    Ok(total)
}

fn usage(problem: String) -> String {
    format!("{problem}\nTry 'dd --help' for more information.")
}

/// What `--help` and the like ask for, wherever they stand before a `--`.
pub enum Request {
    Help,
    Version,
}
pub fn request(args: &[OsString]) -> Result<Option<Request>, String> {
    for arg in args {
        let bytes = arg.as_bytes();
        if bytes == b"--" {
            break;
        }
        if let Some(long) = bytes.strip_prefix(b"--") {
            let name = long.split(|&b| b == b'=').next().unwrap_or(long);
            let found = [("help", Request::Help), ("version", Request::Version)]
                .into_iter()
                .find(|(option, _)| !name.is_empty() && option.as_bytes().starts_with(name));
            let Some((option, request)) = found else {
                return Err(usage(format!(
                    "unrecognized option '{}'",
                    bu_diag::option_value(arg)
                )));
            };
            if name.len() != long.len() {
                return Err(usage(format!(
                    "option '--{option}' doesn't allow an argument"
                )));
            }
            return Ok(Some(request));
        }
        if let Some(short @ &[_, ..]) = bytes.strip_prefix(b"-") {
            let letter = OsStr::from_bytes(&short[..1]);
            return Err(usage(format!(
                "invalid option -- '{}'",
                bu_diag::option_value(letter)
            )));
        }
    }
    Ok(None)
}

impl Job {
    pub fn parse(args: impl Iterator<Item = OsString>) -> Result<Self, String> {
        let mut j = Self {
            ibs: 512,
            obs: 512,
            ..Self::default()
        };
        let mut options = true;
        for arg in args {
            if options && arg == "--" {
                options = false;
                continue;
            }
            let bad = || usage(format!("unrecognized operand {}", diagnostic(&arg)));
            let mut parts = arg.as_bytes().splitn(2, |&b| b == b'=');
            let key = parts.next().unwrap_or_default();
            let value = OsStr::from_bytes(parts.next().ok_or_else(bad)?);
            // No word or number holds a byte that is not text.
            let text = value.to_str().unwrap_or("\u{fffd}");
            let amount = || {
                number(text).map_err(|e| {
                    let mut problem = format!("invalid number: {}", diagnostic(value));
                    if e == BadNumber::TooLarge {
                        problem.push_str(": Value too large for defined data type");
                    }
                    problem
                })
            };
            let size = || {
                let n = amount()?.n as usize;
                if n == 0 {
                    return Err(format!("invalid number: {}", diagnostic(value)));
                }
                Ok(n)
            };
            let words = |what: &str, add: &mut dyn FnMut(&str) -> Option<()>| {
                for word in value.as_bytes().split(|&b| b == b',') {
                    let known = std::str::from_utf8(word).ok().and_then(&mut *add);
                    if known.is_none() {
                        let word = locale(OsStr::from_bytes(word));
                        return Err(usage(format!("invalid {what}: {word}")));
                    }
                }
                Ok(())
            };
            match key {
                b"if" => j.input = Some(value.into()),
                b"of" => j.output = Some(value.into()),
                b"cbs" => j.cbs = size()?,
                b"bs" => j.bs = Some(size()?),
                b"ibs" => j.ibs = size()?,
                b"obs" => j.obs = size()?,
                b"skip" | b"iseek" => j.skip = amount()?,
                b"seek" | b"oseek" => j.seek = amount()?,
                b"count" => j.count = Some(amount()?),
                b"status" => words("status level", &mut |word| {
                    j.status = match word {
                        "none" => Status::None,
                        "noxfer" => Status::NoTransfer,
                        "progress" => Status::Progress,
                        _ => return None,
                    };
                    Some(())
                })?,
                b"iflag" => words("input flag", &mut |word| j.iflags.add(word, true))?,
                b"oflag" => words("output flag", &mut |word| j.oflags.add(word, false))?,
                b"conv" => words("conversion", &mut |word| j.conversion(word))?,
                _ => return Err(bad()),
            }
        }
        j.check()?;
        Ok(j)
    }

    fn conversion(&mut self, word: &str) -> Option<()> {
        *match word {
            "ascii" => &mut self.ascii,
            "ebcdic" => &mut self.ebcdic,
            "ibm" => &mut self.ibm,
            "block" => &mut self.block,
            "unblock" => &mut self.unblock,
            "lcase" => &mut self.lower,
            "ucase" => &mut self.upper,
            "swab" => &mut self.swab,
            "sync" => &mut self.pad,
            "noerror" => &mut self.noerror,
            "notrunc" => &mut self.notrunc,
            "nocreat" => &mut self.nocreat,
            "excl" => &mut self.excl,
            "sparse" => &mut self.sparse,
            "fsync" => &mut self.fsync,
            "fdatasync" => &mut self.fdatasync,
            _ => return None,
        } = true;
        Some(())
    }

    /// Refuse what cannot go together, and settle what one word implies.
    fn check(&mut self) -> Result<(), String> {
        if [self.ascii, self.ebcdic, self.ibm]
            .into_iter()
            .filter(|&on| on)
            .count()
            > 1
        {
            return Err("cannot combine any two of {ascii,ebcdic,ibm}".into());
        }
        // Text in EBCDIC has records of one length instead of newlines.
        self.block |= self.ebcdic || self.ibm;
        self.unblock |= self.ascii;
        // Without cbs= there are no records, whatever conv= says.
        self.block &= self.cbs != 0;
        self.unblock &= self.cbs != 0;
        let pairs = [
            (self.block && self.unblock, "block and unblock"),
            (self.lower && self.upper, "lcase and ucase"),
            (self.excl && self.nocreat, "excl and nocreat"),
            (
                self.iflags.direct && self.iflags.nocache
                    || self.oflags.direct && self.oflags.nocache,
                "direct and nocache",
            ),
        ];
        if let Some((_, pair)) = pairs.iter().find(|(both, _)| *both) {
            return Err(format!("cannot combine {pair}"));
        }
        if let Some(bs) = self.bs {
            self.ibs = bs;
            self.obs = bs;
        }
        self.skip.bytes |= self.iflags.start_bytes;
        self.seek.bytes |= self.oflags.start_bytes;
        if let Some(count) = &mut self.count {
            count.bytes |= self.iflags.count_bytes;
        }
        Ok(())
    }

    /// How many bytes skip= or seek= passes over. `None` is too many for a file.
    pub fn offset(amount: Amount, block: usize) -> Option<u64> {
        let scale = if amount.bytes { 1 } else { block as u64 };
        amount
            .n
            .checked_mul(scale)
            .filter(|&n| i64::try_from(n).is_ok())
    }

    pub fn input_name(&self) -> String {
        self.input
            .as_deref()
            .map_or_else(|| "'standard input'".to_owned(), diagnostic)
    }
    pub fn output_name(&self) -> String {
        self.output
            .as_deref()
            .map_or_else(|| "'standard output'".to_owned(), diagnostic)
    }
    /// The name at the beginning of a message, where it is quoted only if a
    /// shell would need that.
    pub fn leading_name(file: &Option<OsString>, standard: &str) -> String {
        let name = file.as_deref().unwrap_or(OsStr::new(standard));
        String::from_utf8_lossy(&bu_quote::Style::ShellEscape.quote_bytes(name.as_bytes()))
            .into_owned()
    }

    /// Whether every block goes out as it came in, as a block of its own.
    pub fn plain(&self) -> bool {
        self.bs.is_some()
            && !(self.ascii || self.ebcdic || self.ibm || self.block || self.unblock)
            && !(self.swab || self.lower || self.upper)
    }

    /// The translation of each byte: to ASCII, then of its case, then to EBCDIC.
    /// `None` is a table that changes nothing.
    pub fn table(&self) -> Option<[u8; 256]> {
        use crate::charset::{ASCII, EBCDIC, IBM};
        let mut table = [0; 256];
        for (byte, to) in (0..=u8::MAX).zip(&mut table) {
            let mut b = if self.ascii {
                ASCII[byte as usize]
            } else {
                byte
            };
            if self.lower {
                b.make_ascii_lowercase()
            } else if self.upper {
                b.make_ascii_uppercase()
            }
            *to = if self.ebcdic {
                EBCDIC[b as usize]
            } else if self.ibm {
                IBM[b as usize]
            } else {
                b
            };
        }
        (0..=u8::MAX)
            .zip(table)
            .any(|(from, to)| from != to)
            .then_some(table)
    }
    /// The newline and the space of the text that block and unblock see.
    pub fn text(&self) -> (u8, u8) {
        use crate::charset::{EBCDIC, IBM};
        let table = if self.ebcdic {
            &EBCDIC
        } else if self.ibm {
            &IBM
        } else {
            return (b'\n', b' ');
        };
        (table[b'\n' as usize], table[b' ' as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        let n = |text| number(text).map(|a| (a.n, a.bytes));
        for (text, value, bytes) in [
            ("7", 7, false),
            (" +7", 7, false),
            ("2c", 2, false),
            ("2w", 4, false),
            ("2b", 1024, false),
            ("k", 1024, false),
            ("1kB", 1000, true),
            ("1KiB", 1024, true),
            ("1bB", 512, true),
            ("2Bx3", 6, true),
            ("20Ex00", 0, false),
            ("9223372036854775807", i64::MAX as u64, false),
        ] {
            assert_eq!(n(text), Ok((value, bytes)), "{text}");
        }
        for text in [
            "", "1x", "x1", "-1", "1ki", "1m", "B", "1BB", "1Bc", "1KBB", "5 ", "1.5",
        ] {
            assert_eq!(n(text), Err(BadNumber::Invalid), "{text}");
        }
        for text in ["9223372036854775808", "8E", "1Q", "1Kx1Ex1K"] {
            assert_eq!(n(text), Err(BadNumber::TooLarge), "{text}");
        }
    }
}
