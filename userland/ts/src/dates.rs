//! The dates that `-r` finds in a line, and how long ago they were.
use bu_time::{Timestamp, Zone};

const MONTHS: [&[u8]; 12] = [
    b"jan", b"feb", b"mar", b"apr", b"may", b"jun", b"jul", b"aug", b"sep", b"oct", b"nov", b"dec",
];

/// The names of time zones that the original knows, with their minutes east.
/// The names of days, which it takes for zones too, are left out.
const ZONES: [(&[u8; 3], i64); 43] = [
    (b"ACT", -300),
    (b"ADT", -180),
    (b"AST", -240),
    (b"BRT", -180),
    (b"BST", 60),
    (b"CAT", -600),
    (b"CCT", 480),
    (b"CDT", -300),
    (b"CET", 60),
    (b"CST", -360),
    (b"ECT", 60),
    (b"EDT", -240),
    (b"EET", 120),
    (b"EST", -300),
    (b"EWT", -240),
    (b"FNT", -120),
    (b"FST", 120),
    (b"FWT", 60),
    (b"GMT", 0),
    (b"GST", 600),
    (b"HDT", -540),
    (b"HKT", 480),
    (b"HST", -600),
    (b"JST", 540),
    (b"KDT", 600),
    (b"KST", 540),
    (b"MDT", -360),
    (b"MET", 60),
    (b"MEZ", 60),
    (b"MNT", -240),
    (b"MSD", 240),
    (b"MSK", 180),
    (b"MST", -420),
    (b"NZD", 780),
    (b"NZT", 720),
    (b"PDT", -420),
    (b"PST", -480),
    (b"SST", 120),
    (b"SWT", 60),
    (b"UTC", 0),
    (b"WAT", -60),
    (b"WET", 0),
    (b"WST", 480),
];

const DAYS: [&[u8]; 7] = [b"sun", b"mon", b"tue", b"wed", b"thu", b"fri", b"sat"];

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Reads one text from the left. Each step fails without a match.
#[derive(Clone, Copy)]
struct Reader<'a> {
    text: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a [u8] {
        &self.text[self.at..]
    }
    fn skip(&mut self, b: u8) -> Option<()> {
        (self.rest().first() == Some(&b)).then(|| self.at += 1)
    }
    fn space(&mut self) -> Option<()> {
        let is_space = self.rest().first()?.is_ascii_whitespace();
        is_space.then(|| self.at += 1)
    }
    fn spaces(&mut self) -> Option<()> {
        let count = self.rest().iter().take_while(|b| b.is_ascii_whitespace());
        let count = count.count();
        self.at += count;
        (count > 0).then_some(())
    }
    /// All the digits there are, if they are `least` to `most`.
    fn digits(&mut self, least: usize, most: usize) -> Option<i64> {
        let count = self.rest().iter().take_while(|b| b.is_ascii_digit());
        let count = count.count();
        if !(least..=most).contains(&count) {
            return None;
        }
        let digits = std::str::from_utf8(&self.rest()[..count]).ok()?;
        self.at += count;
        digits.parse().ok()
    }
    fn word(&mut self) -> Option<&'a [u8]> {
        let word = self.rest().get(..3)?;
        self.at += 3;
        let is_whole = word.iter().all(|&b| is_word(b)) && self.is_end();
        is_whole.then_some(word)
    }
    /// The name of a day of the week. Another word, such as ERR, is no part of a date.
    fn weekday(&mut self) -> Option<()> {
        let word = self.word()?;
        let is_day = DAYS.iter().any(|day| day.eq_ignore_ascii_case(word));
        is_day.then_some(())
    }
    /// The number of a month from its name.
    fn month(&mut self) -> Option<i64> {
        let word = self.word()?;
        let at = MONTHS.iter().position(|m| m.eq_ignore_ascii_case(word))?;
        Some(at as i64 + 1)
    }
    /// The seconds of `HH:MM`, and of `:SS` with it if it `has_seconds`.
    fn clock(&mut self, has_seconds: bool) -> Option<i64> {
        let hour = self.digits(2, 2)?;
        self.skip(b':')?;
        let minute = self.digits(2, 2)?;
        let mut second = 0;
        if has_seconds {
            self.skip(b':')?;
            second = self.digits(2, 2)?;
        }
        let is_real = hour < 24 && minute < 60 && second < 60;
        is_real.then_some(hour * 3600 + minute * 60 + second)
    }
    /// The seconds east of `+HHMM`, or also of `+HH:MM` and `+HH`.
    fn offset(&mut self, is_iso: bool) -> Option<i64> {
        let sign = match self.rest().first()? {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        self.at += 1;
        let (hours, minutes);
        if let Some(number) = self.attempt(|r| r.digits(4, 4)) {
            (hours, minutes) = (number / 100, number % 100);
        } else {
            if !is_iso {
                return None;
            }
            hours = self.digits(2, 2)?;
            minutes = self
                .attempt(|r| {
                    r.skip(b':')?;
                    r.digits(2, 2)
                })
                .unwrap_or(0);
        }
        let is_real = hours < 24 && minutes < 60;
        is_real.then_some(sign * (hours * 3600 + minutes * 60))
    }
    /// Take a step, or stay where it started.
    fn attempt<T>(&mut self, step: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        let mut next = *self;
        let found = step(&mut next)?;
        *self = next;
        Some(found)
    }
    fn is_end(&self) -> bool {
        !self.rest().first().is_some_and(|&b| is_word(b))
    }
}

