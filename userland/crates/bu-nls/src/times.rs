//! LC_TIME: the names and formats of dates.
use crate::format::File;
use crate::{text, values, Reader, Text, Values, Variables};
use std::borrow::Cow;
use std::env;

/// The years that a calendar counts from an event.
#[derive(Clone, Debug, PartialEq)]
pub struct Era {
    pub name: Text,
    /// How a year of it is written.
    pub format: Text,
    /// The number of the first year.
    offset: i64,
    /// The first and the last day, as year, month, and day. The first is the
    /// later one in an era before an event.
    start: (i64, i64, i64),
    end: (i64, i64, i64),
    /// Whether the first year has the highest number.
    is_falling: bool,
}

impl Era {
    /// Read `direction:offset:start:end:name:format`, as POSIX describes the
    /// `era` keyword.
    fn parse(value: &[u8]) -> Option<Self> {
        let date = |s: &[u8]| -> Option<(i64, i64, i64)> {
            match s {
                b"-*" => return Some((i64::MIN, 1, 1)),
                b"+*" => return Some((i64::MAX, 12, 31)),
                _ => {}
            }
            let s = std::str::from_utf8(s).ok()?;
            let mut parts = s.rsplitn(3, '/').map(|part| part.parse().ok());
            let (day, month, year) = (parts.next()??, parts.next()??, parts.next()??);
            // There is no year 0 here: the year before 1 is -1.
            Some((year + i64::from(year < 0), month, day))
        };
        let mut parts = value.splitn(6, |&b| b == b':');
        let mut next = || parts.next();
        let is_falling = next()? == b"-";
        let offset = std::str::from_utf8(next()?).ok()?.parse().ok()?;
        Some(Self {
            is_falling,
            offset,
            start: date(next()?)?,
            end: date(next()?)?,
            name: Cow::Owned(next()?.to_vec()),
            format: Cow::Owned(next()?.to_vec()),
        })
    }

    /// The number that a year has in this era.
    pub fn year(&self, year: i64) -> i64 {
        let distance = self.start.0.abs_diff(year).min(1 << 60) as i64;
        if self.is_falling {
            self.offset.saturating_sub(distance)
        } else {
            self.offset.saturating_add(distance)
        }
    }

    fn has(&self, day: (i64, i64, i64)) -> bool {
        (self.start.min(self.end)..=self.start.max(self.end)).contains(&day)
    }
}

/// The keywords of LC_TIME in POSIX, by what they are for.
#[derive(Clone, Debug)]
pub struct Times {
    /// From Sunday.
    pub short_days: [Text; 7],
    pub days: [Text; 7],
    /// In the form that stands in a date.
    pub short_months: [Text; 12],
    pub months: [Text; 12],
    /// In the form of a name that stands alone, where it is another one.
    pub short_months_alone: [Text; 12],
    pub months_alone: [Text; 12],
    /// For the hours before noon, and after.
    pub halves: [Text; 2],
    pub date_and_time: Text,
    pub date: Text,
    pub time: Text,
    /// With the half of the day.
    pub short_time: Text,
    /// How date(1) writes a date without a format.
    pub full: Text,
    pub era_date_and_time: Text,
    pub era_date: Text,
    pub era_time: Text,
    pub eras: Vec<Era>,
    /// How the numbers from 0 are written with the modifier O.
    pub digits: Vec<Text>,
    /// The first day of a week in a calendar, from 0 for Sunday.
    pub first_day: u8,
}

const SHORT_DAYS: [Text; 7] = [
    text("Sun"),
    text("Mon"),
    text("Tue"),
    text("Wed"),
    text("Thu"),
    text("Fri"),
    text("Sat"),
];
const DAYS: [Text; 7] = [
    text("Sunday"),
    text("Monday"),
    text("Tuesday"),
    text("Wednesday"),
    text("Thursday"),
    text("Friday"),
    text("Saturday"),
];
const SHORT_MONTHS: [Text; 12] = [
    text("Jan"),
    text("Feb"),
    text("Mar"),
    text("Apr"),
    text("May"),
    text("Jun"),
    text("Jul"),
    text("Aug"),
    text("Sep"),
    text("Oct"),
    text("Nov"),
    text("Dec"),
];
const MONTHS: [Text; 12] = [
    text("January"),
    text("February"),
    text("March"),
    text("April"),
    text("May"),
    text("June"),
    text("July"),
    text("August"),
    text("September"),
    text("October"),
    text("November"),
    text("December"),
];

