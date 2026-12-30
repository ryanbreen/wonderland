//! The times that at(1) takes: a time of day, then a date, then one step from there.
//!
//! What each form means was recorded from Debian's at 3.2.5 on a clock that stood still, and
//! src/times.tsv has the records.
use bu_time::{Timestamp, Zone};

/// Why there is no time. The words are at's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// What is wrong, and the part of the text where that shows.
    Text {
        why: &'static str,
        last: String,
    },
    /// Nothing says when.
    Nothing,
    Past,
    /// The spool cannot name a minute so far ahead.
    Far,
    /// The value of -t.
    Digits(String),
}
type Result<T> = std::result::Result<T, Fault>;

const DAY: i64 = 86_400;
const SYNTAX: &str = "syntax error";
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const DAYS: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Minute,
    Hour,
    Day,
    Week,
    Month,
    Year,
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Now,
    Noon,
    Midnight,
    Teatime,
    Am,
    Pm,
    Utc,
    Today,
    Tomorrow,
    Next,
    Month(i64),
    Weekday(i64),
    Unit(Unit),
    /// Two numbers with one of `:.,'h` between them.
    Clock(i64, i64),
    /// D.M.Y and Y-M-D in one piece, as year, month, and day.
    Date([i64; 3]),
    /// Digits, whose number decides what they can be.
    Digits(String),
    Sign(char),
    End,
}
const WORDS: [(&str, Token); 21] = [
    ("now", Token::Now),
    ("noon", Token::Noon),
    ("midnight", Token::Midnight),
    ("teatime", Token::Teatime),
    ("am", Token::Am),
    ("pm", Token::Pm),
    ("utc", Token::Utc),
    ("today", Token::Today),
    ("tomorrow", Token::Tomorrow),
    ("next", Token::Next),
    ("min", Token::Unit(Unit::Minute)),
    ("minute", Token::Unit(Unit::Minute)),
    ("minutes", Token::Unit(Unit::Minute)),
    ("hour", Token::Unit(Unit::Hour)),
    ("hours", Token::Unit(Unit::Hour)),
    ("day", Token::Unit(Unit::Day)),
    ("days", Token::Unit(Unit::Day)),
    ("week", Token::Unit(Unit::Week)),
    ("weeks", Token::Unit(Unit::Week)),
    ("month", Token::Unit(Unit::Month)),
    ("months", Token::Unit(Unit::Month)),
];
/// The longest word that the text starts with. A name of a month or of a day has three
/// letters or all of them.
fn word(text: &str) -> Option<(usize, Token)> {
    let starts =
        |name: &str| text.len() >= name.len() && text.as_bytes()[..name.len()].eq_ignore_ascii_case(name.as_bytes());
    let years = [("year", Token::Unit(Unit::Year)), ("years", Token::Unit(Unit::Year))];
    let plain = WORDS.iter().chain(&years).map(|(name, token)| (*name, token.clone()));
    let months = MONTHS.iter().zip(0..).map(|(name, n)| (*name, Token::Month(n)));
    let days = DAYS.iter().zip(0..).map(|(name, n)| (*name, Token::Weekday(n)));
    let named = months.chain(days).flat_map(|(name, token)| [(&name[..3], token.clone()), (name, token)]);
    let found = plain.chain(named).filter(|(name, _)| starts(name));
    found.max_by_key(|(name, _)| name.len()).map(|(name, token)| (name.len(), token))
}
/// How many digits the text starts with, at most `most`.
fn digits(text: &[u8], most: usize) -> usize {
    text.iter().take(most).take_while(|c| c.is_ascii_digit()).count()
}
fn number(text: &[u8]) -> i64 {
    text.iter().fold(0i64, |n, c| n.saturating_mul(10).saturating_add(i64::from(c - b'0')))
}
/// Years of two digits are from 1970 to 2069.
fn century(year: i64, digits: usize) -> i64 {
    match (digits, year) {
        (2, 70..) => 1900 + year,
        (2, _) => 2000 + year,
        _ => year,
    }
}
/// D.M.Y or Y-M-D.
fn date(text: &[u8]) -> Option<(usize, Token)> {
    let first = digits(text, usize::MAX);
    let sign = *text.get(first)?;
    let rest = &text[first + 1..];
    let second = digits(rest, usize::MAX);
    if !matches!(second, 1 | 2) || rest.get(second) != Some(&sign) {
        return None;
    }
    let last = &rest[second + 1..];
    let third = digits(last, usize::MAX);
    let (a, b, c) = (number(&text[..first]), number(&rest[..second]), number(&last[..third]));
    let found = match (sign, first, third) {
        (b'.', 1 | 2, 2 | 4) => [century(c, third), b, a],
        (b'-', 2 | 4, 1 | 2) => [century(a, first), b, c],
        _ => return None,
    };
    Some((first + second + third + 2, Token::Date(found)))
}
fn clock(text: &[u8]) -> Option<(usize, Token)> {
    let n = match digits(text, 3) {
        2 if text[0] > b'2' => return None,
        n @ (1 | 2) => n,
        _ => return None,
    };
    let minutes = text.get(n + 1..n + 3)?;
    let is = matches!(text[n], b':' | b'.' | b',' | b'\'' | b'h' | b'H') && digits(minutes, 2) == 2;
    is.then(|| (n + 3, Token::Clock(number(&text[..n]), number(minutes))))
}

