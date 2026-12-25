use super::*;
use bu_nls::times;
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
fn epoch(s: &str) -> Result<Timestamp> {
    // Measured: of several signs the last one counts, and blanks can stand around them.
    let number_at = s.find(|c: char| !matches!(c, '+' | '-') && !c.is_ascii_whitespace());
    let (signs, s) = s.split_at(number_at.unwrap_or(s.len()));
    let neg = signs.trim_ascii_end().ends_with('-');
    let (whole, part) = s.split_once(['.', ',']).unwrap_or((s, "0"));
    let n = i128::from(number(whole)?) * BILLION + fraction(part, neg)?;
    Timestamp::from_nanos(if neg { -n } else { n })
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
fn tokenize(source: &str) -> Result<Vec<String>> {
    let mut s = source;
    let mut tokens = vec![];
    while let Some(c) = s.chars().next() {
        if c.is_ascii_whitespace() {
            s = &s[1..];
            continue;
        }
        if c == '(' {
            let mut depth = 1;
            s = &s[1..];
            while depth > 0 {
                let ch = s.chars().next().ok_or(Bad)?;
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
            return Err(Bad);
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
            return Err(Bad);
        }
        tokens.push(if c.is_ascii_alphabetic() {
            word.replace('.', "").to_ascii_lowercase()
        } else {
            word.to_string()
        });
        s = &s[n..]
    }
    Ok(tokens)
}

#[derive(Default)]
struct Items {
    date: Option<(Option<i64>, i64, i64)>,
    clock: Option<(i64, i128)>,
    weekday: Option<(i64, i64)>,
    offset: Option<i64>,
    dst: Option<bool>,
    /// Whether the zone J, which is the local one, was there.
    local: bool,
    months: i128,
    days: i128,
    elapsed: i128,
    relative: bool,
}
fn once<T>(field: &mut Option<T>, value: T) -> Result<()> {
    if field.replace(value).is_some() {
        Err(Bad)
    } else {
        Ok(())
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
struct Input<'a>(&'a [String]);
impl<'a> Input<'a> {
    fn get(&self, i: usize) -> &'a str {
        self.0.get(i).map_or("", String::as_str)
    }
    fn pop(&mut self) -> Result<&'a str> {
        let (a, b) = self.0.split_first().ok_or(Bad)?;
        self.0 = b;
        Ok(a)
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.get(0) == s {
            self.0 = &self.0[1..];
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
        let sign = if neg ^ ago { -1 } else { 1 };
        let value = i128::from(count) * sign;
        match u {
            "year" => x.months += value * 12,
            "month" => x.months += value,
            "fortnight" => x.days += value * 14,
            "week" => x.days += value * 7,
            "day" => x.days += value,
            "hour" => x.elapsed += value * 3600 * BILLION,
            "minute" | "min" => x.elapsed += value * 60 * BILLION,
            _ => x.elapsed += value * BILLION + extra * sign,
        }
        x.relative = true;
        Ok(true)
    }
    fn time(&mut self, x: &mut Items, hour: i64) -> Result<()> {
        let mut h = hour;
        let mut min = 0;
        let mut sec = 0;
        let mut ns = 0;
        // After a clock with minutes, a signed number is always an offset.
        let mut signed = self.signed();
        if self.eat(":") {
            min = self.num()?;
            if self.eat(":") {
                sec = self.num()?;
                ns = self.decimal(false)?
            }
            signed = matches!(self.get(0), "+" | "-") && digits(self.get(1)) && self.get(2) != ".";
        }
        if matches!(self.get(0), "am" | "pm") {
            if !(1..=12).contains(&h) {
                return Err(Bad);
            }
            h = h % 12 + if self.pop()? == "pm" { 12 } else { 0 };
        } else if signed && x.offset.is_none() && x.dst.is_none() {
            x.offset = Some(self.zone_number()?);
        }
        if h > 23 || min > 59 || sec > 59 {
            return Err(Bad);
        }
        once(&mut x.clock, (h * 3600 + min * 60 + sec, ns))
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
                Some(year(self.pop()?)?)
            } else if self.eat(",") {
                Some(year(self.pop()?)?)
            } else {
                None
            };
            once(&mut x.date, (y, m, d))?;
        } else if digits(a) {
            let n = number(a)?;
            let b = self.get(1);
            if b == "/" {
                self.pop()?;
                self.pop()?;
                let mid = self.num()?;
                let date = if self.eat("/") {
                    let last = self.pop()?;
                    if a.len() >= 4 {
                        (Some(n), mid, number(last)?)
                    } else {
                        (Some(year(last)?), n, mid)
                    }
                } else {
                    (None, n, mid)
                };
                once(&mut x.date, date)?;
            } else if b == "-" && digits(self.get(2)) && self.get(3) == "-" && digits(self.get(4)) {
                let date = (Some(year(a)?), number(self.get(2))?, number(self.get(4))?);
                self.0 = &self.0[5..];
                once(&mut x.date, date)?;
            } else if let Some(m) = month(self.get(1 + usize::from(b == "-"))) {
                self.pop()?;
                self.eat("-");
                self.pop()?;
                let y = if self.eat("+") {
                    Some(self.num()?)
                } else if self.eat("-") || digits(self.get(0)) {
                    Some(year(self.pop()?)?)
                } else {
                    None
                };
                once(&mut x.date, (y, m, n))?;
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
        while !self.0.is_empty() {
            if self.relative(&mut x)? {
                continue;
            }
            let a = self.get(0);
            if matches!(a, "today" | "now" | "tomorrow" | "yesterday") {
                self.pop()?;
                x.relative = true;
                x.days += match a {
                    "tomorrow" => 1,
                    "yesterday" => -1,
                    _ => 0,
                };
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
                once(&mut x.weekday, (w, nth))?;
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
                self.time(&mut x, hour)?;
                continue;
            }
            // After a date it starts the time, and is no zone.
            if a == "t" && x.date.is_some() && x.clock.is_none() {
                return Err(Bad);
            }
            self.pop()?;
            if a == "j" && !x.local {
                x.local = true;
                continue;
            }
            if digits(a) {
                let n = number(a)?;
                if matches!(self.get(0), ":" | "am" | "pm") {
                    self.time(&mut x, n)?
                } else if let Some((y @ None, _, _)) =
                    (x.date.as_mut()).filter(|_| !x.relative && (x.clock.is_some() || a.len() > 2))
                {
                    // Only before the first relative item can a year follow its date.
                    *y = Some(year(a)?)
                } else if a.len() > 4 {
                    once(
                        &mut x.date,
                        (Some(year(&a[..a.len() - 4])?), n / 100 % 100, n % 100),
                    )?
                } else if a.len() <= 2 {
                    self.time(&mut x, n)?
                } else {
                    // An offset may follow an hour, and not an hour with minutes.
                    if n / 100 > 23 || n % 100 > 59 || self.signed() {
                        return Err(Bad);
                    }
                    once(&mut x.clock, (n / 100 * 3600 + n % 100 * 60, 0))?
                }
                continue;
            }
            let utc = matches!(a, "utc" | "ut" | "gmt" | "z");
            if let Some(dst) = z.abbreviation(a, now).filter(|_| !utc) {
                once(&mut x.dst, dst || self.eat("dst"))?;
                continue;
            }
            let (minutes, summer) = named_zone(a).ok_or(Bad)?;
            let mut offset = minutes * 60;
            if !summer && self.eat("dst") {
                offset += 3600;
            } else if !summer && self.signed() {
                offset += self.zone_number()?;
            }
            once(&mut x.offset, offset)?
        }
        let zones = [x.dst.is_some(), x.offset.is_some(), x.local];
        if zones.into_iter().filter(|there| *there).count() > 1 {
            return Err(Bad);
        }
        Ok(x)
    }
}

impl Items {
    fn resolve(self, z: &Zone, now: Timestamp) -> Result<Timestamp> {
        let base = now.sec + z.at(now.sec).east;
        let today = base.div_euclid(DAY);
        let (cy, cm, cd) = civil(today);
        let (year, m, d) = self.date.unwrap_or((None, cm, cd));
        let y = year.unwrap_or(cy);
        if y > LAST_YEAR || !(1..=12).contains(&m) || !(1..=length(y, m)).contains(&d) {
            return Err(Bad);
        }
        let mut day = days(y, m, d);
        if let Some((w, n)) = self.weekday.filter(|_| self.date.is_none()) {
            if n > 100_000_000 {
                return Err(Error::Range);
            }
            let delta = (w - weekday(day)).rem_euclid(7);
            let weeks = if n > 0 && delta != 0 { n - 1 } else { n };
            day += delta + weeks * 7;
        }
        let keep = self.date.is_none() && self.weekday.is_none() && self.relative;
        let (clock, nano) = self.clock.unwrap_or(if keep {
            (base.rem_euclid(DAY), i128::from(now.nano))
        } else {
            (0, 0)
        });
        let wall = day * DAY + clock;
        let moved = keep && self.clock.is_none();
        let initial = if let Some(off) = self.offset {
            wall - off
        } else if moved && self.dst.is_none() {
            now.sec
        } else {
            z.local(wall, self.dst, 0)?
        };
        let sec = if self.months == 0 && self.days == 0 {
            initial
        } else {
            let (y, m, d) = civil(day);
            let month = i128::from(y * 12 + m - 1) + self.months;
            if month.abs() > 13_000_000_000 || (self.days + i128::from(d)).abs() > i32::MAX.into() {
                return Err(Error::Range);
            }
            let month = month as i64;
            let new_day =
                days(month.div_euclid(12), month.rem_euclid(12) + 1, d) + self.days as i64;
            let target = new_day * DAY + clock;
            // A time that is only moved from now stays daylight saving time, or standard
            // time, also past a clock change, as in the original.
            let mut east = z.at(initial).east;
            let mut local = || match moved {
                true => z.told(target, Some(z.at(now.sec).dst), &mut east),
                false => z.shifted(target, east),
            };
            if self.dst.is_some() {
                target - (wall - initial)
            } else if self.offset.is_some() {
                // Preserve the explicit zone's resolved offset across the shift. The
                // original looks up the target in the local zone on its way there, which
                // moves a clock time that the local zone skips.
                let local = local()?;
                local + z.at(local).east - (wall - initial)
            } else {
                local()?
            }
        };
        Timestamp::from_nanos(i128::from(sec) * BILLION + nano + self.elapsed)
    }
}
/// Calendar fields before validation, for diagnostics on rejected dates.
pub struct CalendarInput {
    pub date: (i64, i64, i64),
    pub clock: Option<i64>,
}

impl CalendarInput {
    /// Carry excess months and days into the following year or month.
    pub fn normalized(&self) -> Option<(i64, i64, i64)> {
        let (year, month, day) = self.date;
        if year > LAST_YEAR || month > i32::MAX as i64 || day > i32::MAX as i64 {
            return None;
        }
        let y = year + (month - 1).div_euclid(12);
        Some(civil(days(y, (month - 1).rem_euclid(12) + 1, day)))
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
        self.parse_with_calendar(input, now, |_| {})
    }

    /// Report explicit calendar fields even when resolution fails.
    pub fn parse_with_calendar(
        &self,
        input: &str,
        now: Timestamp,
        report: impl FnOnce(CalendarInput),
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
            // Use the same UTC fallback as the TZ environment setting.
            override_zone = Self::load(Some(&name)).unwrap_or_else(|_| Self::utc());
            (&override_zone, body.as_str().trim())
        } else {
            (self, s)
        };
        if let Some(s) = s.strip_prefix('@') {
            return epoch(s);
        }
        let words = tokenize(s)?;
        let items = Input(&words).items(zone, now.sec)?;
        if let Some((Some(y), m, d)) = items.date {
            report(CalendarInput {
                date: (y, m, d),
                clock: items.clock.map(|c| c.0),
            });
        }
        items.resolve(zone, now)
    }
}
