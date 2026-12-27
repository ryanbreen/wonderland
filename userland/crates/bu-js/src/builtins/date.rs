//! `Date` (section 21.4). A time is a number of milliseconds since 1970, or NaN.
use super::*;
use crate::{
    convert::{to_integer, Hint},
    string::JsStr,
};

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::Date,
        ctor!("Date", 7, date),
        defs![
            def("UTC", 7, utc),
            def("now", 0, now),
            def("parse", 1, parse)
        ],
        defs![
            def("getDate", 0, get),
            def("getDay", 0, get),
            def("getFullYear", 0, get),
            def("getHours", 0, get),
            def("getMilliseconds", 0, get),
            def("getMinutes", 0, get),
            def("getMonth", 0, get),
            def("getSeconds", 0, get),
            def("getTime", 0, get_time),
            def("getTimezoneOffset", 0, offset),
            def("getUTCDate", 0, get),
            def("getUTCDay", 0, get),
            def("getUTCFullYear", 0, get),
            def("getUTCHours", 0, get),
            def("getUTCMilliseconds", 0, get),
            def("getUTCMinutes", 0, get),
            def("getUTCMonth", 0, get),
            def("getUTCSeconds", 0, get),
            def("getYear", 0, get_year),
            def("setDate", 1, set),
            def("setFullYear", 3, set),
            def("setHours", 4, set),
            def("setMilliseconds", 1, set),
            def("setMinutes", 3, set),
            def("setMonth", 2, set),
            def("setSeconds", 2, set),
            def("setTime", 1, set_time),
            def("setUTCDate", 1, set),
            def("setUTCFullYear", 3, set),
            def("setUTCHours", 4, set),
            def("setUTCMilliseconds", 1, set),
            def("setUTCMinutes", 3, set),
            def("setUTCMonth", 2, set),
            def("setUTCSeconds", 2, set),
            def("setYear", 1, set_year),
            def("toDateString", 0, to_date_string),
            def("toISOString", 0, to_iso_string),
            def("toJSON", 1, to_json),
            def("toLocaleDateString", 0, to_date_string),
            def("toLocaleString", 0, to_string),
            def("toLocaleTimeString", 0, to_time_string),
            def("toString", 0, to_string),
            def("toTimeString", 0, to_time_string),
            def("toUTCString", 0, to_utc_string),
            def("valueOf", 0, get_time),
        ],
    );
    let proto = vm.proto(P::Date);
    let key = Key::Str(vm.heap.intern("toUTCString"));
    if let Some((f, _)) = vm.own_raw(proto, key) {
        vm.constant(proto, "toGMTString", f, WC);
    }
    static PRIMITIVE: Def = def("@@toPrimitive", 1, to_primitive);
    let f = Value::Obj(vm.native(&PRIMITIVE));
    vm.constant(proto, "@@toPrimitive", f, C);
}

const DAY: f64 = 86_400_000.0;
const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

// The calendar, whose years begin with March here, so that the day of a leap year is last.

/// The day of 1970 on which a month begins. Months count from 0.
fn day_of(year: i64, month: i64) -> i64 {
    let (y, m) = if month < 2 {
        (year - 1, month + 10)
    } else {
        (year, month - 2)
    };
    365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 - 719_468
}
/// The year, month, and day of the month of a day.
fn date_of(day: i64) -> (i64, i64, i64) {
    let day = day + 719_468;
    let era = day.div_euclid(146_097);
    let rest = day.rem_euclid(146_097);
    let y = (rest - rest / 1460 + rest / 36_524 - rest / 146_096) / 365;
    let rest = rest - (365 * y + y / 4 - y / 100);
    let m = (5 * rest + 2) / 153;
    let first = (153 * m + 2) / 5;
    let (year, month) = if m < 10 { (y, m + 2) } else { (y + 1, m - 10) };
    (year + 400 * era, month, rest - first + 1)
}

