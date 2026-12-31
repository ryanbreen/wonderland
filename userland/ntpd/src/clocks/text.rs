//! Receivers that write lines of text. What each writes and wants to be asked
//! is in the pages of ntpsec about its drivers, and for the GPStarplus in the
//! manual of the Odetics Model 365.
use super::{
    calendar::{clock, number, numbers, unrolled, Civil, Date, Year, NS},
    Driver, Talk, Wrong,
};
use bu_sys::timing::SerialLine;

pub(super) const fn plain(baud: u32) -> SerialLine {
    SerialLine { baud, seven: false, parity: None, two_stops: false }
}
const TOKYO: i64 = 9 * 3600;

/// The bytes since the last end of a line.
#[derive(Default)]
struct Lines(Vec<u8>);
impl Lines {
    /// The line that this byte ends, if it does. A line that is longer than any of a receiver is
    /// thrown away.
    fn add(&mut self, byte: u8, ends: &[u8]) -> Option<Vec<u8>> {
        if ends.contains(&byte) {
            let line = std::mem::take(&mut self.0);
            return (!line.is_empty()).then_some(line);
        }
        if self.0.len() == 512 {
            self.0.clear();
        }
        self.0.push(byte);
        None
    }
}

/// The sentences of NMEA 0183, and three of Garmin's and Accord's own.
pub(super) struct Nmea {
    lines: Lines,
    /// The speed that older files choose with the mode.
    baud: u32,
    /// The bits of the mode that say which sentences count.
    wanted: u32,
    /// The second that the last sentence said, since one a second is enough.
    second: i64,
    /// Accord's sentence has come, whose scale is that of GPS.
    accord: bool,
}
const SENTENCES: [(&[u8], u32); 6] = [
    (b"RMC", 1),
    (b"GGA", 2),
    (b"GLL", 4),
    (b"ZDA", 8),
    (b"ZDG", 8),
    (b"PGRMF", 256),
];
impl Nmea {
    pub fn new(mode: u32) -> Self {
        let bits = mode & 0x10f;
        // Bits 4 to 6 choose the speed, and these are the ones at which Debian's ntpd opened a
        // port for each.
        let old = [4800, 9600, 19200, 38400, 57600, 115_200, 9600, 9600][mode as usize >> 4 & 7];
        Self {
            lines: Lines::default(),
            baud: old,
            wanted: if bits == 0 { 0x10f } else { bits },
            second: 0,
            accord: false,
        }
    }
    fn sentence(&mut self, line: &[u8], at: i64, talk: &mut Talk) {
        talk.count(0);
        let Some(body) = line.strip_prefix(b"$") else { return };
        let (body, sum) = match body.iter().rposition(|b| *b == b'*') {
            Some(end) => (&body[..end], Some(&body[end + 1..])),
            None => (body, None),
        };
        let fields: Vec<&[u8]> = body.split(|b| *b == b',').collect();
        // Two letters before the name say which satellites were heard.
        let name = match fields[0] {
            b"PGRMF" => fields[0],
            other => other.get(2..).unwrap_or_default(),
        };
        let Some((name, bit)) = SENTENCES.iter().find(|(own, _)| *own == name) else { return };
        if self.wanted & bit == 0 || self.accord && *name != b"ZDG" {
            return talk.count(4);
        }
        let own = body.iter().fold(0, |sum, byte| sum ^ byte);
        // Without a sum, nothing tells a digit that changed on the way.
        let good = sum.is_some_and(|sum| {
            std::str::from_utf8(sum).is_ok_and(|text| u8::from_str_radix(text.trim(), 16) == Ok(own))
        });
        if !good {
            talk.line(line);
            talk.count(3);
            return talk.wrong(Wrong::Format);
        }
        let field = |at: usize| fields.get(at).copied().unwrap_or_default();
        let short = |at: usize| numbers::<3>(field(at), 2).map(|[day, month, year]| {
            (Year::Two(year), Date::Month(month, day))
        });
        let long = || Some((Year::Full(number(field(4))?), Date::Month(number(field(3))?, number(field(2))?)));
        let (valid, time, date) = match *name {
            b"RMC" => (field(2) == b"A", 1, short(9)),
            b"GGA" => (!matches!(field(6), b"" | b"0"), 1, Some((Year::Unsaid, Date::Unsaid))),
            b"GLL" => (field(6) == b"A", 5, Some((Year::Unsaid, Date::Unsaid))),
            b"ZDA" => (!field(1).is_empty(), 1, long()),
            b"ZDG" => (!matches!(field(6), b"" | b"0"), 1, long()),
            _ => (matches!(field(11), b"1" | b"2"), 4, short(3)),
        };
        if !valid {
            talk.line(line);
            talk.count(2);
            return talk.wrong(Wrong::Signal);
        }
        let time = parts(field(time));
        let civil = time.zip(date).map(|((time, nanos), (year, date))| Civil {
            nanos,
            ..Civil::new(year, date, time)
        });
        let Some(found) = civil.and_then(|civil| civil.resolve(at)).map(unrolled) else {
            talk.line(line);
            talk.count(3);
            return talk.wrong(if time.is_some() { Wrong::Date } else { Wrong::Time });
        };
        if found / NS == self.second {
            return talk.count(4);
        }
        self.second = found / NS;
        self.accord |= *name == b"ZDG";
        talk.line(line);
        talk.count(1);
        talk.time(found, at, 0, *name == b"ZDG");
    }
}
/// hhmmss, with or without a part of a second.
fn parts(text: &[u8]) -> Option<([i64; 3], i64)> {
    let (whole, part) = match text.iter().position(|b| *b == b'.') {
        Some(at) => (&text[..at], &text[at + 1..]),
        None => (text, &b""[..]),
    };
    let nanos = match part {
        b"" => 0,
        _ => number(part)?.checked_mul(10i64.pow(9 - part.len() as u32))?,
    };
    (whole.len() == 6).then_some((numbers(whole, 2)?, nanos))
}
/// A sentence without the place that it tells (flag4).
pub(super) fn hidden(line: &[u8]) -> Vec<u8> {
    let kind = line.get(3..6).unwrap_or_default();
    let place = match kind {
        b"RMC" => 3..7,
        b"GGA" => 2..6,
        b"GLL" => 1..5,
        _ if line.starts_with(b"$PGRMF") => 6..10,
        _ => return line.to_vec(),
    };
    let sum = line.iter().rposition(|b| *b == b'*').unwrap_or(line.len());
    let fields = line[..sum].split(|b| *b == b',').enumerate();
    let kept = fields.map(|(at, field)| if place.contains(&at) { &b"_"[..] } else { field });
    kept.collect::<Vec<_>>().join(&b',')
}
impl Driver for Nmea {
    fn port(&self) -> SerialLine {
        plain(self.baud)
    }
    fn take(&mut self, byte: u8, at: i64, talk: &mut Talk) {
        if let Some(line) = self.lines.add(byte, b"\r\n") {
            // The end of the line is what the offset counts from, and the page of the driver
            // has it corrected with time2.
            self.sentence(&line, at, talk);
        }
    }
}

