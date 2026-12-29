//! Sets of system calls, of descriptors, and of signals, as -e gives them.
use crate::options::{about, refuse, Refusal};
use crate::signatures;
use bu_calls::{CALLS, OLD_CALLS};
use bu_regex::{Options, Regex};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

const WORDS: usize = 8;

/// Numbers of system calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Known {
    bits: [u64; WORDS],
    /// Whether the numbers that no table has belong to it.
    others: bool,
}

impl Known {
    const ALL: Self = Self { bits: [u64::MAX; WORDS], others: true };
    const NONE: Self = Self { bits: [0; WORDS], others: false };

    /// The place of a number. ARM's own six calls, which begin at 0xf0001, get places that no other call has.
    fn place(number: u32) -> usize {
        match number {
            0xf0001..=0xf0006 => 500 + (number & 15) as usize,
            _ => number as usize,
        }
    }
    fn has(&self, number: u32) -> bool {
        let place = Self::place(number);
        self.bits.get(place / 64).map_or(self.others, |word| word >> (place % 64) & 1 != 0)
    }
    fn add(&mut self, number: u32) {
        let place = Self::place(number);
        if let Some(word) = self.bits.get_mut(place / 64) {
            *word |= 1 << (place % 64);
        }
    }
    fn without(self) -> Self {
        Self { bits: self.bits.map(|word| !word), others: !self.others }
    }
}

/// A set of system calls: those of programs of this processor's own kind, and those of 32-bit programs, whose numbers
/// are others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calls {
    native: Known,
    old: Known,
}

impl Calls {
    pub const ALL: Self = Self { native: Known::ALL, old: Known::ALL };
    pub const NONE: Self = Self { native: Known::NONE, old: Known::NONE };

    pub fn has(&self, is_native: bool, number: u32) -> bool {
        if is_native { self.native.has(number) } else { self.old.has(number) }
    }
    /// The numbers of this processor's own calls, from the first that is in the set to the last before one that is not,
    /// again and again.
    pub fn ranges(&self) -> Vec<(u32, u32)> {
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        for number in (0..64 * WORDS as u32).filter(|&number| self.native.has(number)) {
            match ranges.last_mut() {
                Some(last) if last.1 + 1 == number => last.1 = number,
                _ => ranges.push((number, number)),
            }
        }
        if self.native.others {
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
        Ok(if negated { Self { native: set.native.without(), old: set.old.without() } } else { set })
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
        let (name, only) = match value.iter().rposition(|&byte| byte == b'@').filter(|&at| at > 0) {
            Some(at) => (&value[..at], Some(&value[at + 1..])),
            None => (value, None),
        };
        let (native, old) = match only {
            None => (true, true),
            Some(b"64") => (true, false),
            Some(b"32") => (false, true),
            Some(b"x32") if cfg!(target_arch = "x86_64") => {
                return refuse(about("the calls of x32 programs cannot be chosen: '", value, "'"));
            }
            Some(kind) => {
                let mut message = about("incorrect personality designator '", kind, "' in qualification '");
                message.push(about("", value, "'"));
                return refuse(message);
            }
        };
        let mut is_any = false;
        let mut add = |name: &str| {
            if let Some(number) = bu_calls::number(name).filter(|_| native) {
                self.native.add(number);
                is_any = true;
            }
            if let Some(number) = bu_calls::old_number(name).filter(|_| old) {
                self.old.add(number);
                is_any = true;
            }
        };
        let names = || CALLS.iter().map(|call| call.0).chain(OLD_CALLS.iter().map(|call| call.0));
        if let Some(pattern) = name.strip_prefix(b"/") {
            let regex = Regex::new_bytes(pattern, Options { sed: true, ..Options::default() }).or_else(|error| {
                refuse(about("regcomp: ", pattern, &format!(": {}", error.regcomp(pattern))))
            })?;
            names().filter(|name| regex.is_match_bytes(name.as_bytes()).unwrap_or(false)).for_each(&mut add);
            return Ok(is_any);
        }
        let Ok(name) = std::str::from_utf8(name) else {
            return Ok(false);
        };
        if let Some(class) = signatures::class(name) {
            names().filter(|name| signatures::classes(name) & class != 0).for_each(&mut add);
            return Ok(true);
        }
        if name.starts_with(|first: char| first.is_ascii_digit()) {
            let Ok(number) = name.parse() else {
                return Ok(false);
            };
            if native && crate::names::name(number).is_some() {
                self.native.add(number);
                is_any = true;
            }
            if old && bu_calls::old_name(number).is_some() {
                self.old.add(number);
                is_any = true;
            }
            return Ok(is_any);
        }
        add(name);
        Ok(is_any)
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
        set.has(true, bu_calls::number(name).unwrap())
    }

    #[test]
    fn sets_of_calls() {
        let set = calls("openat,?nosuch,/^epoll_,%creds");
        assert!(has(&set, "openat") && has(&set, "epoll_ctl") && has(&set, "getuid") && !has(&set, "read"));
        let others = calls("!openat");
        assert!(!has(&others, "openat") && has(&others, "read") && others.has(true, 9999));
        assert_eq!(calls("none").ranges(), []);
        assert_eq!(calls("all").ranges(), [(0, u32::MAX)]);
        for bad in ["", ",", "nosuch", "read,nosuch", "9999", "/(", "%nosuch"] {
            assert!(Calls::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn calls_of_32_bit_programs() {
        let old = |set: &Calls, name: &str| set.has(false, bu_calls::old_number(name).unwrap());
        let set = calls("read@32");
        assert!(old(&set, "read") && !old(&set, "write") && !has(&set, "read"));
        let set = calls("read@64");
        assert!(has(&set, "read") && !old(&set, "read"));
        // The numbers of a name differ, and none stands for the call of the other kind.
        let set = calls("read,write");
        assert!(has(&set, "read") && old(&set, "read") && old(&set, "write") && !old(&set, "open"));
        assert_ne!(bu_calls::number("read"), bu_calls::old_number("read"));
        let set = calls("!read@32");
        assert!(!old(&set, "read") && old(&set, "write") && has(&set, "read") && set.has(false, 9999));
        let set = calls("%file@32,/^get.*uid32$");
        assert!(["open", "stat64", "openat", "geteuid32"].iter().all(|name| old(&set, name)) && !old(&set, "close"));
        assert_eq!(set.ranges(), []);
        assert!(calls("%creds").has(false, bu_calls::old_number("setuid32").unwrap()));
        for bad in ["nosuch@32", "stat64@64", "9999@32", "read@16"] {
            assert!(Calls::parse(bad.as_bytes()).is_err(), "{bad}");
        }
    }

    #[test]
    fn sets_of_numbers() {
        let set = Numbers::signals(b"!io,SIGHUP,9").ok().unwrap();
        assert!(!set.has(1) && !set.has(9) && !signal(b"IO").is_none_or(|io| set.has(io)) && set.has(2));
        assert!(Numbers::descriptors(b"1,x").is_err());
        assert_eq!(signal(b"SIGRT_2"), Some(34));
    }
}