/// The numbers that a time is made of.
struct Parts {
    year: f64,
    month: f64,
    date: f64,
    hours: f64,
    minutes: f64,
    seconds: f64,
    ms: f64,
    weekday: usize,
}
fn split(t: f64) -> Parts {
    let day = (t / DAY).floor();
    let rest = t - day * DAY;
    let (year, month, date) = date_of(day as i64);
    Parts {
        year: year as f64,
        month: month as f64,
        date: date as f64,
        hours: (rest / 3_600_000.0).floor(),
        minutes: (rest / 60_000.0).floor() % 60.0,
        seconds: (rest / 1000.0).floor() % 60.0,
        ms: rest % 1000.0,
        weekday: (day as i64 + 4).rem_euclid(7) as usize,
    }
}
impl Parts {
    fn day(&self) -> f64 {
        make_day(self.year, self.month, self.date)
    }
    fn time(&self) -> f64 {
        make_time(self.hours, self.minutes, self.seconds, self.ms)
    }
    fn all(&self) -> f64 {
        make_date(self.day(), self.time())
    }
}
fn make_time(h: f64, m: f64, s: f64, ms: f64) -> f64 {
    if !(h.is_finite() && m.is_finite() && s.is_finite() && ms.is_finite()) {
        return f64::NAN;
    }
    ((to_integer(h) * 3_600_000.0 + to_integer(m) * 60_000.0) + to_integer(s) * 1000.0)
        + to_integer(ms)
}
fn make_day(y: f64, m: f64, d: f64) -> f64 {
    if !(y.is_finite() && m.is_finite() && d.is_finite()) {
        return f64::NAN;
    }
    let (y, m) = (to_integer(y), to_integer(m));
    let y = y + (m / 12.0).floor();
    // Far more than the years that a time can have.
    if y.abs() > 400_000.0 {
        return f64::NAN;
    }
    day_of(y as i64, m.rem_euclid(12.0) as i64) as f64 + to_integer(d) - 1.0
}
fn make_date(day: f64, time: f64) -> f64 {
    let t = day * DAY + time;
    if t.is_finite() {
        t
    } else {
        f64::NAN
    }
}
fn full_year(y: f64) -> f64 {
    let whole = to_integer(y);
    match whole {
        _ if y.is_nan() => y,
        0.0..=99.0 => 1900.0 + whole,
        _ => whole,
    }
}
fn clip(t: f64) -> f64 {
    if t.abs() <= 8.64e15 {
        to_integer(t) + 0.0
    } else {
        f64::NAN
    }
}

impl Vm {
    fn to_local(&self, t: f64) -> f64 {
        t + self.host.offset(t).trunc()
    }
    /// The time of UTC for a local one. If there are two, it is the first, and if there is
    /// none, the clock goes on as before the change.
    fn from_local(&self, t: f64) -> f64 {
        if !t.is_finite() {
            return f64::NAN;
        }
        let before = self.host.offset(t - DAY).trunc();
        let after = self.host.offset(t + DAY).trunc();
        for offset in [before.max(after), before.min(after)] {
            if self.host.offset(t - offset).trunc() == offset {
                return t - offset;
            }
        }
        t - before
    }
}

fn this_date(vm: &mut Vm, c: &Call) -> Res<(ObjId, f64)> {
    match c.this.obj().map(|o| (o, &vm.heap.o(o).kind)) {
        Some((o, Kind::Date(t))) => Ok((o, *t)),
        _ => vm.type_error("this is no Date"),
    }
}
fn store(vm: &mut Vm, o: ObjId, t: f64) -> Res {
    let t = clip(t);
    if let Kind::Date(place) = &mut vm.heap.m(o).kind {
        *place = t;
    }
    Ok(Value::Num(t))
}
/// Up to seven numbers from the arguments, with the first two there in any case.
fn numbers(vm: &mut Vm, c: &Call) -> Res<f64> {
    let mut n = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    for (i, place) in n.iter_mut().enumerate().take(c.argc) {
        *place = vm.to_number(c.arg(vm, i))?;
    }
    let day = make_day(full_year(n[0]), n[1], n[2]);
    Ok(make_date(day, make_time(n[3], n[4], n[5], n[6])))
}
fn date(vm: &mut Vm, c: &Call) -> Res {
    let now = clip(vm.host.now().floor());
    if !c.is_new() {
        let text = vm.date_text(now);
        return Ok(vm.text(text));
    }
    let t = match c.argc {
        0 => now,
        1 => match c.arg(vm, 0) {
            Value::Obj(o) if matches!(vm.heap.o(o).kind, Kind::Date(_)) => {
                match vm.heap.o(o).kind {
                    Kind::Date(t) => t,
                    _ => f64::NAN,
                }
            }
            v => match vm.to_primitive(v, Hint::Default)? {
                Value::Str(s) => {
                    let s = vm.heap.str(s);
                    vm.parse_date(&s)
                }
                v => vm.to_number(v)?,
            },
        },
        _ => {
            let local = numbers(vm, c)?;
            vm.from_local(local)
        }
    };
    let proto = vm.proto_for(c, P::Date)?;
    Ok(Value::Obj(vm.alloc_with(proto, Kind::Date(clip(t)))))
}
fn utc(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Num(clip(numbers(vm, c)?)))
}
fn now(vm: &mut Vm, _: &Call) -> Res {
    Ok(Value::Num(clip(vm.host.now().floor())))
}
fn parse(vm: &mut Vm, c: &Call) -> Res {
    let s = vm.to_str(c.arg(vm, 0))?;
    Ok(Value::Num(clip(vm.parse_date(&s))))
}

