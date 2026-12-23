//! A log directory's config file, and the pattern language in it.
use std::net::{Ipv4Addr, SocketAddrV4};

/// The port for syslog.
const SYSLOG: u16 = 514;

#[derive(Debug, PartialEq, Eq)]
pub struct Rule {
    /// `-`, `+`, `e`, or `E`.
    action: u8,
    pattern: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Config {
    /// Rotate at this many bytes, or never at 0.
    pub size: u64,
    /// Keep this many old files, or all at 0.
    pub keep: usize,
    /// On a full disk, delete old files down to this many.
    pub least: Option<usize>,
    /// Rotate after this many seconds, or never at 0.
    pub age: u64,
    pub processor: Option<Vec<u8>>,
    pub udp: Option<SocketAddrV4>,
    /// Write the log file too, not only the datagrams.
    pub file: bool,
    pub prefix: Vec<u8>,
    rules: Vec<Rule>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            size: 1_000_000,
            keep: 10,
            least: None,
            age: 0,
            processor: None,
            udp: None,
            file: true,
            prefix: Vec::new(),
            rules: Vec::new(),
        }
    }
}

fn address(text: &str) -> Option<SocketAddrV4> {
    match text.split_once(':') {
        Some((ip, port)) => Some(SocketAddrV4::new(ip.parse().ok()?, port.parse().ok()?)),
        None => text
            .parse::<Ipv4Addr>()
            .ok()
            .map(|ip| SocketAddrV4::new(ip, SYSLOG)),
    }
}

impl Config {
    /// Read a config file. A line that means nothing is given to `bad`, and
    /// the setting before it stays.
    pub fn parse(text: &[u8], mut bad: impl FnMut(&[u8])) -> Self {
        let mut config = Self::default();
        for line in text.split(|&b| b == b'\n') {
            let Some((&kind, rest)) = line.split_first() else {
                continue;
            };
            let word = std::str::from_utf8(rest).unwrap_or_default();
            let number = word.parse::<u64>().ok();
            let count = number.and_then(|n| usize::try_from(n).ok());
            let known = match kind {
                b'#' => true,
                b's' => number.map(|n| config.size = n).is_some(),
                b'n' => count.map(|n| config.keep = n).is_some(),
                b'N' => count.map(|n| config.least = Some(n)).is_some(),
                b't' => number.map(|n| config.age = n).is_some(),
                b'!' => {
                    config.processor = (!rest.is_empty()).then(|| rest.to_vec());
                    true
                }
                b'u' | b'U' => address(word)
                    .map(|to| {
                        config.udp = Some(to);
                        config.file = kind == b'u';
                    })
                    .is_some(),
                b'p' => {
                    config.prefix = rest.to_vec();
                    true
                }
                b'-' | b'+' | b'e' | b'E' => {
                    config.rules.push(Rule {
                        action: kind,
                        pattern: rest.to_vec(),
                    });
                    true
                }
                _ => false,
            };
            if !known {
                bad(line);
            }
        }
        // "min must be less than num."
        config.least = config
            .least
            .filter(|&least| config.keep == 0 || least < config.keep);
        config
    }

    /// Whether a message goes to the log, and to standard error. The last
    /// pattern that matches decides.
    pub fn select(&self, message: &[u8]) -> (bool, bool) {
        let mut to = (true, false);
        for rule in &self.rules {
            if matches(&rule.pattern, message) {
                match rule.action {
                    b'-' => to.0 = false,
                    b'+' => to.0 = true,
                    b'e' => to.1 = true,
                    _ => to.1 = false,
                }
            }
        }
        to
    }
}

/// Match a whole message. A star matches up to the first of the character
/// after it, a last star matches the rest, and a plus matches one or more of
/// the character after it. There is no backtracking.
pub fn matches(mut pattern: &[u8], mut text: &[u8]) -> bool {
    loop {
        let Some((&c, rest)) = pattern.split_first() else {
            return text.is_empty();
        };
        pattern = rest;
        match c {
            b'*' => {
                let Some(&next) = pattern.first() else {
                    return true;
                };
                match text.iter().position(|&b| b == next) {
                    Some(at) => text = &text[at..],
                    None => return false,
                }
            }
            b'+' if !pattern.is_empty() => {
                let next = pattern[0];
                pattern = &pattern[1..];
                let count = text.iter().take_while(|&&b| b == next).count();
                if count == 0 {
                    return false;
                }
                text = &text[count..];
            }
            c => match text.split_first() {
                Some((&b, rest)) if b == c => text = rest,
                _ => return false,
            },
        }
    }
}
