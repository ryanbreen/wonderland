use super::*;
use bu_nls::times;
use std::borrow::Cow;
use std::iter;

/// File listing formats, in old/recent order.
#[derive(Debug, Clone, Copy)]
pub struct TimeStyle<'a> {
    old: &'a [u8],
    recent: &'a [u8],
}
impl<'a> TimeStyle<'a> {
    pub fn resolve(option: Option<&'a [u8]>, env: Option<&'a [u8]>) -> Result<Self> {
        Self::parse(option.or(env).unwrap_or(b"locale"))
    }
    pub fn parse(s: &'a [u8]) -> Result<Self> {
        let s = s.strip_prefix(b"posix-").unwrap_or(s);
        let (old, recent): (&[u8], &[u8]) = match s {
            b"full-iso" => (b"%F %T.%N %z", b"%F %T.%N %z"),
            b"long-iso" => (b"%F %R", b"%F %R"),
            b"iso" => (b"%F ", b"%m-%d %R"),
            b"locale" => (b"%b %e  %Y", b"%b %e %R"),
            _ => {
                let fmt = s.strip_prefix(b"+").ok_or(Error::Style)?;
                match fmt.iter().position(|&b| b == b'\n') {
                    Some(at) => (&fmt[..at], &fmt[at + 1..]),
                    None => (fmt, fmt),
                }
            }
        };
        if recent.contains(&b'\n') {
            return Err(Error::Style);
        }
        Ok(Self { old, recent })
    }
    /// The format for this time: files of the last half a year have another.
    pub fn choose(&self, t: Timestamp, now: Timestamp) -> &'a [u8] {
        let age = now.nanos() - t.nanos();
        let recent = (0..15_778_476 * BILLION).contains(&age);
        if recent {
            self.recent
        } else {
            self.old
        }
    }
    pub fn format(&self, z: &Zone, t: Timestamp, now: Timestamp, times: &Times) -> Result<Vec<u8>> {
        z.format_in(t, self.choose(t, now), times)
    }
}

fn offset(east: i64, colons: usize) -> String {
    let n = east.abs();
    let (h, m, s) = (n / 3600, n / 60 % 60, n % 60);
    let sign = if east < 0 { '-' } else { '+' };
    match colons {
        0 => format!("{sign}{h:02}{m:02}"),
        3 if m == 0 && s == 0 => format!("{sign}{h:02}"),
        1 => format!("{sign}{h:02}:{m:02}"),
        3 if s == 0 => format!("{sign}{h:02}:{m:02}"),
        _ => format!("{sign}{h:02}:{m:02}:{s:02}"),
    }
}
fn iso(day: i64) -> (i64, i64) {
    let thursday = day + 3 - (weekday(day) + 6) % 7;
    let year = civil(thursday).0;
    (year, (thursday - jan(year)) / 7 + 1)
}

/// The conversions of the C library, or those of GNU date, which has more.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Library,
    Date,
}

/// A time on the calendar and the clock of a zone, and the words for it.
struct Moment<'a> {
    zone: &'a zone::Offset,
    time: Timestamp,
    day: i64,
    date: (i64, i64, i64),
    /// Hours, minutes, and seconds.
    clock: (i64, i64, i64),
    times: &'a Times,
    kind: Kind,
    /// The formats of the locale that this one is a part of, as bits.
    within: u8,
}
/// The bit of a conversion that stands for a format of the locale, or none.
/// Within its own format one stays as it is, or a date would have no end.
fn format_bit(c: u8, is_era: bool) -> u8 {
    match (c, is_era) {
        (b'c', false) => 1,
        (b'x', false) => 1 << 1,
        (b'X', false) => 1 << 2,
        (b'r', _) => 1 << 3,
        (b'c', true) => 1 << 4,
        (b'x', true) => 1 << 5,
        (b'X', true) => 1 << 6,
        (b'Y', true) => 1 << 7,
        _ => 0,
    }
}