/// Lines that begin with a carriage return, which comes when their second begins.
#[derive(Default)]
struct Marked {
    mark: i64,
    text: Vec<u8>,
    done: bool,
}
impl Marked {
    /// The text so far, unless it was good already.
    fn add(&mut self, byte: u8, at: i64) -> Option<&[u8]> {
        match byte {
            b'\r' => {
                *self = Self { mark: at, ..Self::default() };
                return None;
            }
            b'\n' => return None,
            _ if self.done || self.text.len() == 100 => return None,
            _ => self.text.push(byte),
        }
        Some(&self.text)
    }
}

/// Spectracom's formats 0 and 2.
#[derive(Default)]
pub(super) struct Spectracom {
    lines: Marked,
}
impl Driver for Spectracom {
    fn port(&self) -> SerialLine {
        plain(9600)
    }
    fn second(&mut self, _: u64, talk: &mut Talk) {
        talk.out.push(b'T');
    }
    fn take(&mut self, byte: u8, at: i64, talk: &mut Talk) {
        let mark = self.lines.mark;
        let Some(text) = self.lines.add(byte, at) else { return };
        // "iqyy ddd hh:mm:ss.fff ld", and "i ddd hh:mm:ss  TZ=zz".
        let (civil, state, leap) = match text.len() {
            24 if text[4] == b' ' => {
                let read = || {
                    let mut civil = Civil::new(
                        Year::Two(number(&text[2..4])?),
                        Date::Day(number(&text[5..8])?),
                        clock(&text[9..], b':')?,
                    );
                    civil.nanos = number(&text[18..21])? * 1_000_000;
                    Some(civil)
                };
                (read(), &text[..2], text[22] == b'L')
            }
            20.. if text[..text.len() - 2].ends_with(b"TZ=") => {
                let read = || {
                    let rest = text[1..].trim_ascii_start();
                    let day = Date::Day(number(rest.get(..3)?)?);
                    Some(Civil::new(Year::Unsaid, day, clock(rest.get(4..)?, b':')?))
                };
                (read(), &text[..1], false)
            }
            _ => return,
        };
        talk.line(text);
        // The letters A to D say how far off it can be, and only D is more than half a second.
        let good = state[0] == b' ' && state.get(1) != Some(&b'D');
        talk.judge(civil, good, mark, u8::from(leap));
        self.lines.done = true;
    }
}

