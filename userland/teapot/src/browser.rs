//! modern_browser and ancient_browser: what the field User-Agent says of the age of a browser.
use crate::serve::Exchange;

/// The browsers that say which version they are, in the order in which they are looked for, as
/// some have the names of others in the field too.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub enum Browser {
    Opera,
    Msie,
    Gecko,
    Safari,
    Konqueror,
}
impl Browser {
    /// What is ahead of the version, and the first place where that can be, which is behind the
    /// likes of "Mozilla/4.0 (compatible; ".
    fn mark(self) -> (&'static [u8], usize) {
        match self {
            Self::Opera => (b"Opera", 0),
            Self::Msie => (b"MSIE ", 25),
            Self::Gecko => (b"rv:", 13),
            Self::Safari => (b"Safari/", 13),
            Self::Konqueror => (b"Konqueror/", 25),
        }
    }
    /// The version that the field names, if it is this browser's.
    fn version(self, agent: &[u8]) -> Option<u64> {
        let (mark, from) = self.mark();
        let rest = behind(agent.get(from..)?, mark)?;
        match self {
            // A slash or a space is in between.
            Self::Opera => Some(version(rest.get(1..)?)),
            _ if rest.is_empty() => None,
            _ => Some(version(rest)),
        }
    }
}
fn behind<'a>(text: &'a [u8], mark: &[u8]) -> Option<&'a [u8]> {
    let place = text.windows(mark.len()).position(|part| part == mark)?;
    Some(&text[place + mark.len()..])
}
/// The first four numbers of a version as one, in which each but the first has two digits.
fn version(text: &[u8]) -> u64 {
    let end = text.iter().position(|b| !matches!(b, b'0'..=b'9' | b'.'));
    let mut parts = text[..end.unwrap_or(text.len())].split(|byte| *byte == b'.');
    let number = |part: &[u8]| {
        let digits = part.iter().map(|byte| u64::from(byte - b'0'));
        digits.fold(0u64, |all, digit| {
            all.saturating_mul(10).saturating_add(digit)
        })
    };
    [1_000_000, 10_000, 100, 1].iter().fold(0, |all, scale| {
        let part = parts.next().map_or(0, number);
        part.saturating_mul(*scale).saturating_add(all)
    })
}
/// The least version of a directive, whose words are numbers with dots between them.
pub fn least(word: &[u8]) -> Option<u64> {
    let is_version = word.iter().all(|b| matches!(b, b'0'..=b'9' | b'.'));
    is_version.then(|| version(word))
}

/// The browsers that count as modern.
#[derive(Clone, Default)]
pub struct Modern {
    /// Each with its least version, in the order of the browsers.
    versions: Vec<(Browser, u64)>,
    pub has_unlisted: bool,
}
impl Modern {
    /// Of two lines for a browser, the first one counts.
    pub fn add(&mut self, browser: Browser, least: u64) {
        let place = self.versions.partition_point(|own| own.0 < browser);
        if self.versions.get(place).is_none_or(|own| own.0 != browser) {
            self.versions.insert(place, (browser, least));
        }
    }
    /// Whether one of the versions makes a browser modern. None is a browser without one here.
    fn has(&self, agent: &[u8]) -> Option<bool> {
        let (first, _) = self.versions.first()?;
        if *first != Browser::Opera && Browser::Opera.version(agent).is_some() {
            return Some(false);
        }
        let mut found = self.versions.iter();
        found.find_map(|(browser, least)| Some(browser.version(agent)? >= *least))
    }
}

impl Exchange {
    pub fn is_modern(&self) -> bool {
        let settings = self.settings();
        let modern = &settings.modern_browser;
        let Some(agent) = self.request.field("user-agent") else {
            return modern.has_unlisted;
        };
        modern.has(agent).unwrap_or_else(|| {
            let is_ancient = settings.ancient_browser.iter().any(|name| match &name[..] {
                b"" => true,
                b"netscape4" => is_netscape(agent),
                name => agent.windows(name.len()).any(|part| part == name),
            });
            !is_ancient && modern.has_unlisted
        })
    }
    /// Whether this is Internet Explorer, whose name old versions of Opera have too.
    pub fn is_msie(&self) -> bool {
        // Behind the name is a version such as 6.0.
        let is_msie = |agent| behind(agent, b"MSIE ").is_some_and(|rest| rest.len() > 2);
        let agent = self.request.field("user-agent");
        agent.is_some_and(|agent| is_msie(agent) && behind(agent, b"Opera").is_none())
    }
}
/// Netscape up to version 4, as "Mozilla/4.7 [en]".
fn is_netscape(agent: &[u8]) -> bool {
    let version = agent
        .strip_prefix(b"Mozilla/")
        .and_then(|rest| rest.first());
    agent.len() > 13 && matches!(version, Some(b'1'..=b'4'))
}

#[test]
fn versions() {
    for (text, number) in [
        ("5.5", 5_050_000),
        ("4000.99.99.99", 4_000_999_999),
        ("10.0b1", 10_000_000),
        ("1.2.3.4.5", 1_020_304),
        ("", 0),
        ("99999999999999999999.9", u64::MAX),
    ] {
        assert_eq!(version(text.as_bytes()), number, "{text}");
    }
}