/// What stands between the percent sign and the letter.
#[derive(Clone, Copy, Default)]
struct Options {
    pad: Option<u8>,
    upper: bool,
    swap: bool,
    width: Option<usize>,
    /// E for the forms of an era, and O for the digits of the locale.
    modifier: Option<u8>,
    colons: usize,
    /// Whether a number has no more digits than it needs.
    is_bare: bool,
    /// Whether there is nothing there.
    is_plain: bool,
}

/// What a conversion gives, before its width counts.
enum Field<'a> {
    /// A number, how many digits it has at least, and what fills it.
    Number(i64, usize, u8),
    Text(Cow<'a, [u8]>),
    /// The format that it stands for.
    Format(&'a [u8]),
    Unknown,
}
use Field::{Format, Number};

impl<'a> Moment<'a> {
    /// Whether the C library writes this one, also for GNU date.
    fn asks_library(&self, c: u8, o: &Options) -> bool {
        self.kind == Kind::Library
            || b"cxXr".contains(&c)
            || match o.modifier {
                None => false,
                Some(b'E') => !b"squ".contains(&c),
                Some(_) if self.date.0 < 0 => !b"sqCG".contains(&c),
                Some(_) => !b"sq".contains(&c),
            }
    }

    fn field(&self, c: u8, o: &Options) -> Field<'a> {
        let is_date = self.kind == Kind::Date;
        // Only some conversions have another form in a locale.
        let takes = match o.modifier {
            None => true,
            Some(b'E') => !b"aAbBhdDeFgGHIjklmMNSUVwW".contains(&c),
            Some(_) => !b"aAcDFqxXY".contains(&c),
        };
        let is_era = o.modifier == Some(b'E');
        let is_open = self.within & format_bit(c, is_era) != 0;
        let takes = takes && !is_open && (o.colons == 0 || c == b'z' && o.colons <= 3);
        if !takes {
            return Field::Unknown;
        }
        let times = self.times;
        let (y, m, d) = self.date;
        let (h, min, s) = self.clock;
        let (day, w) = (self.day, weekday(self.day));
        let month = m as usize - 1;
        let alone = o.modifier == Some(b'O');
        let number = |n, digits| Number(n, digits, b'0');
        let name = |name: &'a [u8]| Field::Text(Cow::Borrowed(name));
        let half = &times.halves[usize::from(h >= 12)][..];
        let form = |era: &'a [u8], format: &'a [u8]| {
            Format(if is_era && !era.is_empty() {
                era
            } else {
                format
            })
        };
        // They count the years before 0 differently.
        let is_library = self.asks_library(c, o);
        let short = |year: i64| match is_library {
            true => year.rem_euclid(100),
            false => (year % 100).abs(),
        };
        let era = if is_era { times.era(self.date) } else { None };
        match c {
            b'%' if self.kind == Kind::Library || o.is_plain => name(b"%"),
            b'n' => name(b"\n"),
            b't' => name(b"\t"),
            b'a' => name(&times.short_days[w as usize]),
            b'A' => name(&times.days[w as usize]),
            b'b' | b'h' if alone => name(&times.short_months_alone[month]),
            b'b' | b'h' => name(&times.short_months[month]),
            b'B' if alone => name(&times.months_alone[month]),
            b'B' => name(&times.months[month]),
            b'c' => form(&times.era_date_and_time, &times.date_and_time),
            b'x' => form(&times.era_date, &times.date),
            b'X' => form(&times.era_time, &times.time),
            b'r' => Format(&times.short_time),
            b'D' if is_date => {
                let mut text = format!("{m:02}/{d:02}/").into_bytes();
                let plain = Options {
                    pad: o.pad,
                    ..Options::default()
                };
                self.number(&mut text, short(y), 2, b'0', &plain, false);
                Field::Text(text.into())
            }
            b'D' => Format(b"%m/%d/%y"),
            b'F' => Format(b"%Y-%m-%d"),
            b'R' => Format(b"%H:%M"),
            b'T' => Format(b"%H:%M:%S"),
            b'C' => match era {
                Some(era) => name(&era.name),
                None if is_library => number(y.div_euclid(100), 1),
                None if (-99..0).contains(&y) => name(b"-0"),
                None => number(y / 100, 2),
            },
            b'y' => match era {
                Some(era) => number(era.year(y), 2),
                None => number(short(y), 2),
            },
            b'Y' => match era {
                Some(era) => Format(&era.format),
                None => number(y, if is_library { 1 } else { 4 }),
            },
            b'd' => number(d, 2),
            b'e' => Number(d, 2, b' '),
            b'g' => number(short(iso(day).0), 2),
            b'G' => number(iso(day).0, 4),
            b'H' => number(h, 2),
            b'k' => Number(h, 2, b' '),
            b'I' => number((h + 11) % 12 + 1, 2),
            b'l' => Number((h + 11) % 12 + 1, 2, b' '),
            b'j' => number(day - jan(y) + 1, 3),
            b'm' => number(m, 2),
            b'M' => number(min, 2),
            b'p' => name(half),
            b'P' => Field::Text(half.to_ascii_lowercase().into()),
            b'q' if is_date => number((m + 2) / 3, 1),
            b's' => number(self.time.sec, 1),
            b'S' => number(s, 2),
            b'u' => number((w + 6) % 7 + 1, 1),
            b'U' => number((day - jan(y) + 7 - w) / 7, 2),
            b'V' => number(iso(day).1, 2),
            b'w' => number(w, 1),
            b'W' => number((day - jan(y) + 7 - (w + 6) % 7) / 7, 2),
            b'Z' => name(self.zone.name.as_bytes()),
            _ => Field::Unknown,
        }
    }

    /// The date of ISO 8601, whose width is that of its year and the rest.
    fn iso_date(&self, o: &Options) -> Vec<u8> {
        let (y, m, d) = self.date;
        let mut out = Vec::new();
        let width = o.width.unwrap_or(0);
        let year = Options {
            // A year with more digits than four has a sign.
            pad: o.pad.or(o.width.is_none().then_some(b'+')),
            width: (width > 6 || o.pad.is_some()).then_some(width.saturating_sub(6).max(1)),
            ..Options::default()
        };
        self.number(&mut out, y, 4, b'0', &year, true);
        out.extend(format!("-{m:02}-{d:02}").as_bytes());
        out
    }

    fn nanoseconds(&self, o: &Options, literal: &[u8]) -> String {
        let n = o.width.filter(|&n| n != 0).unwrap_or(9);
        let mut v = format!("{:09}", self.time.nano);
        v.truncate(n);
        // %-N alone has as many digits as the clock.
        if o.pad == Some(b'_') || (o.pad == Some(b'-') && literal != b"%-N") {
            v.truncate(v.trim_end_matches('0').len().max(1));
        }
        if o.pad != Some(b'-') {
            let fill = if o.pad == Some(b'_') { ' ' } else { '0' };
            v.extend(iter::repeat_n(fill, n.saturating_sub(v.len())));
        }
        v
    }

    /// The offset from UTC, as a sign and digits.
    fn offset(&self, out: &mut Vec<u8>, o: &Options) {
        let is_date = self.kind == Kind::Date;
        let east = self.zone.east;
        let clock = east.abs() / 60;
        let digits = self
            .times
            .digits
            .get((clock / 60 * 100 + clock % 60) as usize);
        let mut text = offset(east, o.colons);
        let natural = text.len();
        match (o.modifier, digits) {
            (Some(b'O'), Some(digits)) => {
                let sign = text.as_bytes()[0];
                return pad(out, &[&[sign], &digits[..]].concat(), o, b' ');
            }
            (Some(b'O'), None) if is_date => return pad(out, text.as_bytes(), o, b' '),
            _ => {}
        }
        if matches!(o.pad, Some(b'-' | b'_')) || o.width.is_some() {
            let tail = &text[1..];
            let hours = tail.split(':').next().unwrap_or("");
            let zeros = hours.len() - hours.trim_start_matches('0').len();
            let skip = hours.len().saturating_sub(1).min(zeros);
            text.replace_range(1..1 + skip, "");
        }
        let width = o.width.unwrap_or(natural);
        fill(out, text.as_bytes(), o.pad, b'0', width);
    }

    fn number(
        &self,
        out: &mut Vec<u8>,
        n: i64,
        digits: usize,
        default: u8,
        o: &Options,
        is_year: bool,
    ) {
        let mut text = n.to_string();
        let width = match o.width {
            None => digits,
            Some(width) if self.kind == Kind::Library && !o.is_bare => width.max(digits),
            Some(width) => width,
        };
        if o.pad == Some(b'+') && is_year && n >= 0 && (width > digits || text.len() > digits) {
            text.insert(0, '+');
        }
        fill(out, text.as_bytes(), o.pad, default, width);
    }

    /// Write one conversion, whose whole text is `literal`.
    fn convert(&self, out: &mut Vec<u8>, c: u8, o: &Options, literal: &[u8]) -> Result<()> {
        let is_date = self.kind == Kind::Date;
        if is_date && c == b'N' && o.colons == 0 && o.modifier != Some(b'E') {
            out.extend(self.nanoseconds(o, literal).as_bytes());
            return Ok(());
        }
        if c == b'z' && o.colons <= 3 && (o.colons == 0 || o.modifier != Some(b'O')) {
            self.offset(out, o);
            return Ok(());
        }
        if is_date && c == b'F' && o.modifier.is_none() && o.colons == 0 {
            pad(out, &self.iso_date(o), o, b' ');
            return Ok(());
        }
        let mut text = match self.field(c, o) {
            Number(n, digits, default) => {
                let is_year = b"YGCyg".contains(&c);
                let index = usize::try_from(n).ok();
                let digit = index.and_then(|n| self.times.digits.get(n));
                match (o.modifier, digit) {
                    (Some(b'O'), Some(digit)) => Cow::Borrowed(&digit[..]),
                    _ if self.kind == Kind::Date && self.asks_library(c, o) => {
                        let mut text = Vec::new();
                        let plain = Options::default();
                        self.number(&mut text, n, digits, default, &plain, false);
                        Cow::Owned(text)
                    }
                    _ => {
                        self.number(out, n, digits, default, o, is_year);
                        return Ok(());
                    }
                }
            }
            Field::Text(text) => text,
            Format(format) => {
                let kind = match self.asks_library(c, o) {
                    true => Kind::Library,
                    false => self.kind,
                };
                let moment = Moment {
                    kind,
                    within: self.within | format_bit(c, o.modifier == Some(b'E')),
                    ..*self
                };
                if o.width.is_none() {
                    return moment.write(out, format, o.upper);
                }
                let mut text = Vec::new();
                moment.write(&mut text, format, o.upper)?;
                Cow::Owned(text)
            }
            Field::Unknown => {
                let mut text = literal.to_vec();
                if o.upper || o.swap && b"bh".contains(&c) {
                    text.make_ascii_uppercase();
                }
                pad(out, &text, o, b' ');
                return Ok(());
            }
        };
        if o.upper && c != b'P' || o.swap && b"aAbBh".contains(&c) {
            text.to_mut().make_ascii_uppercase();
        }
        if o.swap && matches!(c, b'Z' | b'p') {
            text.to_mut().make_ascii_lowercase();
        }
        pad(out, &text, o, b' ');
        Ok(())
    }

    fn write(&self, out: &mut Vec<u8>, format: &[u8], upper: bool) -> Result<()> {
        let mut rest = format;
        while let Some(at) = rest.iter().position(|&b| b == b'%') {
            out.extend(&rest[..at]);
            let start = &rest[at..];
            let (o, letter) = self.options(&start[1..], upper)?;
            let len = start.len() - letter.len();
            let Some((&c, after)) = letter.split_first() else {
                // The end came before the letter.
                pad(out, start, &o, b' ');
                return Ok(());
            };
            if self.kind == Kind::Date && c == b'%' && !o.is_plain {
                // Measured: a percent sign there starts the next conversion.
                pad(out, &start[..len], &o, b' ');
                rest = letter;
                continue;
            }
            self.convert(out, c, &o, &start[..len + 1])?;
            rest = after;
        }
        out.extend(rest);
        Ok(())
    }

    /// Read what comes before the letter, and give the letter and the rest.
    fn options<'f>(&self, mut rest: &'f [u8], upper: bool) -> Result<(Options, &'f [u8])> {
        let is_date = self.kind == Kind::Date;
        let length = rest.len();
        let mut o = Options {
            upper,
            ..Options::default()
        };
        while let Some((&flag, after)) = rest.split_first() {
            match flag {
                b'_' | b'-' | b'0' => o.pad = Some(flag),
                b'+' if is_date => o.pad = Some(flag),
                b'^' => o.upper = true,
                b'#' => o.swap = true,
                _ => break,
            }
            rest = after;
        }
        while let Some((digit @ b'0'..=b'9', after)) = rest.split_first() {
            let width = o.width.unwrap_or(0) * 10 + usize::from(digit - b'0');
            if width > 1_048_576 {
                return Err(Error::Width);
            }
            o.width = Some(width);
            rest = after;
        }
        if let Some((&modifier @ (b'E' | b'O'), after)) = rest.split_first() {
            o.modifier = Some(modifier);
            rest = after;
        }
        while let Some(after) = rest.strip_prefix(b":").filter(|_| is_date) {
            o.colons += 1;
            rest = after;
        }
        o.is_plain = rest.len() == length;
        // A width counts for the C library, also after a minus.
        if !is_date && o.pad == Some(b'-') && o.width.is_some() {
            o.pad = Some(b'_');
            o.is_bare = true;
        }
        Ok((o, rest))
    }
}