/// The Arbiter 1088A and 1088B.
pub(super) struct Arbiter {
    lines: Marked,
    verbose: bool,
    good: bool,
}
impl Arbiter {
    pub fn new(verbose: bool) -> Self {
        Self { lines: Marked::default(), verbose, good: true }
    }
}
impl Driver for Arbiter {
    fn port(&self) -> SerialLine {
        plain(9600)
    }
    fn start(&mut self, talk: &mut Talk) {
        talk.out.extend(b"B0B5");
    }
    fn poll(&mut self, talk: &mut Talk) {
        // How good its time is, and what it hears. The place comes only when it is asked for.
        talk.out.extend(b"TQSR");
        if self.verbose {
            talk.out.extend(b"LALOLH");
        }
        talk.out.extend(b"B5");
    }
    fn take(&mut self, byte: u8, at: i64, talk: &mut Talk) {
        let mark = self.lines.mark;
        let state = |text: &[u8]| text.len() == 1 || text.starts_with(b"V=") || text.starts_with(b"TQ");
        if byte == b'\r' && !self.lines.done && !self.lines.text.is_empty() {
            let text = &self.lines.text;
            if state(text) {
                talk.line(text);
            } else if self.verbose {
                talk.said(super::shown(text));
            }
            if text.len() == 1 || text.starts_with(b"TQ") {
                // From A on, the time can be off by a second, and F is a fault.
                self.good = !matches!(text.last(), Some(b'A'..=b'F'));
            }
        }
        let Some(text) = self.lines.add(byte, at) else { return };
        // "i yy ddd hh:mm:ss.000"
        if text.len() != 21 || text[1] != b' ' || text[4] != b' ' || text[8] != b' ' {
            return;
        }
        let read = || {
            let day = Date::Day(number(&text[5..8])?);
            Some(Civil::new(Year::Two(number(&text[2..4])?), day, clock(&text[9..], b':')?))
        };
        talk.line(text);
        talk.judge(read(), text[0] == b' ' && self.good, mark, 0);
        self.lines.done = true;
    }
}

/// The HP 58503A, and the Z3801A with a line of its own.
pub(super) struct Hpgps {
    lines: Lines,
    port: SerialLine,
    east: i64,
}
impl Hpgps {
    pub fn new(mode: u32) -> Self {
        let mut port = plain(9600);
        if mode & 1 != 0 {
            port = SerialLine { baud: 19200, seven: true, parity: Some(true), two_stops: true };
        }
        Self { lines: Lines::default(), port, east: 0 }
    }
}
impl Driver for Hpgps {
    fn port(&self) -> SerialLine {
        self.port
    }
    fn start(&mut self, talk: &mut Talk) {
        talk.out.extend(b"*IDN?\r:PTIME:TZONE?\r");
    }
    fn second(&mut self, count: u64, talk: &mut Talk) {
        if count % 2 == 1 {
            talk.out.extend(b":PTIME:TCODE?\r");
        }
    }
    fn take(&mut self, byte: u8, at: i64, talk: &mut Talk) {
        let Some(line) = self.lines.add(byte & 0x7f, b"\r\n") else { return };
        // The prompt that came after the last answer is before this one.
        let start = line.iter().rposition(|b| *b == b'>').map_or(0, |at| at + 1);
        let text = line[start..].trim_ascii();
        let zone = || {
            let text = std::str::from_utf8(text).ok()?;
            let (hours, minutes) = text.split_once(',')?;
            let [hours, minutes] = [hours, minutes].map(|w| w.trim().parse::<i64>().ok());
            let east = hours?.checked_mul(60)?.checked_add(minutes?)?.checked_mul(60)?;
            (east.abs() < 86400).then_some(east)
        };
        if let Some(east) = zone().filter(|_| text.starts_with(b"+") || text.starts_with(b"-")) {
            self.east = east;
            return;
        }
        // T2yyyymmddhhmmssMFLRVcc
        let Some(body) = text.strip_prefix(b"T2").filter(|body| body.len() == 21) else { return };
        talk.line(text);
        let sum = text[..21].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        let told = std::str::from_utf8(&body[19..]).ok().and_then(|t| u8::from_str_radix(t, 16).ok());
        if told != Some(sum) {
            return talk.wrong(Wrong::Format);
        }
        let read = || {
            let [month, day, hour, minute, second] = numbers(&body[4..14], 2)?;
            let date = Date::Month(month, day);
            let civil = Civil::new(Year::Full(number(&body[..4])?), date, [hour, minute, second]);
            Some(Civil { east: self.east, ..civil })
        };
        let leap = match body[16] {
            b'+' => 1,
            b'-' => 2,
            _ => 0,
        };
        talk.judge(read(), body[18] == b'0', at, leap);
    }
}

