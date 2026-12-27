use super::*;
use std::path::Path;
use Error::Zone as Bad;

const ZONES: &str = "/usr/share/zoneinfo";

#[derive(Debug, Clone)]
pub(super) struct Offset {
    pub name: String,
    pub east: i64,
    pub dst: bool,
}
#[derive(Debug, Clone)]
struct Rule {
    day: DateRule,
    time: i64,
}
#[derive(Debug, Clone)]
enum DateRule {
    Julian(i64),
    Ordinal(i64),
    Month(i64, i64, i64),
}
#[derive(Debug, Clone)]
struct Recurring {
    standard: usize,
    summer: Option<(Rule, Rule)>,
}
/// Parsed once and reusable across a listing.
#[derive(Debug, Clone)]
pub struct Zone {
    types: Vec<Offset>,
    transitions: Vec<(i64, usize)>,
    future: Option<Recurring>,
}
impl Rule {
    fn transition(&self, y: i64, before: i64) -> i64 {
        let d = match self.day {
            DateRule::Julian(n) => jan(y) + n - 1 + i64::from(leap(y) && n >= 60),
            DateRule::Ordinal(n) => jan(y) + n,
            DateRule::Month(m, w, k) => {
                let first = days(y, m, 1);
                let mut i = (k - weekday(first)).rem_euclid(7) + 7 * (w - 1);
                if i >= length(y, m) {
                    i -= 7
                }
                first + i
            }
        };
        d * DAY + self.time - before
    }
}