/// Write a text at the end of a field.
fn pad(out: &mut Vec<u8>, text: &[u8], o: &Options, default: u8) {
    if let Some(fill) = filling(o.pad, default) {
        let width = o.width.unwrap_or(0);
        out.extend(iter::repeat_n(fill, width.saturating_sub(text.len())));
    }
    out.extend(text);
}

/// Write a number, with zeros after the sign or spaces before it.
fn fill(out: &mut Vec<u8>, number: &[u8], pad: Option<u8>, default: u8, width: usize) {
    let missing = width.saturating_sub(number.len());
    let (sign, digits) = number.split_at(usize::from(
        number.starts_with(b"-") || number.starts_with(b"+"),
    ));
    match filling(pad, default) {
        Some(b'0') => {
            out.extend(sign);
            out.extend(iter::repeat_n(b'0', missing));
            out.extend(digits);
        }
        Some(fill) => {
            out.extend(iter::repeat_n(fill, missing));
            out.extend(number);
        }
        None => out.extend(number),
    }
}

fn filling(pad: Option<u8>, default: u8) -> Option<u8> {
    match pad {
        Some(b'-') => None,
        Some(b'_') => Some(b' '),
        Some(b'0' | b'+') => Some(b'0'),
        _ => Some(default),
    }
}