/// The Zyfer GPStarplus.
#[derive(Default)]
pub(super) struct Zyfer {
    lines: Lines,
    mark: i64,
}
impl Driver for Zyfer {
    fn port(&self) -> SerialLine {
        plain(9600)
    }
    fn take(&mut self, byte: u8, at: i64, talk: &mut Talk) {
        if byte == b'!' {
            // This byte comes when its second begins.
            (self.lines, self.mark) = (Lines::default(), at);
        }
        let Some(line) = self.lines.add(byte, b"\r\n") else { return };
        let Some(body) = line.strip_prefix(b"!TIME,") else { return };
        talk.line(&line);
        let fields: Vec<_> = body.split(|b| *b == b',').map(number).collect();
        let [Some(year), Some(day), Some(hour), Some(minute), Some(second), Some(scale), Some(merit), Some(mode)] =
            fields[..]
        else {
            return talk.wrong(Wrong::Format);
        };
        // GPS or UTC, not farther off than ten milliseconds, and locked or not long without it.
        let good = matches!(scale, 1 | 2) && (4..=8).contains(&merit) && matches!(mode, 1..=3);
        let civil = Civil::new(Year::Full(year), Date::Day(day), [hour, minute, second]);
        talk.scaled(Some(civil), good, self.mark, 0, scale == 1);
    }
}

