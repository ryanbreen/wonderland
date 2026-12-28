//! Sets of system calls, of descriptors, and of signals, as -e gives them.
use crate::options::{about, refuse, Refusal};
use crate::signatures;
use bu_calls::CALLS;
use bu_regex::{Options, Regex};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

const WORDS: usize = 8;

/// A set of system calls, by number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calls {
    known: [u64; WORDS],
    /// Whether the numbers that no table has belong to it.
    others: bool,
}

impl Calls {
    pub const ALL: Self = Self { known: [u64::MAX; WORDS], others: true };
    pub const NONE: Self = Self { known: [0; WORDS], others: false };

    pub fn has(&self, number: u32) -> bool {
        match self.known.get(number as usize / 64) {
            Some(word) => word >> (number % 64) & 1 != 0,
            None => self.others,
        }
    }
    fn add(&mut self, number: u32) {
        if let Some(word) = self.known.get_mut(number as usize / 64) {
            *word |= 1 << (number % 64);
        }
    }
    pub fn with(mut self, more: &Self) -> Self {
        for (word, more) in self.known.iter_mut().zip(more.known) {
            *word |= more;
        }
        self.others |= more.others;
        self
    }
    fn without(self) -> Self {
        Self { known: self.known.map(|word| !word), others: !self.others }
    }
    /// The numbers from the first that is in the set to the last before one that is not, again and again.
    pub fn ranges(&self) -> Vec<(u32, u32)> {
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for number in (0..64 * WORDS as u32).filter(|&number| self.has(number)) {
            match ranges.last_mut() {
                Some(last) if last.1 + 1 == number => last.1 = number,
                _ => ranges.push((number, number)),
            }
        }
        if self.others {
            match ranges.last_mut() {
                Some(last) if last.1 + 1 == 64 * WORDS as u32 => last.1 = u32::MAX,
                _ => ranges.push((64 * WORDS as u32, u32::MAX)),
            }
        }
        ranges
    }

    /// `[!]value[,value]...`, where a value is a name, a number, a class, or `/` and a regular expression.
    pub fn parse(text: &[u8]) -> Result<Self, Refusal> {
        let (negated, list) = match text.strip_prefix(b"!") {
            Some(list) => (true, list),
            None => (false, text),
        };
        let set = match list {
            b"all" => Self::ALL,
            b"none" => Self::NONE,
            _ => Self::listed(text, list)?,
        };
        Ok(if negated { set.without() } else { set })
    }

    fn listed(text: &[u8], list: &[u8]) -> Result<Self, Refusal> {
        let mut set = Self::NONE;
        let mut is_empty = true;
        for value in list.split(|&byte| byte == b',').filter(|value| !value.is_empty()) {
            is_empty = false;
            let (is_optional, name) = match value.strip_prefix(b"?") {
                Some(name) => (true, name),
                None => (false, value),
            };
            if value == b"all" {
                set = Self::ALL;
            } else if !set.include(name)? && !is_optional {
                return refuse(about("invalid system call '", value, "'"));
            }
        }
        if is_empty {
            return refuse(about("invalid system call '", text, "'"));
        }
        Ok(set)
    }

    /// Add what one value names. False if there is nothing of that name.
    fn include(&mut self, value: &[u8]) -> Result<bool, Refusal> {
        let (name, is_native) = [(&b"@64"[..], true), (b"@32", false), (b"@x32", false)]
            .iter()
            .find_map(|&(suffix, is_native)| Some((value.strip_suffix(suffix)?, is_native)))
            .unwrap_or((value, true));
        if !is_native {
            // Programs of another kind are shown as numbers, so there is nothing to choose.
            return Ok(true);
        }
        if let Some(pattern) = name.strip_prefix(b"/") {
            let regex = Regex::new_bytes(pattern, Options { sed: true, ..Options::default() }).or_else(|error| {
                refuse(about("regcomp: ", pattern, &format!(": {}", error.regcomp(pattern))))
            })?;
            for call in CALLS {
                if let Some(number) = bu_calls::number(call.0) {
                    if regex.is_match_bytes(call.0.as_bytes()).unwrap_or(false) {
                        self.add(number);
                    }
                }
            }
            return Ok(true);
        }
        let Ok(name) = std::str::from_utf8(name) else {
            return Ok(false);
        };
        if let Some(class) = signatures::class(name) {
            for signature in signatures::TABLE.iter().filter(|signature| signature.class & class != 0) {
                if let Some(number) = bu_calls::number(signature.name) {
                    self.add(number);
                }
            }
            return Ok(true);
        }
        if name.starts_with(|first: char| first.is_ascii_digit()) {
            let number = name.parse().ok().filter(|number| crate::names::name(*number).is_some());
            return Ok(number.map(|number| self.add(number)).is_some());
        }
        Ok(bu_calls::number(name).map(|number| self.add(number)).is_some())
    }
}

