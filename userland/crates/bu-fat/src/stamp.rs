//! The time of a directory entry (FAT specification, section 6.1): two
//! seconds are its smallest step, and its years are 1980 through 2107.
use bu_time::{Timestamp, Zone};
use std::{
    env,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub time: u16,
    pub date: u16,
}

/// The seconds of `SOURCE_DATE_EPOCH`, which stand for the present in an image
/// that must come out the same each time.
pub fn pinned() -> Result<Option<u64>, String> {
    let Some(text) = env::var_os("SOURCE_DATE_EPOCH") else {
        return Ok(None);
    };
    let digits = text
        .to_str()
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    match digits.and_then(|s| s.parse::<i64>().ok()) {
        Some(seconds) => Ok(Some(seconds as u64)),
        None => Err(format!(
            "SOURCE_DATE_EPOCH is too big or contains non-digits: \"{}\"",
            text.to_string_lossy()
        )),
    }
}

impl Stamp {
    /// The first moment that an entry can have, for a time that it cannot hold.
    const FIRST: Self = Self {
        time: 0,
        date: 0x21,
    };

    /// The present in the zone of the user, or else the pinned time in UTC.
    pub fn now() -> Result<Self, String> {
        if let Some(seconds) = pinned()? {
            return Ok(Self::utc(seconds));
        }
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |t| t.as_secs());
        let zone = Zone::load(env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
        Ok(Self::at(seconds, &zone))
    }

    pub fn utc(seconds: u64) -> Self {
        Self::at(seconds, &Zone::utc())
    }

    fn at(seconds: u64, zone: &Zone) -> Self {
        let fields = i64::try_from(seconds)
            .ok()
            .and_then(|s| Timestamp::new(s, 0).ok())
            .and_then(|t| zone.format(t, "%Y %m %d %H %M %S").ok());
        let fields: Vec<u32> = fields
            .iter()
            .flat_map(|s| s.split(' '))
            .filter_map(|s| s.parse().ok())
            .collect();
        match fields[..] {
            [year @ 1980..=2107, month, day, hour, minute, second] => Self {
                time: (hour << 11 | minute << 5 | second / 2) as u16,
                date: ((year - 1980) << 9 | month << 5 | day) as u16,
            },
            _ => Self::FIRST,
        }
    }
}

#[test]
fn stamps_hold_the_years_of_the_format() {
    let of = |s| Stamp::utc(s);
    assert_eq!(
        of(1_000_000_000),
        Stamp {
            time: 0x0dd4,
            date: 0x2b29
        }
    );
    for outside in [0, 315_532_799, 4_354_819_200, u64::MAX] {
        assert_eq!(of(outside), Stamp::FIRST);
    }
    assert_eq!(
        of(4_354_819_199),
        Stamp {
            time: 0xbf7d,
            date: 0xff9f
        }
    );
}