impl Zone {
    /// strftime with the extensions of GNU date, in the words of the C
    /// locale. Unknown conversions stay as they are.
    pub fn format(&self, t: Timestamp, format: &str) -> Result<String> {
        let text = self.write(t, format.as_bytes(), &times::C, Kind::Date)?;
        // The names of zones, and all else that is added, are UTF-8.
        String::from_utf8(text).map_err(|_| Error::Date)
    }

    /// The same, in the words of a locale.
    pub fn format_in(&self, t: Timestamp, format: &[u8], times: &Times) -> Result<Vec<u8>> {
        self.write(t, format, times, Kind::Date)
    }

    /// strftime(3) as the C library has it, in the words of a locale.
    pub fn strftime(&self, t: Timestamp, format: &[u8], times: &Times) -> Result<Vec<u8>> {
        self.write(t, format, times, Kind::Library)
    }

    fn write(&self, t: Timestamp, format: &[u8], times: &Times, kind: Kind) -> Result<Vec<u8>> {
        let zone = self.at(t.sec);
        let wall = t.sec + zone.east;
        let day = wall.div_euclid(DAY);
        let moment = Moment {
            zone,
            time: t,
            day,
            date: civil(day),
            clock: (
                wall.div_euclid(3600).rem_euclid(24),
                wall.div_euclid(60).rem_euclid(60),
                wall.rem_euclid(60),
            ),
            times,
            kind,
            within: 0,
        };
        // Room for most dates, which would grow in several steps otherwise.
        let mut out = Vec::with_capacity(32);
        moment.write(&mut out, format, false)?;
        Ok(out)
    }
}
#[test]
fn nanosecond_padding() {
    let zone = Zone::utc();
    let render = |ns| {
        zone.format(
            Timestamp::new(1, ns).unwrap(),
            "%s%-N|%_N|%-3N|%_3N|%-9N|%N",
        )
        .unwrap()
    };
    assert_eq!(render(0), "1000000000|0        |0|0  |0|000000000");
    assert_eq!(
        render(120_000_000),
        "1120000000|12       |12|12 |12|120000000"
    );
    assert_eq!(
        render(123_456_789),
        "1123456789|123456789|123|123|123456789|123456789"
    );
}