/// Receivers of the Japanese JJY, which have the time of Japan.
pub(super) struct Jjy {
    kind: u32,
    /// Ask for the state of the receiver too, once for each poll.
    verbose: bool,
    state: bool,
    bytes: Vec<u8>,
    mark: i64,
    /// The questions that are still to be asked, and the answers so far.
    left: Vec<&'static str>,
    waits: u64,
    first: Option<[i64; 3]>,
    date: Option<[i64; 3]>,
    /// The time that is to come with a mark of its own.
    next: Option<Civil>,
}
impl Jjy {
    pub fn line(mode: u32) -> Option<SerialLine> {
        Some(plain(match mode {
            1..=3 | 5 => 9600,
            4 => 4800,
            6 => 2400,
            _ => return None,
        }))
    }
    pub fn new(kind: u32, verbose: bool) -> Self {
        Self {
            kind,
            verbose,
            state: true,
            bytes: Vec::new(),
            mark: 0,
            left: Vec::new(),
            waits: 0,
            first: None,
            date: None,
            next: None,
        }
    }
    fn ask(&mut self, talk: &mut Talk) {
        if let Some(word) = self.left.last() {
            talk.out.extend(word.as_bytes());
            talk.out.extend(b"\r\n");
            if matches!(*word, "dcst" | "stus") {
                talk.said(format!("--> {word}"));
            }
        }
    }
    /// An answer of the two from Tristate, which are asked one thing at a time.
    fn answer(&mut self, line: &[u8], mark: i64, talk: &mut Talk) {
        let Some(asked) = self.left.last().copied() else { return };
        // What was sent can come back.
        if line.eq_ignore_ascii_case(asked.as_bytes()) {
            return;
        }
        let time = clock(line, b':').filter(|_| line.len() == 8);
        let whole = line.get(..10).filter(|text| text[4] == b'/' && text[7] == b'/');
        let date = whole.and_then(|t| Some([number(&t[..4])?, number(&t[5..7])?, number(&t[8..])?]));
        match asked {
            "dcst" | "stus" => talk.said(format!("<-- {}", super::shown(line))),
            "date" if date.is_some() => self.date = date,
            "time" if self.date.is_none() && time.is_some() => self.first = time,
            "time" | "stim" if time.is_some() => {
                let ([year, month, day], first, time) =
                    (self.date.unwrap_or_default(), self.first.unwrap_or([24; 3]), time.unwrap_or_default());
                // Midnight between the answers leaves it open which day the date is of.
                if first <= time {
                    let civil = Civil::new(Year::Full(year), Date::Month(month, day), time);
                    talk.judge(Some(Civil { east: TOKYO, ..civil }), true, mark, 0);
                }
            }
            _ => {
                self.left.clear();
                return talk.wrong(Wrong::Format);
            }
        }
        self.left.pop();
        self.waits = 0;
        self.ask(talk);
    }
    /// YYMMDDWHHMMSS, or the parts of it that stand elsewhere.
    fn compact(text: &[u8]) -> Option<Civil> {
        let [year, month, day] = numbers(text, 2)?;
        number(text.get(6..7)?)?;
        let civil = Civil::new(Year::Two(year), Date::Month(month, day), numbers(text.get(7..13)?, 2)?);
        Some(Civil { east: TOKYO, ..civil })
    }
    fn message(&mut self, line: &[u8], mark: i64, talk: &mut Talk) {
        talk.line(line);
        match self.kind {
            1 | 5 => self.answer(line, mark, talk),
            // {STX}JYYMMDDWHHMMSSS{ETX}, with tenths of a second at the end.
            2 => {
                let read = || {
                    let body = line.strip_prefix(b"J")?;
                    let tenths = number(body.get(13..).filter(|rest| rest.len() == 1)?)?;
                    Some(Civil { nanos: tenths * NS / 10, ..Self::compact(body)? })
                };
                talk.judge(read(), true, mark, 0);
            }
            // YYMMDDWHHMMSS and four states, half a second before the time that it says.
            3 if line == b"#" => {}
            3 => talk.judge(Self::compact(line).filter(|_| line.len() == 17), true, mark + NS / 2, 0),
            // XX YY/MM/DD W HH:MM:SS
            4 => {
                let read = || {
                    let text = line.get(3..).filter(|text| text.len() == 19)?;
                    let [year, month, day] = clock(text, b'/')?;
                    let civil = Civil::new(Year::Two(year), Date::Month(month, day), clock(&text[11..], b':')?);
                    Some(Civil { east: TOKYO, ..civil })
                };
                talk.judge(read(), line.starts_with(b"OK"), mark, 0);
            }
            // The time, and then a byte when it is that time.
            6 if line == [0xe5] => {
                if let Some(civil) = self.next.take() {
                    talk.judge(Some(civil), true, mark, 0);
                }
            }
            _ => {
                self.next = Self::compact(line).filter(|_| line.len() == 13);
                if self.next.is_none() {
                    talk.wrong(Wrong::Format);
                }
            }
        }
    }
}
impl Driver for Jjy {
    fn port(&self) -> SerialLine {
        Self::line(self.kind).expect("the line was checked")
    }
    fn poll(&mut self, _: &mut Talk) {
        self.state = true;
    }
    fn second(&mut self, count: u64, talk: &mut Talk) {
        self.waits += 1;
        match self.kind {
            2 => talk.out.extend(b"\x051J\x03"),
            // It goes on by itself once it was asked.
            3 if self.waits > 5 || count == 1 => {
                self.waits = 0;
                talk.out.push(b'C');
            }
            1 | 5 if self.left.is_empty() && count % 2 == 1 || self.waits > 4 => {
                (self.first, self.date, self.waits) = (None, None, 0);
                let state = self.verbose && std::mem::take(&mut self.state);
                self.left = match (self.kind, state) {
                    (1, false) => vec!["stim", "date", "time"],
                    (1, true) => vec!["stim", "date", "time", "stus", "dcst"],
                    (_, false) => vec!["time", "date", "time"],
                    (_, true) => vec!["time", "date", "time", "stus"],
                };
                self.ask(talk);
            }
            _ => {}
        }
    }
    fn take(&mut self, byte: u8, at: i64, talk: &mut Talk) {
        match byte {
            // The first byte of a message is what has the time.
            2 => (self.bytes, self.mark) = (Vec::new(), at),
            3 | b'\r' | b'\n' => {
                let line = std::mem::take(&mut self.bytes);
                if !line.is_empty() {
                    self.waits = if matches!(self.kind, 1 | 5) { self.waits } else { 0 };
                    self.message(&line, self.mark, talk);
                }
            }
            _ => {
                if self.bytes.is_empty() && matches!(self.kind, 1 | 3 | 4 | 5) {
                    self.mark = at;
                }
                if self.bytes.len() < 100 {
                    self.bytes.push(byte);
                }
            }
        }
    }
}