/// A date as it was written. What it leaves out comes from today.
struct Written {
    year: Option<i64>,
    month: i64,
    day: i64,
    second: i64,
    nano: u32,
    east: Option<i64>,
}

/// `2026-01-02T10:00:00.5Z`, which needs a fraction or an offset.
fn iso(r: &mut Reader) -> Option<Written> {
    let year = r.digits(4, 4)?;
    let mark = *r.rest().first()?;
    if !matches!(mark, b'-' | b':') {
        return None;
    }
    r.skip(mark)?;
    let month = r.digits(2, 2)?;
    r.skip(mark)?;
    let day = r.digits(2, 2)?;
    r.skip(b'T')?;
    let second = r.clock(true)?;
    let mut nano = 0;
    let fraction = r.attempt(|r| {
        r.skip(b'.')?;
        let digits = r.rest().iter().take_while(|b| b.is_ascii_digit());
        let digits: Vec<u8> = digits.copied().collect();
        r.at += digits.len();
        (!digits.is_empty()).then_some(digits)
    });
    for at in 0..9 {
        let digit = fraction.as_ref().and_then(|digits| digits.get(at));
        nano = nano * 10 + u32::from(digit.map_or(0, |d| d - b'0'));
    }
    let east = if fraction.is_some() && r.skip(b'Z').is_some() {
        Some(0)
    } else {
        r.attempt(|r| r.offset(true))
    };
    (fraction.is_some() || east.is_some()).then_some(Written {
        year: Some(year),
        month,
        day,
        second,
        nano,
        east,
    })
}

/// `Dec 26 10:00:00`, as system logs have it.
fn syslog(r: &mut Reader) -> Option<Written> {
    let month = r.month()?;
    r.spaces()?;
    let day = r.digits(1, 2)?;
    r.spaces()?;
    Some(Written {
        year: None,
        month,
        day,
        second: r.clock(true)?,
        nano: 0,
        east: None,
    })
}

/// `Sat, 26 Dec 2026 10:00:00 +0100`, as mail has it. The day of the week, the
/// year, and the zone may be missing.
fn mail(r: &mut Reader, now_year: i64) -> Option<Written> {
    if r.text[r.at].is_ascii_alphabetic() {
        r.weekday()?;
        let _ = r.skip(b',');
        r.spaces()?;
    }
    let day = r.digits(1, 2)?;
    r.spaces()?;
    let month = r.month()?;
    let year = r.attempt(|r| {
        r.spaces()?;
        let start = r.at;
        let year = r.digits(2, 4)?;
        r.spaces()?;
        match r.at - start {
            _ if year >= 1000 => Some(year),
            // Two digits are a year within fifty of this one.
            _ if year < 100 => {
                let year = now_year.div_euclid(100) * 100 + year;
                Some(match year - now_year {
                    51.. => year - 100,
                    ..-49 => year + 100,
                    _ => year,
                })
            }
            _ => None,
        }
    });
    if year.is_none() {
        r.space()?;
    }
    let second = r.clock(true)?;
    let east = r.attempt(|r| {
        r.space()?;
        r.attempt(|r| r.offset(false)).or_else(|| {
            let name = r.word()?;
            let zone = ZONES.iter().find(|(zone, _)| zone[..] == *name)?;
            Some(zone.1 * 60)
        })
    });
    Some(Written {
        year,
        month,
        day,
        second,
        nano: 0,
        east,
    })
}

/// `26/Dec/2026:10:00:00 +0100`, as the logs of web servers have it.
fn web(r: &mut Reader) -> Option<Written> {
    let day = r.digits(2, 2)?;
    r.skip(b'/')?;
    let month = r.month()?;
    r.skip(b'/')?;
    let year = r.digits(4, 4)?;
    r.skip(b':')?;
    let second = r.clock(true)?;
    let east = r.attempt(|r| {
        r.skip(b' ')?;
        r.offset(false).filter(|_| r.is_end())
    });
    Some(Written {
        year: Some(year),
        month,
        day,
        second,
        nano: 0,
        east,
    })
}