/// A set of small numbers: descriptors, or signals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Numbers {
    listed: Vec<u32>,
    /// All but those that are listed.
    negated: bool,
}

impl Numbers {
    pub const ALL: Self = Self { listed: Vec::new(), negated: true };
    pub const NONE: Self = Self { listed: Vec::new(), negated: false };

    pub fn has(&self, number: u32) -> bool {
        self.listed.contains(&number) != self.negated
    }
    pub fn is_empty(&self) -> bool {
        !self.negated && self.listed.is_empty()
    }

    fn parse(text: &[u8], what: &str, number: impl Fn(&[u8]) -> Option<u32>) -> Result<Self, Refusal> {
        let (negated, list) = match text.strip_prefix(b"!") {
            Some(list) => (true, list),
            None => (false, text),
        };
        let mut set = match list {
            b"all" => Self::ALL,
            b"none" => Self::NONE,
            _ => {
                let mut listed = Vec::new();
                for word in list.split(|&byte| byte == b',') {
                    match number(word) {
                        Some(number) => listed.push(number),
                        None => return refuse(about(&format!("invalid {what} '"), word, "'")),
                    }
                }
                Self { listed, negated: false }
            }
        };
        set.negated ^= negated;
        Ok(set)
    }
    pub fn descriptors(text: &[u8]) -> Result<Self, Refusal> {
        Self::parse(text, "descriptor", decimal)
    }
    pub fn signals(text: &[u8]) -> Result<Self, Refusal> {
        Self::parse(text, "signal", |word| decimal(word).or_else(|| signal(word)))
    }
}

pub fn decimal(word: &[u8]) -> Option<u32> {
    let word = std::str::from_utf8(word).ok()?;
    word.bytes().all(|byte| byte.is_ascii_digit()).then(|| word.parse().ok().filter(|&n| n <= i32::MAX as u32))?
}

/// The number of a signal by its name, with or without SIG.
pub fn signal(word: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(word).ok()?.to_ascii_uppercase();
    let name = text.strip_prefix("SIG").unwrap_or(&text);
    if let Some(number) = name.strip_prefix("RT_").and_then(|number| number.parse::<u32>().ok()) {
        return (1..=32).contains(&number).then_some(32 + number);
    }
    if name == "RTMIN" {
        return Some(32);
    }
    bu_privilege::signal_number(OsStr::from_bytes(word)).map(|number| number as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calls(text: &str) -> Calls {
        Calls::parse(text.as_bytes()).unwrap_or_else(|refusal| panic!("{:?}", refusal.message))
    }
    fn has(set: &Calls, name: &str) -> bool {
        set.has(bu_calls::number(name).unwrap())
    }

    #[test]
    fn sets_of_calls() {
        let set = calls("openat,?nosuch,/^epoll_,%creds");
        assert!(has(&set, "openat") && has(&set, "epoll_ctl") && has(&set, "getuid") && !has(&set, "read"));
        let others = calls("!openat");
        assert!(!has(&others, "openat") && has(&others, "read") && others.has(9999));
        assert_eq!(calls("none").ranges(), []);
        assert_eq!(calls("all").ranges(), [(0, u32::MAX)]);
        for bad in ["", ",", "nosuch", "read,nosuch", "9999", "/(", "%nosuch"] {
            assert!(Calls::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn sets_of_numbers() {
        let set = Numbers::signals(b"!io,SIGHUP,9").ok().unwrap();
        assert!(!set.has(1) && !set.has(9) && !set.has(29) && set.has(2));
        assert!(Numbers::descriptors(b"1,x").is_err());
        assert_eq!(signal(b"SIGRT_2"), Some(34));
    }
}