#[test]
fn a_format_of_the_locale_ends() {
    let times = Times {
        date_and_time: (&b"%x and %X"[..]).into(),
        date: (&b"%d (%c)"[..]).into(),
        time: (&b"%H [%X]"[..]).into(),
        ..times::C.clone()
    };
    let text = |format: &[u8]| {
        let time = Timestamp::new(0, 0).unwrap();
        let text = Zone::utc().strftime(time, format, &times).unwrap();
        String::from_utf8(text).unwrap()
    };
    assert_eq!(text(b"%c"), "01 (%c) and 00 [%X]");
    assert_eq!(text(b"%x"), "01 (%x and 00 [%X])");
}

/// The format of an era can have the one without an era in it.
#[test]
fn a_format_of_an_era_has_the_usual_one() {
    use bu_nls::format::{Builder, Category};
    let mut file = Builder::new(Category::named(b"LC_TIME").unwrap(), false);
    for element in 0..159 {
        match element {
            40 => file.string(b"%d %X"),
            41 => file.string(b"%d/%m"),
            42 => file.string(b"%H"),
            44 => file.string(b"+:2:1970/01/01:+*:AD:%Y %EC (%EY)"),
            46 => file.string(b"%x %EY"),
            48 => file.string(b"%c, %Ex"),
            50 => file.words([1]),
            _ => file.string(b""),
        }
    }
    let dir = std::env::temp_dir().join(format!("bu-time-era-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("xx_YY")).unwrap();
    std::fs::write(dir.join("xx_YY/LC_TIME"), file.finish()).unwrap();
    let get = |key: &str| match key {
        "LOCPATH" => Some(dir.clone().into()),
        "LC_TIME" => Some("xx_YY".into()),
        _ => None,
    };
    let times = Times::of(&get, bu_nls::Reader::Program);
    std::fs::remove_dir_all(&dir).unwrap();
    let time = Timestamp::new(0, 0).unwrap();
    let text = Zone::utc().strftime(time, b"%EY|%Ex|%Ec", &times).unwrap();
    assert_eq!(
        String::from_utf8(text).unwrap(),
        "1970 AD (%EY)|01/01 1970 AD (%EY)|01 00, 01/01 1970 AD (%EY)"
    );
}