/// `Sat Dec 26 10:00`, as last(1) has it.
fn last(r: &mut Reader) -> Option<Written> {
    r.weekday()?;
    r.spaces()?;
    let month = r.month()?;
    r.spaces()?;
    let day = r.digits(2, 2)?;
    r.spaces()?;
    Some(Written {
        year: None,
        month,
        day,
        second: r.clock(false)?,
        nano: 0,
        east: None,
    })
}

type Form<'f> = dyn Fn(&mut Reader) -> Option<Written> + 'f;

pub(crate) struct Dates<'a> {
    pub zone: &'a Zone,
    pub now: Timestamp,
    /// The year and month of `now` in the zone.
    today: (i64, i64),
}

impl<'a> Dates<'a> {
    pub(crate) fn new(zone: &'a Zone, now: Timestamp) -> Option<Self> {
        let today = zone.format(now, "%Y %m").ok()?;
        let (year, month) = today.split_once(' ')?;
        let today = (year.parse().ok()?, month.parse().ok()?);
        Some(Self { zone, now, today })
    }

    fn time(&self, date: &Written) -> Option<Timestamp> {
        // A month that is still to come was the one of last year.
        let year = date
            .year
            .unwrap_or(self.today.0 - i64::from(date.month > self.today.1));
        let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let lengths = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let index = usize::try_from(date.month - 1).ok()?;
        let length = lengths.get(index)? + i64::from(date.month == 2 && is_leap);
        if !(1..=length).contains(&date.day) {
            return None;
        }
        let before: i64 = lengths[..index].iter().sum();
        let days = 365 * (year - 1970) + (year - 1).div_euclid(4) - (year - 1).div_euclid(100)
            + (year - 1).div_euclid(400)
            - 477
            + before
            + i64::from(date.month > 2 && is_leap)
            + date.day
            - 1;
        let wall = days * 86400 + date.second;
        let seconds = match date.east {
            Some(east) => wall - east,
            None => self.zone.told(wall, None, &mut 0).ok()?,
        };
        Timestamp::new(seconds, date.nano).ok()
    }

    /// The date that starts at `at`, and where it ends.
    fn date(&self, text: &[u8], at: usize) -> Option<(Timestamp, usize)> {
        let now_year = self.today.0;
        let forms: [&Form; 5] = [&iso, &syslog, &|r| mail(r, now_year), &web, &last];
        forms.iter().find_map(|form| {
            let mut reader = Reader { text, at };
            let written = form(&mut reader)?;
            let time = self.time(&written).filter(|_| reader.is_end())?;
            Some((time, reader.at))
        })
    }

    /// Write `line` with `put` in place of each of its dates.
    pub(crate) fn replace<E>(
        &self,
        line: &[u8],
        out: &mut Vec<u8>,
        mut put: impl FnMut(Timestamp, &mut Vec<u8>) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut at = 0;
        while at < line.len() {
            let starts = is_word(line[at]) && (at == 0 || !is_word(line[at - 1]));
            if let Some((time, end)) = starts.then(|| self.date(line, at)).flatten() {
                put(time, out)?;
                at = end;
            } else {
                out.push(line[at]);
                at += 1;
            }
        }
        Ok(())
    }

    /// How long before now, or after it, in at most two units.
    pub(crate) fn ago(&self, time: Timestamp) -> String {
        let mut seconds = self.now.seconds() - time.seconds();
        let is_part = time.nanoseconds() > 0;
        // A part of a second counts for a time to come only.
        if is_part && seconds > 0 {
            seconds -= 1;
        }
        if seconds == 0 {
            return if is_part { "just now" } else { "right now" }.into();
        }
        let way = if seconds > 0 { "ago" } else { "from now" };
        format!("{} {way}", span(seconds.unsigned_abs()))
    }
}

/// The two largest units that a time has, the rest rounded into the second.
pub(crate) fn span(seconds: u64) -> String {
    const UNITS: [(u64, char); 5] = [
        (365 * 86400, 'y'),
        (86400, 'd'),
        (3600, 'h'),
        (60, 'm'),
        (1, 's'),
    ];
    let units = |mut left: u64| {
        UNITS.into_iter().filter_map(move |(size, name)| {
            let count = left / size;
            left %= size;
            (count > 0).then_some((count, size, name))
        })
    };
    let last = units(seconds).nth(1).map_or(1, |(_, size, _)| size);
    let rounded = (seconds + last / 2) / last * last;
    let parts = units(rounded).map(|(count, _, name)| format!("{count}{name}"));
    parts.collect()
}
