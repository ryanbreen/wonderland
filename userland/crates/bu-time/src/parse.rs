use super::*;
use bu_nls::times;
use trace::{show_date, show_offset, show_wall, show_weekday, Trace};
use Error::Date as Bad;

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
fn number(s: &str) -> Result<i64> {
    if !digits(s) {
        return Err(Bad);
    }
    s.parse().map_err(|_| Error::Range)
}
fn year(s: &str) -> Result<i64> {
    let n = number(s)?;
    Ok(if s.len() != 2 {
        n
    } else if n < 69 {
        2000 + n
    } else {
        1900 + n
    })
}
fn fraction(s: &str, negative: bool) -> Result<i128> {
    if !digits(s) {
        return Err(Bad);
    }
    let n = s.len().min(9);
    Ok(i128::from(number(&s[..n])?) * 10i128.pow(9 - n as u32)
        + i128::from(negative && s[n..].bytes().any(|b| b != b'0')))
}
fn epoch(s: &str, trace: &mut Trace) -> Result<Timestamp> {
    // Measured: of several signs the last one counts, and blanks can stand around them.
    let number_at = s.find(|c: char| !matches!(c, '+' | '-') && !c.is_ascii_whitespace());
    let (signs, s) = s.split_at(number_at.unwrap_or(s.len()));
    let neg = signs.trim_ascii_end().ends_with('-');
    let (whole, part) = s.split_once(['.', ',']).unwrap_or((s, "0"));
    let n = i128::from(number(whole)?) * BILLION + fraction(part, neg)?;
    let time = Timestamp::from_nanos(if neg { -n } else { n })?;
    trace.say(|| {
        let seconds = if neg { -n } else { n }.div_euclid(BILLION);
        format!("parsed number of seconds part: number of seconds: {seconds}")
    });
    trace.say(|| "input timezone: '@timespec' - always UTC".into());
    Ok(time)
}
/// Dates are read in English in every locale.
fn named(s: &str, names: &[bu_nls::Text]) -> Option<i64> {
    let s = s.as_bytes();
    names
        .iter()
        .position(|name| name.eq_ignore_ascii_case(s) || name[..3].eq_ignore_ascii_case(s))
        .map(|i| i as i64)
}
fn month(s: &str) -> Option<i64> {
    if s == "sept" {
        Some(9)
    } else {
        named(s, &times::C.months).map(|m| m + 1)
    }
}
fn weekday_name(s: &str) -> Option<i64> {
    match s {
        "tues" => Some(2),
        "wednes" => Some(3),
        "thur" | "thurs" => Some(4),
        _ => named(s, &times::C.days),
    }
}
fn ordinal(s: &str) -> Option<i64> {
    Some(match s {
        "last" => -1,
        "this" => 0,
        "next" | "first" => 1,
        "third" => 3,
        "fourth" => 4,
        "fifth" => 5,
        "sixth" => 6,
        "seventh" => 7,
        "eighth" => 8,
        "ninth" => 9,
        "tenth" => 10,
        "eleventh" => 11,
        "twelfth" => 12,
        _ => return None,
    })
}
/// The minutes that a named zone is east of UTC, and whether it is daylight saving time.
fn named_zone(s: &str) -> Option<(i64, bool)> {
    let minutes = match s {
        "ut" | "utc" | "gmt" | "wet" => 0,
        "cet" | "met" | "mez" | "wat" => 60,
        "cat" | "eet" | "sast" => 120,
        "eat" | "msk" => 180,
        "ist" => 330,
        "sgt" => 480,
        "jst" | "kst" => 540,
        "gst" => 600,
        "nzst" => 720,
        "nst" => -210,
        "art" | "brt" => -180,
        "ast" | "clt" => -240,
        "est" => -300,
        "cst" => -360,
        "mst" => -420,
        "pst" => -480,
        "akst" => -540,
        "hast" | "hst" => -600,
        "sst" => -720,
        "bst" | "west" => return Some((60, true)),
        "cest" | "mest" | "mesz" => return Some((120, true)),
        "eest" => return Some((180, true)),
        "msd" => return Some((240, true)),
        "nzdt" => return Some((780, true)),
        "brst" => return Some((-120, true)),
        "ndt" => return Some((-150, true)),
        "adt" | "clst" => return Some((-180, true)),
        "edt" => return Some((-240, true)),
        "cdt" => return Some((-300, true)),
        "mdt" => return Some((-360, true)),
        "pdt" => return Some((-420, true)),
        "akdt" => return Some((-480, true)),
        "hadt" => return Some((-540, true)),
        _ => {
            // The letters of the armed forces. J is the local time.
            let &[letter] = s.as_bytes() else {
                return None;
            };
            60 * match letter {
                b'a'..=b'i' => i64::from(letter - b'a') + 1,
                b'k'..=b'm' => i64::from(letter - b'k') + 10,
                b'n'..=b'y' => -i64::from(letter - b'n') - 1,
                b'z' => 0,
                _ => return None,
            }
        }
    };
    Some((minutes, false))
}
/// The words of a date, and where each one ends. What no date can hold ends them as a
/// word that nothing takes.
fn tokenize(source: &str) -> (Vec<String>, Vec<usize>) {
    let mut s = source;
    let mut tokens = vec![];
    let mut ends = vec![];
    let failed = |mut tokens: Vec<String>, mut ends: Vec<usize>, rest: &str| {
        tokens.push("?".into());
        ends.push(source.len() - rest.len());
        (tokens, ends)
    };
    while let Some(c) = s.chars().next() {
        if c.is_ascii_whitespace() {
            s = &s[1..];
            continue;
        }
        if c == '(' {
            let mut depth = 1;
            s = &s[1..];
            while depth > 0 {
                let Some(ch) = s.chars().next() else {
                    return failed(tokens, ends, s);
                };
                s = &s[ch.len_utf8()..];
                match ch {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => (),
                }
            }
            continue;
        }
        // A sign belongs to the digits that follow it. Another one says nothing.
        if matches!(c, '+' | '-')
            && !s[1..]
                .trim_ascii_start()
                .starts_with(|c: char| c.is_ascii_digit())
        {
            s = &s[1..];
            continue;
        }
        // Digits around it make it a decimal point, as a comma can be too.
        let point = matches!(c, '.' | ',')
            && s[1..].starts_with(|c: char| c.is_ascii_digit())
            && source[..source.len() - s.len()].ends_with(|c: char| c.is_ascii_digit());
        if point {
            tokens.push(".".into());
            s = &s[1..];
            ends.push(source.len() - s.len());
            continue;
        }
        let n = if c.is_ascii_alphabetic() {
            s.bytes()
                .take_while(|b| b.is_ascii_alphabetic() || *b == b'.')
                .count()
        } else if c.is_ascii_digit() {
            s.bytes().take_while(u8::is_ascii_digit).count()
        } else if "+-:,/".contains(c) {
            1
        } else {
            return failed(tokens, ends, &s[c.len_utf8()..]);
        };
        let word = &s[..n];
        // A letter between digits may introduce an ISO time, but cannot
        // silently turn a numeric exponent into a military zone.
        if c.is_ascii_digit()
            && s.as_bytes()
                .get(n)
                .is_some_and(|c| c.eq_ignore_ascii_case(&b'e'))
            && s.as_bytes().get(n + 1).is_some_and(u8::is_ascii_digit)
        {
            return failed(tokens, ends, &s[n + 1..]);
        }
        tokens.push(if c.is_ascii_alphabetic() {
            word.replace('.', "").to_ascii_lowercase()
        } else {
            word.to_string()
        });
        s = &s[n..];
        ends.push(source.len() - s.len());
    }
    (tokens, ends)
}