/// The part that the name of a function says, and whether it is of UTC.
fn part(vm: &Vm, c: &Call) -> (&'static str, bool) {
    let name = match vm.heap.o(c.func).kind {
        Kind::Native(def) => &def.name[3..],
        _ => "",
    };
    match name.strip_prefix("UTC") {
        Some(name) => (name, true),
        None => (name, false),
    }
}
fn get(vm: &mut Vm, c: &Call) -> Res {
    let (_, t) = this_date(vm, c)?;
    let (name, utc) = part(vm, c);
    if t.is_nan() {
        return Ok(Value::Num(t));
    }
    let p = split(if utc { t } else { vm.to_local(t) });
    Ok(Value::Num(match name {
        "Date" => p.date,
        "Day" => p.weekday as f64,
        "FullYear" => p.year,
        "Hours" => p.hours,
        "Milliseconds" => p.ms,
        "Minutes" => p.minutes,
        "Month" => p.month,
        _ => p.seconds,
    }))
}
fn get_time(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Num(this_date(vm, c)?.1))
}
fn offset(vm: &mut Vm, c: &Call) -> Res {
    let (_, t) = this_date(vm, c)?;
    if t.is_nan() {
        return Ok(Value::Num(t));
    }
    Ok(Value::Num((t - vm.to_local(t)) / 60_000.0))
}
fn get_year(vm: &mut Vm, c: &Call) -> Res {
    let (_, t) = this_date(vm, c)?;
    if t.is_nan() {
        return Ok(Value::Num(t));
    }
    Ok(Value::Num(split(vm.to_local(t)).year - 1900.0))
}
fn set(vm: &mut Vm, c: &Call) -> Res {
    let (o, t) = this_date(vm, c)?;
    let (name, utc) = part(vm, c);
    // The parts that the arguments give, and the first is always there.
    let count = match name {
        "Hours" => 4,
        "FullYear" | "Minutes" => 3,
        "Month" | "Seconds" => 2,
        _ => 1,
    };
    let mut n = [f64::NAN; 4];
    for (i, place) in n.iter_mut().enumerate().take(c.argc.min(count)) {
        *place = vm.to_number(c.arg(vm, i))?;
    }
    let given = c.argc.clamp(1, count);
    let mut p = match (t.is_nan(), name) {
        (true, "FullYear") => split(0.0),
        (true, _) => return Ok(Value::Num(t)),
        (false, _) => split(if utc { t } else { vm.to_local(t) }),
    };
    let places = match name {
        "FullYear" => [
            Some(&mut p.year),
            Some(&mut p.month),
            Some(&mut p.date),
            None,
        ],
        "Month" => [Some(&mut p.month), Some(&mut p.date), None, None],
        "Date" => [Some(&mut p.date), None, None, None],
        "Hours" => [
            Some(&mut p.hours),
            Some(&mut p.minutes),
            Some(&mut p.seconds),
            Some(&mut p.ms),
        ],
        "Minutes" => [
            Some(&mut p.minutes),
            Some(&mut p.seconds),
            Some(&mut p.ms),
            None,
        ],
        "Seconds" => [Some(&mut p.seconds), Some(&mut p.ms), None, None],
        _ => [Some(&mut p.ms), None, None, None],
    };
    for (place, n) in places.into_iter().flatten().zip(n).take(given) {
        *place = n;
    }
    let t = p.all();
    let t = if utc { t } else { vm.from_local(t) };
    store(vm, o, t)
}
fn set_time(vm: &mut Vm, c: &Call) -> Res {
    let (o, _) = this_date(vm, c)?;
    let t = vm.to_number(c.arg(vm, 0))?;
    store(vm, o, t)
}
fn set_year(vm: &mut Vm, c: &Call) -> Res {
    let (o, t) = this_date(vm, c)?;
    let year = vm.to_number(c.arg(vm, 0))?;
    let mut p = split(if t.is_nan() { 0.0 } else { vm.to_local(t) });
    p.year = full_year(year);
    let t = vm.from_local(p.all());
    store(vm, o, t)
}