/// The rest of a zone's rules, and whether they may hold mistakes.
struct Cursor<'a>(&'a str, bool);
impl Cursor<'_> {
    fn eat(&mut self, s: &str) -> bool {
        if let Some(rest) = self.0.strip_prefix(s) {
            self.0 = rest;
            true
        } else {
            false
        }
    }
    fn num(&mut self, min: i64, max: i64) -> Result<i64> {
        let n = self.0.bytes().take_while(u8::is_ascii_digit).count();
        let val = self.0[..n].parse().map_err(|_| Bad)?;
        self.0 = &self.0[n..];
        if self.1 {
            Ok(i64::clamp(val, min, max))
        } else if (min..=max).contains(&val) {
            Ok(val)
        } else {
            Err(Bad)
        }
    }
    fn time(&mut self, max: i64) -> Result<i64> {
        let sign = if self.eat("-") {
            -1
        } else {
            self.eat("+");
            1
        };
        let mut n = self.num(0, max)? * 3600;
        if self.eat(":") {
            n += 60 * self.num(0, 59)?;
            if self.eat(":") {
                n += self.num(0, 59)?
            }
        }
        Ok(sign * n)
    }
    /// zic(8) writes the footer of a TZif file from any abbreviation, so there
    /// a name can be shorter and hold more characters than POSIX has in TZ.
    fn name(&mut self, footer: bool) -> Result<String> {
        let quoted = self.eat("<");
        let n = self
            .0
            .bytes()
            .take_while(|c| {
                c.is_ascii_alphabetic()
                    || quoted && (c.is_ascii_digit() || matches!(c, b'+' | b'-'))
                    || quoted && footer && *c != b'>'
            })
            .count();
        let name = &self.0[..n];
        self.0 = &self.0[n..];
        if n < if footer { 1 } else { 3 } || quoted && !self.eat(">") {
            return Err(Bad);
        }
        Ok(name.into())
    }
    fn rule(&mut self) -> Result<Rule> {
        if !self.eat(",") {
            return Err(Bad);
        }
        let day = if self.eat("M") {
            let m = self.num(1, 12)?;
            if !self.eat(".") {
                return Err(Bad);
            }
            let w = self.num(1, 5)?;
            if !self.eat(".") {
                return Err(Bad);
            }
            DateRule::Month(m, w, self.num(0, 6)?)
        } else if self.eat("J") {
            DateRule::Julian(self.num(1, 365)?)
        } else {
            DateRule::Ordinal(self.num(0, 365)?)
        };
        Ok(Rule {
            day,
            time: if self.eat("/") { self.time(167)? } else { 7200 },
        })
    }
}
impl Zone {
    pub fn utc() -> Self {
        Self::fixed("UTC", 0)
    }
    pub(super) fn fixed(name: &str, east: i64) -> Self {
        Self {
            types: vec![Offset {
                name: name.into(),
                east,
                dst: false,
            }],
            transitions: vec![],
            future: None,
        }
    }
    /// None uses localtime if installed. Empty TZ explicitly requests UTC, which has the
    /// name of the zone file that the C library reads for it. What TZ holds is never an
    /// error: a name without a file gives UTC under the letters that it starts with.
    pub fn load(tz: Option<&str>) -> Result<Self> {
        let Some(name) = tz else {
            return match std::fs::read("/etc/localtime") {
                Ok(bytes) => Self::tzif(&bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::utc()),
                _ => Err(Bad),
            };
        };
        let name = name.strip_prefix(':').unwrap_or(name);
        match name {
            "" if tz == Some("") => return Ok(Self::fixed("Universal", 0)),
            "" | "UTC" | "UTC0" => return Ok(Self::utc()),
            _ => (),
        }
        if name.split('/').all(|p| !matches!(p, "" | "." | "..")) && !name.contains(',') {
            if let Ok(bytes) = std::fs::read(Path::new(ZONES).join(name)) {
                return Self::tzif(&bytes);
            }
        }
        Ok(Self::lenient(name))
    }
    /// Read as much of a TZ value as has a meaning, as the C library does.
    fn lenient(spec: &str) -> Self {
        let mut c = Cursor(spec, true);
        let Ok(name) = c.name(false) else {
            return Self::fixed("", 0);
        };
        let Ok(west) = c.time(24) else {
            return Self::fixed(&name, 0);
        };
        let zone = Self::fixed(&name, -west);
        let Ok(name) = c.name(false) else {
            return zone;
        };
        let east = c.time(24).map_or(3600 - west, |west| -west);
        if matches!(c.0, "" | ",") {
            let rules = std::fs::read(Path::new(ZONES).join("posixrules"));
            if let Some(rules) = rules.ok().and_then(|bytes| Self::tzif(&bytes).ok()) {
                return zone
                    .with_summer(name, east, Self::american())
                    .changing_as(&rules);
            }
        }
        let rules = c.rule().and_then(|start| Ok((start, c.rule()?)));
        zone.with_summer(name, east, rules.unwrap_or_else(|_| Self::american()))
    }
    /// tzset(3): a zone that names a summer time and no rule takes the rules of the file
    /// posixrules, which is New York's. Its changes are at the same time of day here.
    fn changing_as(mut self, rules: &Self) -> Self {
        let mut last = 0;
        let mut before = rules.types[0].east;
        for &(t, kind) in &rules.transitions {
            let (east, next) = (rules.types[kind].east, usize::from(rules.types[kind].dst));
            if next != last {
                self.transitions
                    .push((t + before - self.types[last].east, next));
            }
            (before, last) = (east, next);
        }
        let summer = rules.future.as_ref().and_then(|f| f.summer.clone());
        self.future = rules.future.as_ref().map(|_| Recurring {
            standard: 0,
            summer,
        });
        self
    }
    /// The rules that hold where a zone names a summer time, and there is no such file.
    fn american() -> (Rule, Rule) {
        let sunday = |month, week| Rule {
            day: DateRule::Month(month, week, 0),
            time: 7200,
        };
        (sunday(3, 2), sunday(11, 1))
    }
    fn with_summer(mut self, name: String, east: i64, rules: (Rule, Rule)) -> Self {
        self.types.push(Offset {
            name,
            east,
            dst: true,
        });
        self.future = Some(Recurring {
            standard: 0,
            summer: Some(rules),
        });
        self
    }
    /// POSIX offsets count westward. Store seconds east internally.
    pub fn posix(spec: &str) -> Result<Self> {
        Self::rules(spec, false)
    }
    fn rules(spec: &str, footer: bool) -> Result<Self> {
        let mut c = Cursor(spec, false);
        let name = c.name(footer)?;
        let east = if c.0.is_empty() { 0 } else { -c.time(24)? };
        let zone = Self::fixed(&name, east);
        if c.0.is_empty() {
            return Ok(zone);
        }
        let name = c.name(footer)?;
        let east = if c.0.is_empty() || c.0.starts_with(',') {
            east + 3600
        } else {
            -c.time(24)?
        };
        let rules = if c.0.is_empty() {
            Self::american()
        } else {
            (c.rule()?, c.rule()?)
        };
        if !c.0.is_empty() {
            return Err(Bad);
        }
        Ok(zone.with_summer(name, east, rules))
    }
    pub(super) fn at(&self, t: i64) -> &Offset {
        let n = self.transitions.partition_point(|&(time, _)| time <= t);
        if let Some(f) = &self.future {
            if self.transitions.last().is_none_or(|&(last, _)| t > last) {
                let a = &self.types[f.standard];
                if let Some((start, end)) = &f.summer {
                    let b = &self.types[f.standard + 1];
                    if t < 0 && self.transitions.is_empty() {
                        // A rule in TZ begins with 1970. Before that, the C library
                        // stays at what the first year starts with.
                        let southern = end.transition(1970, 0) < start.transition(1970, 0);
                        return if southern { b } else { a };
                    }
                    let y = civil(t.div_euclid(DAY)).0;
                    // Look across year boundaries for southern summers and signed rule times.
                    for year in y - 1..=y + 1 {
                        let lo = start.transition(year, a.east);
                        let mut hi = end.transition(year, b.east);
                        if hi < lo {
                            hi = end.transition(year + 1, b.east)
                        }
                        if (lo..hi).contains(&t) {
                            return b;
                        }
                    }
                }
                return a;
            }
        }
        &self.types[if n == 0 { 0 } else { self.transitions[n - 1].1 }]
    }
    /// The instant of a wall clock. A gap has none. A fold has two, and the one whose
    /// offset is nearest to `near` holds, as in the C library: a first look starts
    /// from UTC, and a date that moves starts from the offset that it had.
    pub(super) fn local(&self, wall: i64, dst: Option<bool>, near: i64) -> Result<i64> {
        self.types
            .iter()
            .filter_map(|o| {
                let t = wall - o.east;
                let actual = self.at(t);
                (actual.east == o.east && dst.is_none_or(|d| d == actual.dst)).then_some(t)
            })
            .min_by_key(|t| (wall - t - near).abs())
            .ok_or(Error::Date)
    }
    pub(super) fn shifted(&self, wall: i64, near: i64) -> Result<i64> {
        self.local(wall, None, near).or_else(|_| {
            // In a gap, applying the pre-transition offset lands after the
            // jump and applying the new offset lands before it.
            for before in &self.types {
                let t = wall - before.east;
                let after = self.at(t);
                if after.east > before.east && self.at(wall - after.east).east == before.east {
                    return Ok(t);
                }
            }
            Err(Error::Date)
        })
    }
    /// The time of a wall clock, counted in seconds as if the zone were UTC,
    /// where the caller may say whether it is in daylight saving time. If it is
    /// not, it is told in the nearest offset of that kind. `near` chooses between two
    /// times that a clock shows twice, and keeps the offset for the next call.
    pub fn told(&self, wall: i64, dst: Option<bool>, near: &mut i64) -> Result<i64> {
        let told = self.local(wall, dst, *near).or_else(|_| {
            let t = self.shifted(wall, 0)?;
            // A year has both kinds, unless the zone stopped changing.
            let weeks = (0..520).flat_map(|week| [t - week * 7 * DAY, t + week * 7 * DAY]);
            let offset = dst.and_then(|dst| weeks.map(|t| self.at(t)).find(|o| o.dst == dst));
            Ok(offset.map_or(t, |o| wall - o.east))
        })?;
        *near = wall - told;
        Ok(told)
    }
    /// The midnight that starts the local day `days` after the one `t` is in.
    /// A day whose midnight a transition skips starts where the clock resumes, and
    /// one that has two midnights starts at the first.
    pub fn midnight(&self, t: Timestamp, days: i64) -> Result<Timestamp> {
        let day = (t.seconds() + self.at(t.seconds()).east).div_euclid(DAY) + days;
        Timestamp::new(self.shifted(day * DAY, DAY)?, 0)
    }
    pub(super) fn abbreviation(&self, s: &str, now: i64) -> Option<bool> {
        // Only the current and upcoming seasonal names are local. Older
        // TZif types must not shadow the parser's fixed zone names.
        let end = now + 366 * DAY;
        let first = self.transitions.partition_point(|&(t, _)| t <= now);
        let upcoming = self.transitions[first..]
            .iter()
            .take_while(|&&(t, _)| t <= end)
            .map(|&(_, i)| &self.types[i]);
        let recurring = self
            .future
            .iter()
            .filter(|_| self.transitions.last().is_none_or(|&(last, _)| last < end));
        std::iter::once(self.at(now))
            .chain(upcoming)
            .chain(recurring.flat_map(|f| &self.types[f.standard..]))
            .find(|o| o.name.eq_ignore_ascii_case(s))
            .map(|o| o.dst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_without_a_rule_changes_as_another_does() {
        let mut rules = Zone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        // 2000-04-02 07:00 and 2000-10-29 06:00 in UTC, and one change of name alone.
        rules.types.push(rules.types[1].clone());
        rules.transitions = vec![(954658800, 1), (960000000, 2), (972799200, 0)];
        let zone = |east| {
            Zone::fixed("CET", east).with_summer("CEST".into(), east + 3600, Zone::american())
        };
        let paris = zone(3600).changing_as(&rules);
        assert_eq!(paris.transitions, [(954637200, 1), (972777600, 0)]);
        let summer = |t| paris.at(t).dst;
        assert!([954637199, 972777600].map(summer) == [false, false]);
        // 2040-07-01, by the rule that goes on from the last change.
        assert!(summer(2224771200) && !summer(2240000000));
    }

    #[test]
    fn a_rule_begins_with_1970() {
        for (rule, before) in [
            ("EST5EDT,M3.2.0,M11.1.0", false),
            ("NZST-12NZDT,M9.5.0,M4.1.0/3", true),
        ] {
            let zone = Zone::posix(rule).unwrap();
            // 1960-01-01, 1960-07-01, and 1969-12-31 at noon.
            for t in [-315576000, -299851200, -43200] {
                assert_eq!(zone.at(t).dst, before, "{rule} {t}");
            }
            assert_ne!(zone.at(15_552_000).dst, before);
        }
    }
}

/// TZif (tzfile(5)). Unix time excludes leap seconds.
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(n).ok_or(Bad)?;
        self.0 = rest;
        Ok(part)
    }
    fn int(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn header(&mut self) -> Result<(u8, [usize; 6])> {
        let h = self.take(20)?;
        if &h[..4] != b"TZif" || !matches!(h[4], 0 | b'2'..=b'4') {
            return Err(Bad);
        }
        let mut counts = [0; 6];
        for n in &mut counts {
            *n = self.int()?.try_into().map_err(|_| Bad)?
        }
        Ok((h[4], counts))
    }
}
impl Zone {
    pub fn tzif(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader(bytes);
        let (version, mut counts) = r.header()?;
        let wide = version != 0;
        if wide {
            let [ut, std, leaps, times, kinds, names] = counts;
            r.take(ut + std + 8 * leaps + 5 * times + 6 * kinds + names)?;
            let (v, c) = r.header()?;
            if v != version {
                return Err(Bad);
            }
            counts = c;
        }
        let [ut, std, leaps, times, kinds, names] = counts;
        if !(1..=256).contains(&kinds) || leaps != 0 {
            return Err(Bad);
        }
        let mut transitions = Vec::new();
        for _ in 0..times {
            let t = if wide {
                i64::from_be_bytes(r.take(8)?.try_into().unwrap())
            } else {
                r.int()?.into()
            };
            if transitions.last().is_some_and(|&(prev, _)| t <= prev) {
                return Err(Bad);
            }
            transitions.push((t, 0))
        }
        for (_, index) in &mut transitions {
            *index = r.take(1)?[0] as usize;
            if *index >= kinds {
                return Err(Bad);
            }
        }
        let mut records = Reader(r.take(6 * kinds)?);
        let table = r.take(names)?;
        let mut types = Vec::new();
        for _ in 0..kinds {
            let east = records.int()?.into();
            let flags = records.take(2)?;
            let tail = table.get(flags[1] as usize..).ok_or(Bad)?;
            let end = tail.iter().position(|&b| b == 0).ok_or(Bad)?;
            let name = std::str::from_utf8(&tail[..end])
                .map_err(|_| Bad)?
                .to_string();
            types.push(Offset {
                east,
                name,
                dst: flags[0] != 0,
            })
        }
        r.take(std + ut)?;
        let mut future = None;
        if wide {
            let footer = std::str::from_utf8(r.0)
                .map_err(|_| Bad)?
                .strip_prefix('\n')
                .and_then(|s| s.strip_suffix('\n'))
                .ok_or(Bad)?;
            if !footer.is_empty() {
                let z = Self::rules(footer, true)?;
                future = Some(Recurring {
                    standard: types.len(),
                    summer: z.future.and_then(|f| f.summer),
                });
                types.extend(z.types);
            }
        }
        Ok(Self {
            types,
            transitions,
            future,
        })
    }
}