struct Reader<'a> {
    rest: &'a str,
    token: Token,
    /// The text of the token, or of the last one when the text has ended.
    last: &'a str,
}
impl<'a> Reader<'a> {
    fn new(text: &'a str) -> Result<Self> {
        let mut reader = Self { rest: text, token: Token::End, last: "" };
        reader.next()?;
        Ok(reader)
    }
    fn fault<T>(&self, why: &'static str) -> Result<T> {
        Err(Fault::Text { why, last: self.last.to_owned() })
    }
    fn next(&mut self) -> Result<Token> {
        self.rest = self.rest.trim_start();
        let bytes = self.rest.as_bytes();
        let (length, token) = match bytes.first() {
            None => return Ok(std::mem::replace(&mut self.token, Token::End)),
            Some(b'0'..=b'9') => date(bytes).or_else(|| clock(bytes)).unwrap_or_else(|| {
                let n = digits(bytes, usize::MAX);
                (n, Token::Digits(self.rest[..n].to_owned()))
            }),
            Some(&c @ (b'+' | b'-' | b'/' | b',')) => (1, Token::Sign(c.into())),
            Some(_) => match word(self.rest) {
                Some(found) => found,
                None => {
                    let n = self.rest.chars().next().map_or(0, char::len_utf8);
                    self.last = &self.rest[..n];
                    return self.fault(SYNTAX);
                }
            },
        };
        (self.last, self.rest) = self.rest.split_at(length);
        Ok(std::mem::replace(&mut self.token, token))
    }
    /// Take one or two digits.
    fn short(&mut self) -> Result<i64> {
        match &self.token {
            Token::Digits(text) if text.len() <= 2 => {
                let n = number(text.as_bytes());
                self.next().map(|_| n)
            }
            _ => self.fault(SYNTAX),
        }
    }
    fn is_year(&self) -> bool {
        matches!(&self.token, Token::Digits(text) if matches!(text.len(), 2 | 4))
    }
    /// Take a year of two or four digits.
    fn year(&mut self) -> Result<i64> {
        match &self.token {
            Token::Digits(text) if self.is_year() => {
                let year = century(number(text.as_bytes()), text.len());
                self.next().map(|_| year)
            }
            _ => self.fault(SYNTAX),
        }
    }
    fn month(&self, month: i64) -> Result<i64> {
        match month {
            1..=12 => Ok(month - 1),
            _ => self.fault("Error in month number"),
        }
    }
    fn day(&self, day: i64) -> Result<i64> {
        match day {
            1..=31 => Ok(day),
            _ => self.fault("Error in day of month"),
        }
    }
    /// Take a day of the month in digits.
    fn day_digits(&mut self) -> Result<i64> {
        if let Token::Digits(text) = &self.token {
            if text.len() <= 2 {
                self.day(number(text.as_bytes()))?;
            }
        }
        self.short()
    }
}