// Texts.

fn year_text(y: f64) -> String {
    let sign = if y < 0.0 { "-" } else { "" };
    format!("{sign}{:04}", y.abs())
}
fn time_text(p: &Parts) -> String {
    format!("{:02}:{:02}:{:02} GMT", p.hours, p.minutes, p.seconds)
}
fn day_text(p: &Parts) -> String {
    let (day, month) = (DAYS[p.weekday], MONTHS[p.month as usize]);
    format!("{day} {month} {:02} {}", p.date, year_text(p.year))
}
impl Vm {
    fn zone_text(&self, t: f64) -> String {
        let offset = self.host.offset(t).trunc();
        let p = split(offset.abs());
        let sign = if offset < 0.0 { '-' } else { '+' };
        let name = self.host.zone(t);
        format!("{sign}{:02}{:02} ({name})", p.hours, p.minutes)
    }
    fn date_text(&self, t: f64) -> String {
        if t.is_nan() {
            return "Invalid Date".into();
        }
        let p = split(self.to_local(t));
        format!("{} {}{}", day_text(&p), time_text(&p), self.zone_text(t))
    }
}
fn text(vm: &mut Vm, c: &Call, f: fn(&Vm, f64) -> String) -> Res {
    let (_, t) = this_date(vm, c)?;
    if t.is_nan() {
        return Ok(vm.text("Invalid Date"));
    }
    let text = f(vm, t);
    Ok(vm.text(text))
}
fn to_string(vm: &mut Vm, c: &Call) -> Res {
    text(vm, c, Vm::date_text)
}
fn to_date_string(vm: &mut Vm, c: &Call) -> Res {
    text(vm, c, |vm, t| day_text(&split(vm.to_local(t))))
}
fn to_time_string(vm: &mut Vm, c: &Call) -> Res {
    text(vm, c, |vm, t| {
        time_text(&split(vm.to_local(t))) + &vm.zone_text(t)
    })
}
fn to_utc_string(vm: &mut Vm, c: &Call) -> Res {
    text(vm, c, |_, t| {
        let p = split(t);
        let (day, month) = (DAYS[p.weekday], MONTHS[p.month as usize]);
        let year = year_text(p.year);
        format!("{day}, {:02} {month} {year} {}", p.date, time_text(&p))
    })
}
fn to_iso_string(vm: &mut Vm, c: &Call) -> Res {
    let (_, t) = this_date(vm, c)?;
    if t.is_nan() {
        return vm.range_error("the time is not valid");
    }
    Ok(vm.text(iso(t)))
}
/// A time in the format of the standard.
pub fn iso(t: f64) -> String {
    let p = split(t);
    let year = match p.year {
        0.0..=9999.0 => format!("{:04}", p.year),
        y if y < 0.0 => format!("-{:06}", -y),
        y => format!("+{y:06}"),
    };
    let day = format!("{year}-{:02}-{:02}", p.month + 1.0, p.date);
    let time = format!(
        "{:02}:{:02}:{:02}.{:03}Z",
        p.hours, p.minutes, p.seconds, p.ms
    );
    format!("{day}T{time}")
}
fn to_json(vm: &mut Vm, c: &Call) -> Res {
    let o = Value::Obj(vm.to_object(c.this)?);
    if let Value::Num(n) = vm.to_primitive(o, Hint::Number)? {
        if !n.is_finite() {
            return Ok(Value::Null);
        }
    }
    let key = vm.key("toISOString");
    let f = vm.get_of(o, key)?;
    vm.call(f, o, &[])
}
fn to_primitive(vm: &mut Vm, c: &Call) -> Res {
    let Value::Obj(o) = c.this else {
        return vm.type_error("this is no object");
    };
    let hint = match c.arg(vm, 0) {
        Value::Str(s) => Some(vm.heap.str(s)),
        _ => None,
    };
    let first = match hint {
        Some(s) if s.is("string") || s.is("default") => Hint::String,
        Some(s) if s.is("number") => Hint::Number,
        _ => return vm.type_error("the hint has to be string, number, or default"),
    };
    vm.ordinary_to_primitive(o, first)
}

