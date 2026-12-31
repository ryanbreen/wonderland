//! Times as systemd's programs show them. The steps are those that systemd-analyze 257 prints.
use bu_time::{Timestamp, Zone};
use std::time::{SystemTime, UNIX_EPOCH};

const SECOND: u64 = 1000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;
const MONTH: u64 = 2_629_800 * SECOND;
const YEAR: u64 = 12 * MONTH;

/// The time of now, in milliseconds from 1970.
pub fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_millis() as u64
}

fn distance(ms: u64) -> String {
    let many = |n: u64, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    let two =
        |unit, word, part, words| many(ms / unit, word) + " " + &many(ms % unit / part, words);
    if ms >= YEAR {
        two(YEAR, "year", MONTH, "month")
    } else if ms >= MONTH {
        two(MONTH, "month", DAY, "day")
    } else if ms >= WEEK {
        two(WEEK, "week", DAY, "day")
    } else if ms >= 2 * DAY {
        many(ms / DAY, "day")
    } else if ms >= DAY + HOUR {
        format!("1 day {}h", (ms - DAY) / HOUR)
    } else if ms >= 6 * HOUR {
        format!("{}h", ms / HOUR)
    } else if ms >= HOUR {
        format!("{}h {}min", ms / HOUR, ms % HOUR / MINUTE)
    } else if ms >= 5 * MINUTE {
        format!("{}min", ms / MINUTE)
    } else if ms >= MINUTE {
        format!("{}min {}s", ms / MINUTE, ms % MINUTE / SECOND)
    } else if ms >= SECOND {
        format!("{}s", ms / SECOND)
    } else {
        format!("{ms}ms")
    }
}

/// How long ago something was.
pub fn ago(ms: u64) -> String {
    distance(ms) + " ago"
}

/// How long it is until then, in a list.
pub fn left(ms: u64) -> String {
    distance(ms)
}

/// A length of time with all its parts.
pub fn span(ms: u64) -> String {
    let units = [
        (YEAR, "y"),
        (MONTH, "month"),
        (WEEK, "w"),
        (DAY, "d"),
        (HOUR, "h"),
        (MINUTE, "min"),
    ];
    let mut rest = ms;
    let mut parts = Vec::new();
    for (unit, name) in units {
        if rest >= unit {
            parts.push(format!("{}{name}", rest / unit));
            rest %= unit;
        }
    }
    let fraction = |ms: u64| format!(".{ms:03}").trim_end_matches('0').to_owned();
    if rest >= SECOND || (rest > 0 && !parts.is_empty()) {
        let part = if rest % SECOND == 0 {
            String::new()
        } else {
            fraction(rest % SECOND)
        };
        parts.push(format!("{}{part}s", rest / SECOND));
    } else if rest > 0 || parts.is_empty() {
        parts.push(format!("{rest}ms"));
    }
    if ms == 0 {
        return "0".into();
    }
    parts.join(" ")
}

/// A length of time in microseconds with all its parts, down to `least`, a power of ten.
pub fn length(us: u64, least: u64) -> String {
    match us {
        u64::MAX => return "infinity".into(),
        0 => return "0".into(),
        _ => {}
    }
    let units = [
        (YEAR * 1000, "y"),
        (MONTH * 1000, "month"),
        (WEEK * 1000, "w"),
        (DAY * 1000, "d"),
        (HOUR * 1000, "h"),
        (MINUTE * 1000, "min"),
        (SECOND * 1000, "s"),
        (1000, "ms"),
        (1, "us"),
    ];
    let mut rest = us;
    let mut parts = Vec::new();
    for (unit, name) in units {
        if rest < unit || (rest < least && !parts.is_empty()) {
            continue;
        }
        let (whole, below) = (rest / unit, rest % unit);
        rest = below;
        let fraction = below / least * least;
        if unit < MINUTE * 1000 && below > 0 && unit > least {
            let width = unit.ilog10() as usize;
            let digits = format!("{fraction:0width$}");
            let digits = &digits[..width - least.ilog10() as usize];
            parts.push(format!("{whole}.{digits}{name}"));
            break;
        }
        parts.push(format!("{whole}{name}"));
    }
    parts.join(" ")
}

/// A time like `Wed 2026-12-30 00:19:52 UTC`.
pub fn stamp(ms: u64, zone: &Zone) -> String {
    let time = Timestamp::new((ms / 1000) as i64, 0);
    let text = time.and_then(|time| zone.format(time, "%a %Y-%m-%d %H:%M:%S %Z"));
    text.unwrap_or_else(|_| "n/a".into())
}

#[test]
fn distances_and_spans_have_systemds_steps() {
    // From `systemd-analyze timestamp -- -N` and `systemd-analyze timespan N` of Debian 13.
    for (seconds, distance, whole) in [
        (59, "59s", "59s"),
        (61, "1min 1s", "1min 1s"),
        (120, "2min 0s", "2min"),
        (301, "5min", "5min 1s"),
        (3600, "1h 0min", "1h"),
        (18000, "5h 0min", "5h"),
        (21660, "6h", "6h 1min"),
        (86400, "24h", "1d"),
        (90000, "1 day 1h", "1d 1h"),
        (180_000, "2 days", "2d 2h"),
        (604_800, "1 week 0 days", "1w"),
        (700_000, "1 week 1 day", "1w 1d 2h 26min 40s"),
        (2_629_800, "1 month 0 days", "1month"),
        (6_000_000, "2 months 8 days", "2month 1w 1d 13h 40min"),
        (34_300_000, "1 year 1 month", "1y 1month 1d 7h 16min 40s"),
    ] {
        assert_eq!(ago(seconds * 1000), format!("{distance} ago"));
        assert_eq!(span(seconds * 1000), whole);
    }
    assert_eq!(
        [ago(999), span(26), span(1384)],
        ["999ms ago", "26ms", "1.384s"]
    );
}