/// The days from 1970 to a date, in whichever month its day falls. Months count from 0.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = year + month.div_euclid(12);
    let month = month.rem_euclid(12);
    let shifted = if month < 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 10) % 12) + 2) / 5 + day - 1;
    let era = shifted.div_euclid(400);
    let of_era = shifted.rem_euclid(400);
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}
/// What a clock on the wall shows.
struct Wall {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    weekday: i64,
}
impl Wall {
    fn new(zone: &Zone, now: i64) -> Option<Self> {
        let text = zone.format(Timestamp::new(now, 0).ok()?, "%Y %m %d %H %M %w").ok()?;
        let mut parts = text.split(' ').map(|n| n.parse::<i64>().ok());
        let mut part = || parts.next().flatten();
        Some(Self { year: part()?, month: part()? - 1, day: part()?, hour: part()?, minute: part()?, weekday: part()? })
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Day {
    /// The next one that has the time.
    Any,
    Today,
    Tomorrow,
    Weekday(i64),
    Named {
        year: Option<i64>,
        month: i64,
        day: i64,
    },
}
/// The last minute that the name of a job's file can hold.
pub const LAST: i64 = u32::MAX as i64;

/// The second in which a job is due, as the words that at was given say it. The clock stands at
/// `now`, and seconds do not count.
pub fn parse(text: &str, now: i64, zone: &Zone) -> Result<i64> {
    let mut r = Reader::new(text)?;
    if r.token == Token::End {
        return Err(Fault::Nothing);
    }
    let first = r.token.clone();
    // The time of day in minutes, or none for the present one.
    let mut time = None;
    let mut present = false;
    match first {
        Token::Now => {
            present = true;
            r.next()?;
        }
        Token::Noon | Token::Midnight | Token::Teatime => {
            time = Some(match first {
                Token::Noon => 720,
                Token::Midnight => 0,
                _ => 960,
            });
            r.next()?;
        }
        Token::Clock(hour, minute) => {
            if hour > 24 {
                return r.fault("Problem in hours specification");
            }
            if minute > 60 {
                return r.fault("Problem in minutes specification");
            }
            r.next()?;
            time = Some(half(&mut r, hour)? * 60 + minute);
        }
        Token::Digits(text) if text.len() == 4 && !r.rest.starts_with('-') => {
            let (hour, minute) = text.split_at(2);
            let (hour, minute) = (number(hour.as_bytes()), number(minute.as_bytes()));
            if hour > 24 {
                return r.fault("Problem in hours specification");
            }
            if minute > 60 {
                return r.fault("Problem in minutes specification");
            }
            r.next()?;
            time = Some(hour * 60 + minute);
        }
        _ => (),
    }
    let mut day = Day::Any;
    let mut utc = false;
    let mut dated = present;
    let is_date = matches!(&r.token, Token::Digits(text) if matches!(text.len(), 6 | 8));
    if let (Token::Digits(_), None, false, false) = (&r.token, time, present, is_date) {
        // A number alone is an hour with a half of the day, or a day with a month. A date in one
        // piece is left for later.
        let n = r.short()?;
        match r.token {
            Token::Am | Token::Pm => time = Some(half(&mut r, n)? * 60),
            _ => {
                day = number_first(&mut r, n)?;
                dated = true;
            }
        }
    }
    if time.is_some() && r.token == Token::Utc {
        utc = true;
        r.next()?;
    }
    let mut step = None;
    if !dated {
        if let Some(found) = named_day(&mut r)? {
            day = found;
            dated = true;
        }
    }
    if !dated && r.token == Token::Next {
        r.next()?;
        match r.token {
            Token::Weekday(n) => {
                day = Day::Weekday(n);
                r.next()?;
            }
            Token::Unit(unit) => {
                step = Some((1, unit));
                r.next()?;
            }
            _ => return r.fault(SYNTAX),
        }
        dated = true;
    } else if time.is_none() && !dated {
        return r.fault(SYNTAX);
    } else if let Token::Sign(sign @ ('+' | '-')) = r.token {
        r.next()?;
        let Token::Digits(count) = &r.token else {
            return r.fault(SYNTAX);
        };
        let count = number(count.as_bytes()).min(i64::from(u32::MAX) * 60);
        r.next()?;
        let Token::Unit(unit) = r.token else {
            return r.fault(SYNTAX);
        };
        r.next()?;
        step = Some((if sign == '-' { -count } else { count }, unit));
    }
    if r.token != Token::End {
        return r.fault(SYNTAX);
    }
    let universal = Zone::utc();
    let zone = if utc { &universal } else { zone };
    let wall = Wall::new(zone, now).ok_or(Fault::Far)?;
    let time = time.unwrap_or(wall.hour * 60 + wall.minute);
    let (mut year, mut month, mut date) = (wall.year, wall.month, wall.day);
    match day {
        Day::Any | Day::Today => (),
        Day::Tomorrow => date += 1,
        Day::Weekday(n) => date += (n - wall.weekday - 1).rem_euclid(7) + 1,
        Day::Named { year: named, month: m, day: d } => {
            year = named.unwrap_or(wall.year + i64::from((m, d) < (wall.month, wall.day)));
            (month, date) = (m, d);
        }
    }
    let mut seconds = 0;
    if let Some((count, unit)) = step {
        match unit {
            Unit::Minute => seconds = count * 60,
            Unit::Hour => seconds = count * 3600,
            Unit::Day => date += count,
            Unit::Week => date += count * 7,
            Unit::Month => month += count,
            Unit::Year => year += count,
        }
    }
    // The clock shows the present minute twice on one night of the year, so "now" is the
    // instant itself, and so is a step of hours from it.
    let minute = now - now.rem_euclid(60);
    let moment = |date| -> Result<i64> {
        if present && step.is_none_or(|(_, unit)| matches!(unit, Unit::Minute | Unit::Hour)) {
            return Ok(minute + seconds);
        }
        // Times that the clock skips are taken as if it had not gone on yet.
        let wall = days(year, month, date) * DAY + time * 60;
        coming(zone, wall, minute).map(|t| t + seconds).ok_or(Fault::Far)
    };
    let mut found = moment(date)?;
    let back = step.is_some_and(|(count, unit)| count < 0 && !matches!(unit, Unit::Minute | Unit::Hour));
    if !dated && !back && found <= now {
        found = moment(date + 1)?;
    }
    if found < minute {
        return Err(Fault::Past);
    }
    if found / 60 > LAST {
        return Err(Fault::Far);
    }
    Ok(found)
}
/// The time of a clock on the wall, counted as if it were UTC. When summer time ends, the clock
/// shows an hour twice: the first one counts until it has passed, and then the second one.
fn coming(zone: &Zone, wall: i64, now: i64) -> Option<i64> {
    let first = zone.told(wall, None, &mut 0).ok()?;
    if first >= now {
        return Some(first);
    }
    // With standard time's offset, the same clock is in the second hour, if there is one.
    let second = zone.told(wall, Some(false), &mut 0).ok().filter(|second| *second > first);
    let shows = |t: i64| {
        Wall::new(zone, t).map(|w| (days(w.year, w.month, w.day) * DAY + w.hour * 3600 + w.minute * 60).div_euclid(60))
    };
    Some(second.filter(|second| *second >= now && shows(*second) == Some(wall.div_euclid(60))).unwrap_or(first))
}
/// The hour with am or pm after it.
fn half(r: &mut Reader, hour: i64) -> Result<i64> {
    let (after, why) = match r.token {
        Token::Am => (0, "Hour too large for AM"),
        Token::Pm => (12, "Hour too large for PM"),
        _ => return Ok(hour),
    };
    if hour > 12 {
        return r.fault(why);
    }
    r.next()?;
    Ok(hour % 12 + after)
}
/// The day that starts with a number: DAY MONTH [YEAR] or M/D/Y.
fn number_first(r: &mut Reader, n: i64) -> Result<Day> {
    if r.token == Token::Sign('/') {
        let month = r.month(n)?;
        r.next()?;
        let day = r.day_digits()?;
        if r.token != Token::Sign('/') {
            return r.fault(SYNTAX);
        }
        r.next()?;
        let year = Some(r.year()?);
        return Ok(Day::Named { year, month, day });
    }
    let Token::Month(month) = r.token else {
        return r.fault(SYNTAX);
    };
    let day = r.day(n)?;
    r.next()?;
    let year = if r.is_year() { Some(r.year()?) } else { None };
    Ok(Day::Named { year, month, day })
}
fn named_day(r: &mut Reader) -> Result<Option<Day>> {
    let day = match r.token.clone() {
        Token::Today => Day::Today,
        Token::Tomorrow => Day::Tomorrow,
        Token::Weekday(n) => Day::Weekday(n),
        Token::Date([year, month, day]) => {
            let (month, day) = (r.month(month)?, r.day(day)?);
            Day::Named { year: Some(year), month, day }
        }
        // MMDDYY or MMDDYYYY.
        Token::Digits(text) if matches!(text.len(), 6 | 8) => {
            let part = |range: std::ops::Range<usize>| number(&text.as_bytes()[range]);
            let (month, day) = (r.month(part(0..2))?, r.day(part(2..4))?);
            let year = Some(century(part(4..text.len()), text.len() - 4));
            Day::Named { year, month, day }
        }
        Token::Digits(_) => {
            let n = r.short()?;
            return number_first(r, n).map(Some);
        }
        Token::Month(month) => {
            r.next()?;
            let day = r.day_digits()?;
            let comma = r.token == Token::Sign(',');
            if comma {
                r.next()?;
            }
            let year = if comma || r.is_year() { Some(r.year()?) } else { None };
            return Ok(Some(Day::Named { year, month, day }));
        }
        _ => return Ok(None),
    };
    r.next()?;
    Ok(Some(day))
}

/// The value of -t, `[[CC]YY]MMDDhhmm[.ss]`. A time that has passed is due at once.
pub fn digits_only(text: &str, now: i64, zone: &Zone) -> Result<i64> {
    let bad = || Fault::Digits(text.to_owned());
    let (main, seconds) = match text.split_once('.') {
        Some((main, seconds)) if seconds.len() == 2 => (main, seconds),
        Some(_) => return Err(bad()),
        None => (text, "00"),
    };
    if !main.bytes().chain(seconds.bytes()).all(|c| c.is_ascii_digit()) || !matches!(main.len(), 8 | 10 | 12) {
        return Err(bad());
    }
    let (year, rest) = main.split_at(main.len() - 8);
    let part = |at: usize| number(&rest.as_bytes()[at..at + 2]);
    let (month, day, hour, minute, seconds) = (part(0), part(2), part(4), part(6), number(seconds.as_bytes()));
    let year = match year.len() {
        0 => Wall::new(zone, now).ok_or_else(bad)?.year,
        // POSIX puts 69 in the last century here, touch(1).
        2 if year == "69" => 1969,
        n => century(number(year.as_bytes()), n),
    };
    let start = days(year, month - 1, 1);
    if !(1..=12).contains(&month)
        || day < 1
        || start + day > days(year, month, 1)
        || hour > 23
        || minute > 59
        || seconds > 59
    {
        return Err(bad());
    }
    let wall = (start + day - 1) * DAY + hour * 3600 + minute * 60 + seconds;
    let found = coming(zone, wall, now - now.rem_euclid(60)).ok_or_else(bad)?;
    if found / 60 > LAST {
        return Err(Fault::Far);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shown(zone: &Zone, found: Result<i64>) -> String {
        match found {
            Ok(t) => zone.format(Timestamp::new(t, 0).unwrap(), "%a %b %e %H:%M:%S %Y").unwrap(),
            Err(Fault::Text { why, last }) => format!("{why}. Last token seen: {last}"),
            Err(Fault::Past) => "past".into(),
            Err(e) => format!("{e:?}"),
        }
    }
    /// Each line has a clock, its zone, the words, and what Debian's at 3.2.5 answered.
    #[test]
    fn every_recorded_time() {
        let mut wrong = Vec::new();
        let mut count = 0;
        for line in include_str!("times.tsv").lines().filter(|line| !line.starts_with('#')) {
            let [clock, zone, words, expected] = line.split('\t').collect::<Vec<_>>()[..] else {
                panic!("{line}");
            };
            let zone = if zone == "UTC" { Zone::utc() } else { Zone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap() };
            let clock: Vec<i64> = clock.split(['-', ' ', ':']).map(|n| n.parse().unwrap()).collect();
            let wall = days(clock[0], clock[1] - 1, clock[2]) * DAY + clock[3] * 3600 + clock[4] * 60 + clock[5];
            let now = zone.told(wall, None, &mut 0).unwrap();
            let found = match words.strip_prefix("-t ") {
                Some(value) => digits_only(value, now, &zone),
                None => parse(words, now, &zone),
            };
            count += 1;
            let found = shown(&zone, found);
            if found != expected {
                wrong.push(format!("{line}\n    here: {found}"));
            }
        }
        assert!(count > 500);
        assert!(wrong.is_empty(), "{} of {count}:\n{}", wrong.len(), wrong.join("\n"));
    }
    #[test]
    fn the_clock_changes() {
        let zone = Zone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        // 2026-03-07 12:15, the day before the clock skips from 2:00 to 3:00.
        let now = 1_772_903_700;
        for (words, expected) in [
            ("2:30 tomorrow", "Sun Mar  8 03:30:00 2026"),
            ("2:30am Mar 8", "Sun Mar  8 03:30:00 2026"),
            ("16:00 + 10 hours", "Sun Mar  8 03:00:00 2026"),
            ("now + 24 hours", "Sun Mar  8 13:15:00 2026"),
            ("now + 1 day", "Sun Mar  8 12:15:00 2026"),
        ] {
            assert_eq!(shown(&zone, parse(words, now, &zone)), expected, "{words}");
        }
        // 2026-11-01 01:30, for the first time and for the second.
        for now in [1_793_511_000, 1_793_514_600] {
            assert_eq!(parse("now", now, &zone), Ok(now));
            assert_eq!(parse("now + 90 minutes", now, &zone), Ok(now + 5400));
        }
        // 01:10 of that night for the first time and for the second. The time that comes next
        // counts, and at 3.2.5 refuses those of the second hour.
        let (first, second) = (1_793_509_800, 1_793_513_400);
        for (now, words, expected) in [
            (first, "01:45", first + 2100),
            (first, "01:05", second - 300),
            (second, "01:45", second + 2100),
            (second, "1:45 today", second + 2100),
            (second, "1:45 Nov 1", second + 2100),
            (second, "01:05", second - 300 + DAY),
            (second, "2:30", second + 4800),
        ] {
            assert_eq!(parse(words, now, &zone), Ok(expected), "{words}");
        }
        assert_eq!(digits_only("11010145", second, &zone), Ok(second + 2100));
        assert_eq!(digits_only("11010105", second, &zone), Ok(first - 300));
        assert_eq!(parse("1:05 today", second, &zone), Err(Fault::Past));
    }
    #[test]
    fn days_that_have_passed() {
        // 2026-12-29 14:30:20 in UTC. Debian takes a step back for a day of the next year.
        let zone = Zone::utc();
        for words in ["10:00 - 1 day", "today - 1 day", "16:00 - 1 week"] {
            assert_eq!(parse(words, 1_798_554_620, &zone), Err(Fault::Past), "{words}");
        }
        assert_eq!(parse("now + 99999999999 days", 1_798_554_620, &zone), Err(Fault::Far));
        assert_eq!(parse("  ", 0, &zone), Err(Fault::Nothing));
        assert_eq!(digits_only("999912312359", 0, &zone), Ok(253_402_300_740));
    }
}