// Reading a date.

struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn eat(&mut self, b: u8) -> bool {
        let found = self.0.first() == Some(&b);
        if found {
            self.0 = &self.0[1..];
        }
        found
    }
    /// A number of exactly so many digits.
    fn digits(&mut self, count: usize) -> Option<f64> {
        let part = self.0.get(..count)?;
        if !part.iter().all(u8::is_ascii_digit) {
            return None;
        }
        self.0 = &self.0[count..];
        Some(part.iter().fold(0.0, |n, d| n * 10.0 + f64::from(d - b'0')))
    }
    fn number(&mut self) -> Option<(f64, usize)> {
        let count = self.0.iter().take_while(|b| b.is_ascii_digit()).count();
        self.digits(count).filter(|_| count > 0).map(|n| (n, count))
    }
    fn word(&mut self) -> &[u8] {
        let count = self
            .0
            .iter()
            .take_while(|b| b.is_ascii_alphabetic())
            .count();
        let (word, rest) = self.0.split_at(count);
        self.0 = rest;
        word
    }
}
/// The format of section 21.4.1.32: the time, and whether it is a local one. The inner None
/// is a text in this format that is out of range.
fn standard(text: &[u8]) -> Option<Option<(f64, bool)>> {
    let mut r = Reader(text);
    let sign = match text.first()? {
        b'+' => 1.0,
        b'-' => -1.0,
        _ => 0.0,
    };
    let year = if sign == 0.0 {
        r.digits(4)?
    } else {
        r.0 = &r.0[1..];
        let year = r.digits(6)?;
        if sign < 0.0 && year == 0.0 {
            return Some(None);
        }
        sign * year
    };
    let (mut month, mut date) = (1.0, 1.0);
    if r.eat(b'-') {
        month = r.digits(2)?;
        if r.eat(b'-') {
            date = r.digits(2)?;
        }
    }
    let (mut h, mut m, mut s, mut ms) = (0.0, 0.0, 0.0, 0.0);
    let mut offset = Some(0.0);
    if r.eat(b'T') {
        h = r.digits(2)?;
        if !r.eat(b':') {
            return None;
        }
        m = r.digits(2)?;
        if r.eat(b':') {
            s = r.digits(2)?;
            if r.eat(b'.') {
                // More digits than three are cut off, as other programs write them.
                let start = r.0;
                let (_, count) = r.number()?;
                let digit = |i: usize| f64::from(if i < count { start[i] - b'0' } else { 0 });
                ms = digit(0) * 100.0 + digit(1) * 10.0 + digit(2);
            }
        }
        offset = None;
        if r.eat(b'Z') {
            offset = Some(0.0);
        } else if let Some(sign @ (b'+' | b'-')) = r.0.first().copied() {
            r.0 = &r.0[1..];
            let hours = r.digits(2)?;
            if !r.eat(b':') {
                return None;
            }
            let minutes = r.digits(2)?;
            if hours > 23.0 || minutes > 59.0 {
                return Some(None);
            }
            let whole = (hours * 60.0 + minutes) * 60_000.0;
            offset = Some(if sign == b'-' { -whole } else { whole });
        }
    }
    if !r.0.is_empty() {
        return None;
    }
    let midnight = h == 24.0 && m == 0.0 && s == 0.0 && ms == 0.0;
    let day = make_day(year, month - 1.0, date);
    let there = (1.0..=12.0).contains(&month) && date_of(day as i64).2 as f64 == date;
    if !there || date == 0.0 || h > 23.0 && !midnight || m > 59.0 || s > 59.0 {
        return Some(None);
    }
    let t = make_date(day, make_time(h, m, s, ms));
    Some(Some((t - offset.unwrap_or(0.0), offset.is_none())))
}
/// Dates as `toString` and `toUTCString` write them, and close to that: a day of the week, a
/// month by its name, a day, a year, a time, and an offset, in that order or with the day
/// before the month; and `month/day/year`.
fn loose(text: &[u8]) -> Option<(f64, bool)> {
    let mut r = Reader(text);
    let (mut year, mut month, mut date) = (None, None, None);
    let mut time = None;
    let mut offset = None;
    let mut afternoon = None;
    while let Some(b) = r.0.first().copied() {
        match b {
            b' ' | b',' => r.0 = &r.0[1..],
            b'(' => {
                let end = r.0.iter().position(|b| *b == b')')?;
                r.0 = &r.0[end + 1..];
            }
            b'+' | b'-' if time.is_some() => {
                r.0 = &r.0[1..];
                let hours = r.digits(2)?;
                r.eat(b':');
                let minutes = r.digits(2)?;
                let whole = (hours * 60.0 + minutes) * 60_000.0;
                offset = Some(if b == b'-' { -whole } else { whole });
            }
            b'-' if year.is_none() && date.is_some() => {
                r.0 = &r.0[1..];
                year = Some(-r.number()?.0);
            }
            b'0'..=b'9' => {
                let (n, count) = r.number()?;
                if r.eat(b':') {
                    let m = r.number()?.0;
                    let s = if r.eat(b':') { r.number()?.0 } else { 0.0 };
                    if n > 24.0 || m > 59.0 || s > 59.0 || time.is_some() {
                        return None;
                    }
                    time = Some((n, m, s));
                } else if r.eat(b'/') && month.is_none() {
                    month = Some(n - 1.0);
                } else if date.is_none() && count <= 2 {
                    date = Some(n);
                } else if year.is_none() {
                    year = Some(if count <= 2 {
                        n + if n < 50.0 { 2000.0 } else { 1900.0 }
                    } else {
                        n
                    });
                } else {
                    return None;
                }
            }
            b if b.is_ascii_alphabetic() => {
                let word = r.word().to_ascii_lowercase();
                let named = |names: &[&str]| {
                    let first = |n: &&str| {
                        word.len() > 2 && word.starts_with(n.to_ascii_lowercase().as_bytes())
                    };
                    names.iter().position(first)
                };
                match &word[..] {
                    b"gmt" | b"utc" | b"z" => offset = Some(0.0),
                    b"am" | b"pm" => afternoon = Some(word == b"pm"),
                    _ => match (named(&MONTHS), named(&DAYS)) {
                        (Some(m), _) if month.is_none() => month = Some(m as f64),
                        (None, Some(_)) => {}
                        _ => return None,
                    },
                }
            }
            _ => return None,
        }
    }
    let (year, month, date) = (year?, month?, date?);
    let (mut h, m, s) = time.unwrap_or_default();
    if let Some(afternoon) = afternoon {
        if !(1.0..=12.0).contains(&h) {
            return None;
        }
        h = h % 12.0 + if afternoon { 12.0 } else { 0.0 };
    }
    if !(0.0..12.0).contains(&month) || !(1.0..=31.0).contains(&date) {
        return None;
    }
    let t = make_date(make_day(year, month, date), make_time(h, m, s, 0.0));
    Some((t - offset.unwrap_or(0.0), offset.is_none()))
}
impl Vm {
    fn parse_date(&self, s: &JsStr) -> f64 {
        let Some(text) = s.ascii() else {
            return f64::NAN;
        };
        let text = text.trim().as_bytes();
        let found = match standard(text) {
            Some(found) => found,
            None => loose(text),
        };
        match found {
            Some((t, true)) => self.from_local(t),
            Some((t, false)) => t,
            None => f64::NAN,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar() {
        for day in (-100_000_000..=100_000_000).step_by(9973) {
            let (y, m, d) = date_of(day);
            assert_eq!(day_of(y, m) + d - 1, day);
        }
        assert_eq!(date_of(0), (1970, 0, 1));
        assert_eq!(date_of(11_016), (2000, 1, 29));
    }
}