#[derive(Default)]
struct Items {
    date: Option<(Option<i64>, i64, i64)>,
    /// The year as it was typed, when its two digits stand for four.
    short: Option<i64>,
    clock: Option<Clock>,
    weekday: Option<(i64, i64)>,
    /// Whether the weekday had "this" before it.
    this: bool,
    offset: Option<i64>,
    dst: Option<bool>,
    /// Whether the zone J, which is the local one, was there.
    local: bool,
    /// Years, months, days, hours, minutes, seconds, and nanoseconds to move by.
    moves: [i128; 7],
    relative: bool,
    /// How many of the dates, times, weekdays, and zones there were.
    seen: [usize; 4],
}
const DATES: usize = 0;
const TIMES: usize = 1;
const WEEKDAYS: usize = 2;
const ZONES: usize = 3;

/// A time of day as it was typed.
#[derive(Clone, Copy, Default)]
pub(super) struct Clock {
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub nano: i128,
    /// "am" or "pm", or nothing.
    pub half: &'static str,
}
impl Clock {
    /// The hour of the day, or none when there is no such hour.
    pub fn hour(&self) -> Option<i64> {
        match self.half {
            "" => (0..24).contains(&self.hour).then_some(self.hour),
            half if (1..=12).contains(&self.hour) => {
                Some(self.hour % 12 + if half == "pm" { 12 } else { 0 })
            }
            _ => None,
        }
    }
}
impl Items {
    /// Whether this is the first of its kind. Another one is wrong, and its value is not
    /// named when the steps are reported.
    fn first(&mut self, kind: usize) -> bool {
        self.seen[kind] += 1;
        self.seen[kind] == 1
    }
    fn year(&mut self, s: &str) -> Result<i64> {
        self.short = if s.len() == 2 { Some(number(s)?) } else { None };
        year(s)
    }
}
fn unit(s: &str) -> Option<&str> {
    let s = s.strip_suffix('s').unwrap_or(s);
    matches!(
        s,
        "year"
            | "month"
            | "fortnight"
            | "week"
            | "day"
            | "hour"
            | "minute"
            | "min"
            | "second"
            | "sec"
    )
    .then_some(s)
}
struct Input<'a> {
    words: &'a [String],
    trace: &'a mut Trace,
    this_year: i64,
}
impl<'a> Input<'a> {
    fn get(&self, i: usize) -> &'a str {
        self.words.get(i).map_or("", String::as_str)
    }
    fn pop(&mut self) -> Result<&'a str> {
        let (a, b) = self.words.split_first().ok_or(Bad)?;
        self.words = b;
        Ok(a)
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.get(0) == s {
            self.words = &self.words[1..];
            true
        } else {
            false
        }
    }
    fn num(&mut self) -> Result<i64> {
        number(self.pop()?)
    }
    fn decimal(&mut self, negative: bool) -> Result<i128> {
        if self.eat(".") {
            fraction(self.pop()?, negative)
        } else {
            Ok(0)
        }
    }
    fn zone_number(&mut self) -> Result<i64> {
        let sign = if self.eat("-") {
            -1
        } else if self.eat("+") {
            1
        } else {
            return Err(Bad);
        };
        let s = self.pop()?;
        let n = number(s)?;
        let (h, m) = match s.len() {
            1 | 2 => (n, if self.eat(":") { self.num()? } else { 0 }),
            3 | 4 => (n / 100, n % 100),
            _ => return Err(Bad),
        };
        if h > 24 || m > 59 || h == 24 && m != 0 {
            return Err(Bad);
        }
        Ok(sign * (h * 3600 + m * 60))
    }
    /// Whether a signed number is next that is no count of units.
    fn signed(&self) -> bool {
        matches!(self.get(0), "+" | "-")
            && digits(self.get(1))
            && self.get(2) != "."
            && unit(self.get(2)).is_none()
    }
    fn relative(&mut self, x: &mut Items) -> Result<bool> {
        let signed = matches!(self.get(0), "+" | "-");
        let mut i = usize::from(signed);
        let n = self.get(i);
        let numeric = digits(n);
        if numeric || ordinal(n).is_some() {
            i += 1
        } else if signed {
            return Ok(false);
        }
        let decimal = numeric && self.get(i) == "." && digits(self.get(i + 1));
        if decimal {
            i += 2
        }
        let Some(u) = unit(self.get(i)) else {
            return Ok(false);
        };
        let neg = self.eat("-");
        self.eat("+");
        let count = if numeric {
            self.num()?
        } else if let Some(k) = ordinal(n) {
            self.pop()?;
            k
        } else {
            1
        };
        let extra = if decimal {
            if !matches!(u, "second" | "sec") {
                return Err(Bad);
            }
            self.decimal(neg)?
        } else {
            0
        };
        self.pop()?;
        let ago = self.eat("ago");
        if !ago {
            self.eat("hence");
        }
        let sign = if ago { -1 } else { 1 };
        // A part of a second is counted up from the whole second below it.
        let value = (i128::from(count) * BILLION + extra) * if neg { -1 } else { 1 };
        let (value, extra) = (value.div_euclid(BILLION), value.rem_euclid(BILLION));
        let (at, each) = match u {
            "year" => (0, 1),
            "month" => (1, 1),
            "fortnight" => (2, 14),
            "week" => (2, 7),
            "day" => (2, 1),
            "hour" => (3, 1),
            "minute" | "min" => (4, 1),
            _ => (5, 1),
        };
        x.moves[at] += value * each * sign;
        x.moves[6] += extra * sign;
        x.relative = true;
        self.trace.relative(&x.moves);
        Ok(true)
    }
    fn time(&mut self, x: &mut Items, hour: i64, what: &str) -> Result<()> {
        let mut clock = Clock {
            hour,
            ..Clock::default()
        };
        let mut zone = None;
        // After a clock with minutes, a signed number is always an offset.
        let mut signed = self.signed();
        if self.eat(":") {
            clock.minute = self.num()?;
            if self.eat(":") {
                clock.second = self.num()?;
                clock.nano = self.decimal(false)?
            }
            signed = matches!(self.get(0), "+" | "-") && digits(self.get(1)) && self.get(2) != ".";
        }
        if self.eat("am") {
            clock.half = "am";
        } else if self.eat("pm") {
            clock.half = "pm";
        } else if signed && x.offset.is_none() && x.dst.is_none() {
            zone = Some(self.zone_number()?);
            x.offset = zone;
            x.first(ZONES);
        }
        let first = x.first(TIMES);
        let date = x.date.filter(|_| what == "datetime").map(|(y, m, d)| {
            let year = x.short.or(y).unwrap_or(self.this_year);
            (year, m, d)
        });
        self.trace.time(what, first, date, &clock, zone);
        x.clock = Some(clock);
        Ok(())
    }
    /// Take a date, and name it in the report.
    fn dated(&mut self, x: &mut Items, what: &str, date: (Option<i64>, i64, i64)) {
        let first = x.first(DATES);
        let shown = x.short.or(date.0).unwrap_or(self.this_year);
        self.trace
            .date(what, first.then_some((shown, date.1, date.2)));
        x.date = Some(date);
    }
    fn date(&mut self, x: &mut Items) -> Result<bool> {
        let a = self.get(0);
        if let Some(m) = month(a) {
            self.pop()?;
            // MONTH-DAY-YEAR has a year.
            let dashes = self.eat("-");
            let d = self.num()?;
            let y = if dashes {
                if !self.eat("-") {
                    return Err(Bad);
                }
                Some(x.year(self.pop()?)?)
            } else if self.eat(",") {
                Some(x.year(self.pop()?)?)
            } else {
                None
            };
            self.dated(x, "date", (y, m, d));
        } else if digits(a) {
            let n = number(a)?;
            let b = self.get(1);
            if b == "/" {
                self.pop()?;
                self.pop()?;
                let mid = self.num()?;
                let date = if self.eat("/") {
                    let last = self.pop()?;
                    self.trace.slashes(a);
                    if a.len() >= 4 {
                        (Some(n), mid, number(last)?)
                    } else {
                        (Some(x.year(last)?), n, mid)
                    }
                } else {
                    (None, n, mid)
                };
                self.dated(x, "date", date);
            } else if b == "-" && digits(self.get(2)) && self.get(3) == "-" && digits(self.get(4)) {
                let date = (Some(x.year(a)?), number(self.get(2))?, number(self.get(4))?);
                self.words = &self.words[5..];
                self.dated(x, "date", date);
            } else if let Some(m) = month(self.get(1 + usize::from(b == "-"))) {
                self.pop()?;
                self.eat("-");
                self.pop()?;
                let y = if self.eat("+") {
                    Some(self.num()?)
                } else if self.eat("-") || digits(self.get(0)) {
                    Some(x.year(self.pop()?)?)
                } else {
                    None
                };
                self.dated(x, "date", (y, m, n));
            } else {
                return Ok(false);
            }
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn items(&mut self, z: &Zone, now: i64) -> Result<Items> {
        let mut x = Items::default();
        while !self.words.is_empty() {
            if self.relative(&mut x)? {
                continue;
            }
            let a = self.get(0);
            if matches!(a, "today" | "now" | "tomorrow" | "yesterday") {
                self.pop()?;
                x.relative = true;
                x.moves[2] += match a {
                    "tomorrow" => 1,
                    "yesterday" => -1,
                    _ => 0,
                };
                self.trace.relative(&x.moves);
                continue;
            }
            let prefix = ordinal(a).is_some() || digits(a);
            if let Some(w) = weekday_name(self.get(usize::from(prefix))) {
                let nth = if prefix {
                    self.pop()?;
                    if digits(a) {
                        number(a)?
                    } else {
                        ordinal(a).unwrap()
                    }
                } else {
                    0
                };
                self.pop()?;
                self.eat(",");
                let first = x.first(WEEKDAYS);
                x.this = a == "this";
                self.trace.weekday(first.then_some((w, nth)), x.this);
                x.weekday = Some((w, nth));
                continue;
            }
            if self.date(&mut x)? {
                continue;
            }
            if a == "t" && x.date.is_some() && digits(self.get(1)) && self.get(1).len() <= 2 {
                self.pop()?;
                let hour = self.num()?;
                if self.get(0) != ":" && !self.signed() {
                    return Err(Bad);
                }
                self.time(&mut x, hour, "datetime")?;
                continue;
            }
            // After a date it starts the time, and is no zone.
            if a == "t" && x.date.is_some() && x.clock.is_none() {
                return Err(Bad);
            }
            self.pop()?;
            if a == "j" {
                x.local = true;
                x.first(ZONES);
                self.trace.say(|| "parsed J part: ".into());
                continue;
            }
            if digits(a) {
                let n = number(a)?;
                if matches!(self.get(0), ":" | "am" | "pm") {
                    self.time(&mut x, n, "time")?
                } else if let Some((y @ None, _, _)) =
                    (x.date.as_mut()).filter(|_| !x.relative && (x.clock.is_some() || a.len() > 2))
                {
                    // Only before the first relative item can a year follow its date.
                    *y = Some(year(a)?);
                    x.short = (a.len() == 2).then_some(n);
                    self.trace.say(|| format!("parsed number part: year: {n}"));
                } else if a.len() > 4 {
                    let date = (Some(x.year(&a[..a.len() - 4])?), n / 100 % 100, n % 100);
                    self.dated(&mut x, "number", date);
                } else if a.len() <= 2 {
                    self.time(&mut x, n, if self.signed() { "time" } else { "number" })?
                } else if self.signed() {
                    // An offset may follow an hour, and not an hour with minutes. This is an
                    // hour that no day has.
                    self.time(&mut x, n, "time")?
                } else {
                    let clock = Clock {
                        hour: n / 100,
                        minute: n % 100,
                        ..Clock::default()
                    };
                    let first = x.first(TIMES);
                    self.trace.time("number", first, None, &clock, None);
                    x.clock = Some(clock);
                }
                continue;
            }
            let utc = matches!(a, "utc" | "ut" | "gmt" | "z");
            if let Some(dst) = z.abbreviation(a, now).filter(|_| !utc) {
                let dst = dst || self.eat("dst");
                let first = x.first(ZONES) || x.dst.is_none();
                self.trace.local_zone(first.then_some(dst));
                x.dst = Some(dst);
                continue;
            }
            let Some((minutes, summer)) = named_zone(a) else {
                if ordinal(a).is_none() {
                    self.trace.unknown(a);
                }
                return Err(Bad);
            };
            let mut offset = minutes * 60;
            if !summer && self.eat("dst") {
                offset += 3600;
            } else if !summer && self.signed() {
                offset += self.zone_number()?;
            }
            let first = x.offset.is_none();
            x.first(ZONES);
            self.trace.zone(first.then_some(offset));
            x.offset = Some(offset);
        }
        Ok(x)
    }
}

impl Items {
    fn resolve(self, z: &Zone, now: Timestamp, trace: &mut Trace) -> Result<Timestamp> {
        let suffix = self.offset.map(show_offset);
        let source = std::mem::take(&mut trace.source);
        trace.say(|| match &suffix {
            Some(zone) => format!("input timezone: parsed date/time string ({zone})"),
            None => {
                let dst = if self.dst == Some(true) { ", dst" } else { "" };
                format!("input timezone: {source}{dst}")
            }
        });
        let suffix = suffix.map_or_else(String::new, |zone| format!(" TZ={zone}"));
        for (n, what) in self.seen.iter().zip(["date", "time", "days", "time-zone"]) {
            if *n > 1 {
                trace.say(|| format!("error: seen multiple {what} parts"));
            }
        }
        if self.seen.iter().any(|n| *n > 1) {
            return Err(Bad);
        }
        let base = now.sec + z.at(now.sec).east;
        let today = base.div_euclid(DAY);
        let (cy, cm, cd) = civil(today);
        let (year, m, d) = self.date.unwrap_or((None, cm, cd));
        let y = year.unwrap_or(cy);
        if let Some(short) = self.short {
            trace.say(|| format!("warning: adjusting year value {short} to {y}"));
        }
        if y > LAST_YEAR {
            trace.say(|| format!("error: out-of-range year {y}"));
        }
        if y > LAST_YEAR || m > i32::MAX.into() || d > i32::MAX.into() {
            trace.say(|| "error: year, month, or day overflow".into());
            return Err(Bad);
        }
        let keep = self.date.is_none() && self.weekday.is_none() && self.relative;
        let current = base.rem_euclid(DAY);
        let clock = self.clock.unwrap_or(if keep {
            Clock {
                hour: current / 3600,
                minute: current / 60 % 60,
                second: current % 60,
                nano: now.nano.into(),
                half: "",
            }
        } else {
            Clock::default()
        });
        let Some(hour) = clock.hour() else {
            trace.say(|| format!("error: invalid hour {}{}", clock.hour, clock.half));
            return Err(Bad);
        };
        let within = clock.minute <= 59 && clock.second <= 59;
        // The original holds these in 32 bits and shows what is left of a longer number. It
        // takes one that comes out below 60, which is refused here.
        let clock = Clock {
            minute: (clock.minute as i32).into(),
            second: (clock.second as i32).into(),
            ..clock
        };
        let time = hour * 3600 + clock.minute * 60 + clock.second;
        trace.say(|| {
            let shown = format!("{hour:02}:{:02}:{:02}", clock.minute, clock.second);
            match self.clock {
                Some(_) => format!("using specified time as starting value: '{shown}'"),
                None if keep => format!("using current time as starting value: '{shown}'"),
                None => format!("warning: using midnight as starting time: {shown}"),
            }
        });
        let real = (1..=12).contains(&m) && (1..=length(y, m)).contains(&d) && within;
        if !real {
            let year = y + (m - 1).div_euclid(12);
            let day = days(year, (m - 1).rem_euclid(12) + 1, 1) + d - 1;
            trace.invalid(((y, m, d), &clock), day * DAY + time, false);
            return Err(Bad);
        }
        let mut day = days(y, m, d);
        match self.weekday {
            Some(found) if self.date.is_some() => {
                let name = show_weekday(found, self.this);
                trace
                    .say(|| format!("warning: day ({name}) ignored when explicit dates are given"));
            }
            Some((w, n)) => {
                if n > 100_000_000 {
                    return Err(Error::Range);
                }
                let delta = (w - weekday(day)).rem_euclid(7);
                let weeks = if n > 0 && delta != 0 { n - 1 } else { n };
                day += delta + weeks * 7;
                trace.say(|| {
                    let start = show_wall(day * DAY + time);
                    format!(
                        "new start date: '{}' is '{start}'",
                        show_weekday((w, n), self.this)
                    )
                });
            }
            None if self.date.is_none() => trace.say(|| {
                let date = show_date((y, m, d));
                format!("using current date as starting value: '{date}'")
            }),
            None => (),
        }
        let wall = day * DAY + time;
        let moved = keep && self.clock.is_none();
        let initial = if let Some(off) = self.offset {
            wall - off
        } else if moved && self.dst.is_none() {
            now.sec
        } else {
            match z.local(wall, self.dst, 0) {
                Ok(t) => t,
                Err(e) => {
                    if let Ok(t) = z.shifted(wall, 0) {
                        // One that daylight saving time was asked for stands an hour off.
                        let east = z.at(t).east;
                        let near = z.told(wall, self.dst, &mut { east }).unwrap_or(t);
                        let normal = near + z.at(near).east;
                        trace.invalid(((y, m, d), &clock), normal, true);
                    }
                    return Err(e);
                }
            }
        };
        trace.say(|| format!("starting date/time: '{}{suffix}'", show_wall(wall)));
        let [years, months, more_days, hours, minutes, seconds, nanos] = self.moves;
        let mut sec = initial;
        if [years, months, more_days] != [0; 3] {
            if (years, months) != (0, 0) && civil(day).2 != 15 {
                trace.say(|| {
                    "warning: when adding relative months/years, it is recommended to specify \
                     the 15th of the months"
                        .into()
                });
            }
            if more_days != 0 && hour != 12 {
                trace.say(|| {
                    "warning: when adding relative days, it is recommended to specify noon".into()
                });
            }
            let (y, m, d) = civil(day);
            let month = i128::from(y * 12 + m - 1) + years * 12 + months;
            if month.abs() > 13_000_000_000 || (more_days + i128::from(d)).abs() > i32::MAX.into() {
                return Err(Error::Range);
            }
            let month = month as i64;
            let (new_year, new_month) = (month.div_euclid(12), month.rem_euclid(12) + 1);
            let new_day = days(new_year, new_month, d) + more_days as i64;
            let target = new_day * DAY + time;
            // A time that is only moved from now stays daylight saving time, or standard
            // time, also past a clock change, as in the original.
            let mut east = z.at(initial).east;
            let mut local = || match moved {
                true => z.told(target, Some(z.at(now.sec).dst), &mut east),
                false => z.shifted(target, east),
            };
            // What the clock shows then. The original looks a target in another zone up in
            // the local one on its way there, which moves a clock time that is skipped there.
            let shown;
            sec = if self.dst.is_some() {
                shown = local().map_or(target, |t| t + z.at(t).east);
                target - (wall - initial)
            } else if self.offset.is_some() {
                let local = local()?;
                shown = local + z.at(local).east;
                shown - (wall - initial)
            } else {
                let local = local()?;
                shown = local + z.at(local).east;
                local
            };
            trace.say(|| {
                format!(
                    "after date adjustment ({years:+} years, {months:+} months, {more_days:+} days),"
                )
            });
            trace.say(|| format!("    new date/time = '{}{suffix}'", show_wall(shown)));
            if (moved || self.dst.is_some()) && z.at(sec).dst != z.at(initial).dst {
                trace.say(|| "warning: daylight saving time changed after date adjustment".into());
            }
            let normal = civil(shown.div_euclid(DAY));
            if more_days == 0 && (new_month != normal.1 || d != normal.2) {
                trace.say(|| "warning: month/year adjustment resulted in shifted dates:".into());
                trace.say(|| format!("     adjusted Y M D: {new_year:04} {new_month:02} {d:02}"));
                trace.say(|| {
                    let (y, m, d) = normal;
                    format!("   normalized Y M D: {y:04} {m:02} {d:02}")
                });
            }
            trace.say(|| format!("'{}{suffix}' = {sec} epoch-seconds", show_wall(shown)));
        } else {
            trace.say(|| format!("'{}{suffix}' = {sec} epoch-seconds", show_wall(wall)));
        }
        let elapsed = (hours * 3600 + minutes * 60 + seconds) * BILLION + nanos;
        let end = Timestamp::from_nanos(i128::from(sec) * BILLION + clock.nano + elapsed)?;
        if [hours, minutes, seconds, nanos] != [0; 4] {
            trace.say(|| {
                format!(
                    "after time adjustment ({hours:+} hours, {minutes:+} minutes, \
                     {seconds:+} seconds, {nanos:+} ns),"
                )
            });
            trace.say(|| format!("    new time = {} epoch-seconds", end.sec));
            if self.offset.is_none() && z.at(sec).dst != z.at(end.sec).dst {
                trace.say(|| "warning: daylight saving time changed after time adjustment".into());
            }
        }
        Ok(end)
    }
}
impl Zone {
    /// Parse the fixed-width calendar syntax for touch -t (year first)
    /// or a date clock-setting operand (year last). Reuse the free-form
    /// parser's year pivot, range checks and zone transition handling.
    pub fn parse_numeric(
        &self,
        input: &str,
        now: Timestamp,
        year_first: bool,
    ) -> Result<Timestamp> {
        let (fields, seconds) = input.split_once('.').unwrap_or((input, "00"));
        if !matches!(fields.len(), 8 | 10 | 12)
            || seconds.len() != 2
            || !digits(fields)
            || !digits(seconds)
        {
            return Err(Bad);
        }
        let (year, date) = if year_first {
            fields.split_at(fields.len() - 8)
        } else {
            let (date, year) = fields.split_at(8);
            (year, date)
        };
        let current;
        let year = if year.is_empty() {
            current = self.format(now, "%Y")?;
            &current
        } else {
            year
        };
        self.parse(
            &format!(
                "{year}-{}-{} {}:{}:{seconds}",
                &date[..2],
                &date[2..4],
                &date[4..6],
                &date[6..]
            ),
            now,
        )
    }

    /// Parse a GNU date input relative to a caller-supplied instant.
    /// A leading TZ="..." changes only the interpretation of this input.
    pub fn parse(&self, input: &str, now: Timestamp) -> Result<Timestamp> {
        self.parse_traced(input, now, &mut Trace::default())
    }

    /// Parse a date, and keep the steps for a caller that shows them.
    pub fn parse_traced(
        &self,
        input: &str,
        now: Timestamp,
        trace: &mut Trace,
    ) -> Result<Timestamp> {
        let s = input.trim();
        let override_zone;
        let (zone, s) = if let Some(rest) = s.strip_prefix("TZ=\"") {
            let (mut name, mut body) = (String::new(), rest.chars());
            loop {
                match body.next().ok_or(Bad)? {
                    '"' => break,
                    '\\' => name.push(body.next().filter(|c| matches!(c, '"' | '\\')).ok_or(Bad)?),
                    c => name.push(c),
                }
            }
            trace.source = format!("TZ=\"{name}\" in date string");
            trace.zone = Some(name.clone());
            // Use the same UTC fallback as the TZ environment setting.
            override_zone = Self::load(Some(&name)).unwrap_or_else(|_| Self::utc());
            (&override_zone, body.as_str().trim())
        } else {
            (self, s)
        };
        // Signs in front of the mark say nothing.
        let signs = |c: char| matches!(c, '+' | '-') || c.is_ascii_whitespace();
        if let Some(s) = s.trim_start_matches(signs).strip_prefix('@') {
            return epoch(s, trace);
        }
        let (words, ends) = tokenize(s);
        let mut input = Input {
            words: &words,
            trace,
            this_year: civil((now.sec + zone.at(now.sec).east).div_euclid(DAY)).0,
        };
        let items = match input.items(zone, now.sec) {
            // Nothing at all is the midnight that a number 0 is.
            Ok(items) if words.is_empty() => {
                let clock = Clock::default();
                trace.time("number", true, None, &clock, None);
                Items {
                    clock: Some(clock),
                    ..items
                }
            }
            Ok(items) => items,
            Err(e) => {
                let taken = words.len() - input.words.len();
                let rest = taken.checked_sub(1).map_or(s, |i| &s[ends[i]..]);
                trace.stopped(rest);
                return Err(e);
            }
        };
        items.resolve(zone, now, trace)
    }
}