/// The values of the C locale.
pub static C: Times = Times {
    short_days: SHORT_DAYS,
    days: DAYS,
    short_months: SHORT_MONTHS,
    months: MONTHS,
    short_months_alone: SHORT_MONTHS,
    months_alone: MONTHS,
    halves: [text("AM"), text("PM")],
    date_and_time: text("%a %b %e %H:%M:%S %Y"),
    date: text("%m/%d/%y"),
    time: text("%H:%M:%S"),
    short_time: text("%I:%M:%S %p"),
    full: text("%a %b %e %H:%M:%S %Z %Y"),
    era_date_and_time: text(""),
    era_date: text(""),
    era_time: text(""),
    eras: Vec::new(),
    digits: Vec::new(),
    first_day: 0,
};

fn owned(s: &[u8]) -> Text {
    Cow::Owned(s.to_vec())
}

/// A value, or that of the C locale if there is none.
fn or(s: &[u8], default: &Text) -> Text {
    if s.is_empty() {
        default.clone()
    } else {
        owned(s)
    }
}

impl Times {
    /// Those of the locale in the environment.
    pub fn current() -> Self {
        Self::of(&|key| env::var_os(key), Reader::Program)
    }

    /// Those of the locale in these variables.
    pub fn of(get: &Variables, reader: Reader) -> Self {
        Self::read(get, reader).unwrap_or_else(|| C.clone())
    }

    /// Whether the locale in the environment has names of its own on this system. `current` gives those of
    /// the C locale otherwise.
    pub fn are_own() -> bool {
        Self::read(&|key| env::var_os(key), Reader::Program).is_some()
    }

    fn read(get: &Variables, reader: Reader) -> Option<Self> {
        match values(get, "LC_TIME", reader)? {
            Values::Compiled(file) => Some(Self::compiled(&file)),
            Values::Lines(data) => Self::lines(&data),
            Values::Unordered(_) => None,
        }
    }

    fn compiled(file: &File) -> Self {
        fn names<const N: usize>(file: &File, element: usize) -> [Text; N] {
            let mut names = file.strings(element, N).into_iter();
            std::array::from_fn(|_| owned(names.next().unwrap_or(b"")))
        }
        // The older of these locales have no names that stand alone.
        let alone = |element, names: &[Text; 12]| -> [Text; 12] {
            let mut alone = names_or(file.strings(element, 12), names);
            if alone.iter().all(|name| name.is_empty()) {
                alone = names.clone();
            }
            alone
        };
        let text = |element| owned(file.string(element));
        let (short_months, months) = (names(file, 14), names(file, 26));
        let mut digits: Vec<Text> = file.strings(47, 100).into_iter().map(owned).collect();
        let used = digits.iter().rposition(|digit| !digit.is_empty());
        digits.truncate(used.map_or(0, |last| last + 1));
        let eras = file.strings(44, file.word(50).min(1000) as usize);
        Self {
            short_days: names(file, 0),
            days: names(file, 7),
            short_months_alone: alone(135, &short_months),
            months_alone: alone(111, &months),
            short_months,
            months,
            halves: names(file, 38),
            date_and_time: text(40),
            date: text(41),
            time: text(42),
            short_time: or(file.string(43), &C.short_time),
            full: or(file.string(108), &C.full),
            era_date_and_time: text(48),
            era_date: text(46),
            era_time: text(49),
            eras: eras.into_iter().filter_map(Era::parse).collect(),
            digits,
            first_day: file.byte(104).wrapping_sub(1) % 7,
        }
    }

    /// The order of the lines was found with locale(1) on macOS 27.
    fn lines(data: &[u8]) -> Option<Self> {
        let lines: Vec<&[u8]> = data.split(|&b| b == b'\n').collect();
        fn names<const N: usize>(lines: &[&[u8]], first: usize) -> [Text; N] {
            std::array::from_fn(|n| owned(lines[first + n]))
        }
        if lines.len() < 58 {
            return None;
        }
        let lines = &lines[..];
        let (short_months, months) = (names(lines, 0), names(lines, 12));
        Some(Self {
            short_days: names(lines, 24),
            days: names(lines, 31),
            short_months_alone: short_months.clone(),
            months_alone: names_or(lines[44..56].to_vec(), &months),
            short_months,
            months,
            time: owned(lines[38]),
            date: owned(lines[39]),
            date_and_time: owned(lines[40]),
            halves: names(lines, 41),
            short_time: or(lines[57], &C.short_time),
            ..C.clone()
        })
    }

    /// The era of a day, if the locale has one for it.
    pub fn era(&self, day: (i64, i64, i64)) -> Option<&Era> {
        self.eras.iter().find(|era| era.has(day))
    }
}

/// Twelve names, each with another one for a place that has none.
fn names_or(names: Vec<&[u8]>, others: &[Text; 12]) -> [Text; 12] {
    std::array::from_fn(|n| or(names.get(n).copied().unwrap_or(b""), &others[n]))
}
