//! Times and lengths of time in microseconds, as systemd.time(7) writes them.
pub use bu_service::length as span;
use bu_time::{Timestamp, Zone};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SECOND: u64 = 1_000_000;

/// How --timestamp has times shown.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Stamp {
    #[default]
    Pretty,
    Micro,
    Utc,
    MicroUtc,
    Unix,
}

impl Stamp {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "pretty" => Self::Pretty,
            "us" | "\u{b5}s" | "\u{3bc}s" => Self::Micro,
            "utc" => Self::Utc,
            "us+utc" | "\u{b5}s+utc" | "\u{3bc}s+utc" => Self::MicroUtc,
            "unix" => Self::Unix,
            _ => return None,
        })
    }

    /// A time since 1970, and nothing for none.
    pub fn show(self, us: u64) -> String {
        if us == 0 || us == u64::MAX {
            return String::new();
        }
        let zone = match self {
            Self::Unix => return format!("@{}", us / SECOND),
            Self::Utc | Self::MicroUtc => Zone::utc(),
            Self::Pretty | Self::Micro => crate::zone(),
        };
        let part = match self {
            Self::Micro | Self::MicroUtc => format!(".{:06}", us % SECOND),
            _ => String::new(),
        };
        let time = Timestamp::new((us / SECOND) as i64, 0);
        let form = format!("%a %Y-%m-%d %H:%M:%S{part} %Z");
        let text = time.and_then(|time| zone.format(time, &form));
        text.unwrap_or_else(|_| "n/a".into())
    }
}

pub fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_micros() as u64
}

/// The clock that began with the system.
pub fn monotonic() -> u64 {
    bu_sys::klog::monotonic().map_or(0, |at| at.tv_sec as u64 * SECOND + at.tv_nsec as u64 / 1000)
}

/// How far a time is from another, in at most two parts.
pub fn distance(from: u64, to: u64) -> String {
    let us = from.abs_diff(to);
    if us < 1000 {
        return format!("{us}us");
    }
    bu_service::left(us / 1000)
}

/// The same, with the word for its side.
pub fn away(time: u64, now: u64) -> String {
    let side = if time > now { "left" } else { "ago" };
    format!("{} {side}", distance(time, now))
}

/// A length like `5min` or `1h 30m`, where a bare number is of seconds.
pub fn span_of(text: &str) -> Option<u64> {
    if text == "infinity" {
        return Some(u64::MAX);
    }
    let us = bu_service::when::span(text)?;
    u64::try_from(us).ok()
}

#[test]
fn lengths_have_the_parts_of_systemd_analyze() {
    for (us, all, some) in [
        (292, "292us", "292us"),
        (3_004, "3.004ms", "3ms"),
        (1_500_000, "1.500000s", "1.500s"),
        (90 * SECOND, "1min 30s", "1min 30s"),
        (46_112_213_902, "12h 48min 32.213902s", "12h 48min 32.213s"),
        (86_400 * SECOND, "1d", "1d"),
        (u64::MAX, "infinity", "infinity"),
        (0, "0", "0"),
    ] {
        assert_eq!([span(us, 1), span(us, 1000)], [all, some]);
    }
    assert_eq!(span_of("1h 30m"), Some(5400 * SECOND));
    assert_eq!(span_of("soon"), None);
}
