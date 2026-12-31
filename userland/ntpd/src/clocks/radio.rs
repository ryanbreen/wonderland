//! The generic driver: receivers of DCF77, MSF, and GPS, each with a subtype.
//! The formats are those of ntpsec's page "NTP PARSE clock data formats",
//! which has the ones of the makers and of the PTB, who send DCF77. The name,
//! identifier, speed, and usual delay of each are what ntpq and the port
//! showed of Debian's ntpd.
use super::{
    calendar::{clock, number, numbers, Civil, Date, Year, NS},
    text::plain,
    tsip::{Model, Tsip},
    Driver, Talk, Wrong,
};
use bu_sys::timing::SerialLine;

pub(super) struct Receiver {
    mode: u32,
    pub name: &'static str,
    pub refid: &'static [u8],
    pub device: &'static str,
    /// How late its text comes, in seconds: what time1 is without a line about it.
    pub late: f64,
    format: Format,
    line: SerialLine,
    /// Where the power of the simple ones comes from: DTR, and RTS.
    pub signals: (Option<bool>, Option<bool>),
}
#[derive(Clone, Copy, PartialEq)]
enum Format {
    Meinberg,
    /// As Meinberg, but it is used before it was synchronized once.
    Eager,
    Elv,
    Schmid,
    /// One byte for each pulse of DCF77, whose bits are as long as the pulse.
    Raw,
    Taip,
    Tsip,
    Hopf,
    Computime,
    Wharton,
}
const SEVEN: SerialLine = SerialLine { baud: 9600, seven: true, parity: Some(false), two_stops: false };
const EVEN: SerialLine = SerialLine { baud: 9600, seven: false, parity: Some(false), two_stops: false };
const ODD: SerialLine = SerialLine { baud: 9600, seven: false, parity: Some(true), two_stops: false };

const RECEIVERS: [Receiver; 21] = {
    const DCF: &[u8] = b"DCFa";
    const fn one(
        mode: u32,
        name: &'static str,
        refid: &'static [u8],
        device: &'static str,
        late: f64,
        format: Format,
        line: SerialLine,
    ) -> Receiver {
        Receiver { mode, name, refid, device, late, format, line, signals: (None, None) }
    }
    const fn power(receiver: Receiver, terminal: bool) -> Receiver {
        Receiver { signals: (Some(terminal), Some(!terminal)), ..receiver }
    }
    use Format::*;
    [
        one(0, "MEINBERG_5XX", b"DCFp", "Meinberg DCF PZF 535/509 / TCXO", 0.001968, Meinberg, SEVEN),
        one(1, "MEINBERG_5XX", b"DCFp", "Meinberg DCF PZF 535/509 / OCXO", 0.001968, Meinberg, SEVEN),
        one(2, "MEINBERG_C51", DCF, "Meinberg DCF77 C51 or compatible", 0.01, Meinberg, SEVEN),
        one(3, "ELV_DCF7000", DCF, "ELV DCF7000", 0.405, Elv, plain(9600)),
        one(4, "WSDCF", DCF, "WS/DCF Receiver", 0.01, Schmid, plain(1200)),
        one(5, "RAWDCF_CONRAD", DCF, "RAW DCF77 CODE (Conrad DCF77 receiver module)", 0.292, Raw, plain(50)),
        one(6, "RAWDCF_TIMEBRICK", DCF, "RAW DCF77 CODE (TimeBrick)", 0.21, Raw, plain(50)),
        one(7, "GPS_MEINBERG", b"GPS", "Meinberg GPS receiver", 0.001968, Meinberg, plain(19200)),
        one(8, "RAWDCF_IGEL", DCF, "RAW DCF77 CODE (IGEL:clock)", 0.258, Raw, plain(1200)),
        one(9, "GPS_TAIP", b"GPS", "Trimble GPS (TAIP) receiver", 0.0, Taip, plain(4800)),
        one(10, "GPS_TSIP", b"GPS", "Trimble GPS (TSIP) receiver", 0.02, Tsip, ODD),
        one(12, "HOPF_6021", b"DCF", "HOPF 6021", 0.0, Hopf, plain(9600)),
        one(13, "COMPUTIME", b"DCF", "Diem's Computime receiver", 0.0, Computime, plain(9600)),
        power(one(14, "RAW_DCF77", DCF, "RAW DCF77 CODE (DTR SET/RTS CLR)", 0.258, Raw, plain(50)), true),
        one(15, "WHARTON400A", b"DCF", "WHARTON 400A Series clock", 0.001146, Wharton, EVEN),
        power(one(16, "RAW_DCF77", DCF, "RAW DCF77 CODE (DTR CLR/RTS SET)", 0.258, Raw, plain(50)), false),
        one(18, "GPS_MEINBERG", b"GPS", "Meinberg GPS receiver", 0.001968, Meinberg, plain(19200)),
        one(19, "RAWDCF_MOUSECLOCK", DCF, "RAW DCF77 CODE (Expert mouseCLOCK USB v2.0)", 0.425, Raw, plain(4800)),
        power(one(20, "RAW_DCF77", DCF, "RAW DCF77 CODE (DTR SET/RTS CLR @ 75 baud)", 0.258, Raw, plain(75)), true),
        power(one(21, "RAW_DCF77", DCF, "RAW DCF77 CODE (DTR CLR/RTS SET @ 75 baud)", 0.258, Raw, plain(75)), false),
        one(22, "MEINBERG_C51", DCF, "Meinberg DCF77 C51 or compatible", 0.01, Eager, SEVEN),
    ]
};
const EAGER_GPS: Receiver = Receiver {
    mode: 23,
    name: "GPS_MEINBERG",
    refid: b"GPS",
    device: "Meinberg GPS receiver",
    late: 0.001968,
    format: Format::Eager,
    line: plain(19200),
    signals: (None, None),
};

/// The receiver of a subtype. 128 more asks for its pulses.
pub(super) fn receiver(mode: u32) -> Option<&'static Receiver> {
    static ALL: [Receiver; 21] = RECEIVERS;
    static LAST: Receiver = EAGER_GPS;
    let mode = mode & !128;
    ALL.iter().chain([&LAST]).find(|receiver| receiver.mode == mode)
}
pub(super) fn unknown(mode: u32) -> String {
    let format = match mode & !128 {
        11 => "Radiocode RCC 8000",
        17 => "VARITEXT",
        24 => "SEL 240x",
        mode => return format!("generic: no receiver has the subtype {mode}"),
    };
    format!("generic: the text of the {format} is not supported")
}

/// How long a receiver that lost its signal is still right, in seconds.
const TRUST: i64 = 1800;

pub(super) struct Radio {
    receiver: &'static Receiver,
    trust: i64,
    bytes: Vec<u8>,
    mark: i64,
    /// When it last had its signal.
    synchronized: Option<i64>,
    pulses: Pulses,
    packets: Option<Tsip>,
}

/// How sure a receiver is of its time.
#[derive(Clone, Copy, PartialEq)]
enum Sure {
    Yes,
    /// It goes on by its own crystal.
    Alone,
    Never,
}

impl Radio {
    pub fn new(mode: u32, trust: Option<f64>) -> Self {
        let receiver = receiver(mode).expect("the subtype was checked");
        Self {
            receiver,
            trust: trust.map_or(TRUST, |seconds| seconds.clamp(0.0, 1e9) as i64) * NS,
            bytes: Vec::new(),
            mark: 0,
            synchronized: None,
            pulses: Pulses::default(),
            packets: (receiver.format == Format::Tsip).then(|| Tsip::new(Model::Sv6, 0.0)),
        }
    }
    fn found(&mut self, found: Option<(Civil, Sure, u8)>, at: i64, talk: &mut Talk) {
        let bytes = std::mem::take(&mut self.bytes);
        talk.line(&bytes);
        let (civil, sure, leap) = match found {
            Some((civil, sure, leap)) => (Some(civil), sure, leap),
            None => return talk.wrong(Wrong::Format),
        };
        if sure == Sure::Yes {
            self.synchronized = Some(at);
        }
        let eager = self.receiver.format == Format::Eager && self.synchronized.is_none();
        let lately = self.synchronized.is_some_and(|last| at - last <= self.trust);
        talk.judge(civil, sure == Sure::Yes || lately || eager, at, leap);
    }
    fn frame(&mut self, at: i64, talk: &mut Talk) {
        let text = &self.bytes[..];
        let found = match self.receiver.format {
            Format::Meinberg | Format::Eager => meinberg(text),
            Format::Elv => elv(text),
            Format::Schmid => schmid(text),
            Format::Taip => taip(text),
            Format::Hopf => hopf(text),
            Format::Computime => computime(text),
            _ => wharton(text),
        };
        self.found(found, at, talk);
    }
}
impl Driver for Radio {
    fn port(&self) -> SerialLine {
        self.receiver.line
    }
    fn signals(&self) -> (Option<bool>, Option<bool>) {
        self.receiver.signals
    }
    fn start(&mut self, talk: &mut Talk) {
        if self.receiver.format == Format::Taip {
            talk.out.extend(b">SRM;FR_FLAG=F;EC_FLAG=F<");
        }
    }
    fn second(&mut self, count: u64, talk: &mut Talk) {
        match self.receiver.format {
            Format::Schmid => talk.out.push(b's'),
            Format::Taip => talk.out.extend(b">QTM<"),
            _ => {}
        }
        if let Some(packets) = &mut self.packets {
            packets.second(count, talk);
        }
    }
    fn take(&mut self, byte: u8, at: i64, talk: &mut Talk) {
        if let Some(packets) = &mut self.packets {
            return packets.take(byte, at, talk);
        }
        // What the bytes of a time are between, and whether its second begins
        // with the first of them or with the last.
        let (first, last, late) = match self.receiver.format {
            Format::Raw => {
                if let Some((time, leap)) = self.pulses.add(byte, at) {
                    match time {
                        Some(time) => talk.time(time, at, leap, false),
                        None => talk.wrong(Wrong::Format),
                    }
                }
                if self.pulses.bits.len() == 1 && !self.pulses.shown.is_empty() {
                    talk.line(&pulses(&std::mem::take(&mut self.pulses.shown)));
                }
                return;
            }
            Format::Meinberg | Format::Eager | Format::Wharton => (Some(2), 3, false),
            Format::Hopf => (Some(2), 3, true),
            Format::Taip => (Some(b'>'), b'<', false),
            Format::Computime => (Some(b'T'), b'\n', false),
            Format::Elv => (None, b'\r', true),
            Format::Schmid | Format::Tsip => (None, 0xfc, false),
        };
        let byte = if self.receiver.line.seven { byte & 0x7f } else { byte };
        if first == Some(byte) || first.is_none() && self.bytes.is_empty() {
            self.bytes.clear();
            self.mark = at;
        }
        if byte == last {
            if self.bytes.first().is_some_and(|start| first.is_none_or(|first| first == *start)) {
                if first.is_some_and(|first| first < 32) {
                    self.bytes.remove(0);
                }
                let at = if late { at } else { self.mark };
                self.frame(at, talk);
            }
            self.bytes.clear();
        } else if self.bytes.len() < 200 {
            self.bytes.push(byte);
        }
    }
}
/// The bits of a minute as text.
fn pulses(bits: &[u8]) -> Vec<u8> {
    bits.iter().map(|bit| if *bit == 0 { b'-' } else { b'#' }).collect()
}

fn german(summer: bool) -> i64 {
    if summer { 7200 } else { 3600 }
}
/// dd.mm.yy
fn day(text: &[u8]) -> Option<(Year, Date)> {
    let [day, month, year] = clock(text, b'.')?;
    Some((Year::Two(year), Date::Month(month, day)))
}

/// "D:dd.mm.yy;T:w;U:hh.mm.ss;uvxy", "dd.mm.yy; w; hh:mm:ss; tuvxyza", and
/// "dd.mm.yy; w; hh:mm:ss; +uu:uu; uvxyzab; ..."
fn meinberg(text: &[u8]) -> Option<(Civil, Sure, u8)> {
    let parts: Vec<_> = text.split(|b| *b == b';').collect();
    let standard = text.starts_with(b"D:");
    let cut = |part: usize, start: usize| parts.get(part)?.get(start..);
    let (date, time, flags, zone);
    if standard {
        (date, time) = (day(cut(0, 2)?)?, clock(cut(2, 2)?, b'.')?);
        (flags, zone) = (cut(3, 0)?, None);
    } else {
        (date, time) = (day(cut(0, 0)?)?, clock(cut(2, 1)?, b':')?);
        let offset = cut(3, 1)?;
        if matches!(offset.first(), Some(b'+' | b'-')) {
            let [hours, minutes] = [number(offset.get(1..3)?)?, number(offset.get(4..6)?)?];
            let east = (hours * 60 + minutes) * 60;
            (flags, zone) = (cut(4, 1)?, Some(if offset[0] == b'-' { -east } else { east }));
        } else {
            (flags, zone) = (offset, None);
        }
    }
    let has = |at: usize, sign: u8| flags.get(at) == Some(&sign);
    let (never, alone, utc, summer, leap) = match (standard, zone) {
        (true, _) => (has(0, b'#'), has(1, b'*'), has(2, b'U'), has(2, b'S'), has(3, b'A')),
        (_, None) => (has(1, b'#'), has(2, b'*'), has(0, b'U'), has(3, b'S'), has(5, b'A')),
        // The star is of its place, which the time does not need.
        _ => (has(0, b'#'), false, false, false, has(4, b'A')),
    };
    let sure = if never { Sure::Never } else if alone { Sure::Alone } else { Sure::Yes };
    let east = zone.unwrap_or(if utc { 0 } else { german(summer) });
    let civil = Civil { east, ..Civil::new(date.0, date.1, time) };
    Some((civil, sure, u8::from(leap)))
}
/// YY-MM-DD-HH-MM-SS-FF
fn elv(text: &[u8]) -> Option<(Civil, Sure, u8)> {
    let parts: Vec<_> = text.trim_ascii().split(|b| *b == b'-').collect();
    let [year, month, day, hour, minute, second, flags] = parts[..] else { return None };
    let flags = u8::from_str_radix(std::str::from_utf8(flags).ok()?, 16).ok()?;
    let date = Date::Month(number(month)?, number(day)?);
    let time = [number(hour)?, number(minute)?, number(second)?];
    let civil = Civil { east: german(flags & 1 != 0), ..Civil::new(Year::Two(number(year)?), date, time) };
    Some((civil, if flags & 4 != 0 { Sure::Alone } else { Sure::Yes }, 0))
}
/// The bytes that the byte "s" asks for: hour, minute, second, and tenths; day, month, and
/// year; the state of the clock; that of the sender; and how long the crystal was alone.
fn schmid(b: &[u8]) -> Option<(Civil, Sure, u8)> {
    if b.len() != 10 {
        return None;
    }
    let of = |at: usize| i64::from(b[at]);
    let sure = match b[7] {
        3 => Sure::Yes,
        1 => Sure::Alone,
        _ => Sure::Never,
    };
    let date = Date::Month(of(5), of(4));
    let civil = Civil::new(Year::Two(of(6) % 100), date, [of(0), of(1), of(2)]);
    let nanos = (of(3) < 10).then_some(of(3) * NS / 10)?;
    let civil = Civil { nanos, east: german(b[8] >> 2 & 3 == 1), ..civil };
    Some((civil, sure, b[8] >> 4 & 1))
}
/// ">RTMhhmmssdddDDMMYYYYoodnnvrrrrr;*xx", as the numbers of the page have it.
fn taip(text: &[u8]) -> Option<(Civil, Sure, u8)> {
    let (body, sum) = text.split_at_checked(text.iter().rposition(|b| *b == b'*')? + 1)?;
    let own = body.iter().fold(0, |sum, byte| sum ^ byte);
    let told = u8::from_str_radix(std::str::from_utf8(sum).ok()?, 16).ok()?;
    let body = body.strip_prefix(b">RTM")?;
    if own != told || body.len() < 24 {
        return None;
    }
    let time = numbers(body, 2)?;
    let [day, month] = numbers(&body[9..], 2)?;
    let mut civil = Civil::new(Year::Full(number(&body[13..17])?), Date::Month(month, day), time);
    civil.nanos = number(&body[6..9])? * 1_000_000;
    // Without the difference between GPS and UTC, it is some seconds off.
    Some((civil, if body[22] == b'1' { Sure::Yes } else { Sure::Never }, 0))
}
/// sABHHMMSSDDMMYYnr, whose last byte comes when it is that time.
fn hopf(text: &[u8]) -> Option<(Civil, Sure, u8)> {
    let digit = |at: usize| (*text.get(at)? as char).to_digit(16);
    let (state, zone) = (digit(0)?, digit(1)?);
    let [hour, minute, second, day, month, year] = numbers(&text[2..], 2)?;
    let sure = match state >> 2 {
        0 => Sure::Never,
        1 => Sure::Alone,
        _ => Sure::Yes,
    };
    let civil = Civil::new(Year::Two(year), Date::Month(month, day), [hour, minute, second]);
    let east = if zone & 8 != 0 { 0 } else { german(state & 2 != 0) };
    Some((Civil { east, ..civil }, sure, 0))
}
/// T:YY:MM:MD:WD:HH:MM:SS
fn computime(text: &[u8]) -> Option<(Civil, Sure, u8)> {
    let text = text.trim_ascii_end();
    let all: Vec<_> = text.strip_prefix(b"T:")?.split(|b| *b == b':').map(number).collect();
    let [Some(year), Some(month), Some(day), Some(_), Some(hour), Some(minute), Some(second)] = all[..] else {
        return None;
    };
    let civil = Civil::new(Year::Two(year), Date::Month(month, day), [hour, minute, second]);
    Some((civil, Sure::Yes, 0))
}
/// ssmmhhDDMMYYS, with the units before the tens.
fn wharton(text: &[u8]) -> Option<(Civil, Sure, u8)> {
    let mut turned = text.get(..12).filter(|_| text.len() == 13)?.to_vec();
    turned.chunks_exact_mut(2).for_each(|pair| pair.swap(0, 1));
    let [second, minute, hour, day, month, year] = numbers(&turned, 2)?;
    let flags = text[12];
    // The time of Britain with MSF, and that of Germany with DCF77.
    let east = i64::from(flags & 1) * 3600 + i64::from(flags >> 1 & 1) * 3600;
    let civil = Civil::new(Year::Two(year), Date::Month(month, day), [hour, minute, second]);
    let sure = if flags & 4 != 0 { Sure::Yes } else { Sure::Alone };
    Some((Civil { east, ..civil }, sure, 0))
}

/// The pulses of DCF77, one a second but for the last of each minute.
#[derive(Default)]
struct Pulses {
    /// How many bits of each byte the pulse was long.
    bits: Vec<u8>,
    last: i64,
    /// The time at which this minute began.
    minute: Option<(i64, u8)>,
    shown: Vec<u8>,
}
impl Pulses {
    /// The time of this pulse, or nothing in it when the last minute made no sense.
    #[allow(clippy::type_complexity)]
    fn add(&mut self, byte: u8, at: i64) -> Option<(Option<i64>, u8)> {
        let gap = at - std::mem::replace(&mut self.last, at);
        let mut fault = false;
        if gap > 3 * NS / 2 {
            let bits = std::mem::take(&mut self.bits);
            let whole = gap < 5 * NS / 2 && (59..=60).contains(&bits.len());
            let bits = split(&bits);
            self.minute = whole.then(|| minute(&bits, at)).flatten();
            fault = whole && self.minute.is_none();
            self.shown = bits;
        } else if gap < NS / 2 || self.bits.len() > 60 {
            // Two pulses in one second are a bad signal.
            (self.minute, self.bits) = (None, Vec::new());
            return Some((None, 0));
        }
        self.bits.push(byte.trailing_zeros().min(8) as u8);
        if fault {
            return Some((None, 0));
        }
        let (start, leap) = self.minute?;
        Some((Some(start + (self.bits.len() as i64 - 1) * NS), leap))
    }
}
/// Which pulses are long. Each minute has a short one at its start and a long
/// one in front of the time.
fn split(bits: &[u8]) -> Vec<u8> {
    let (least, most) = (bits.iter().min().copied().unwrap_or(0), bits.iter().max().copied().unwrap_or(0));
    let middle = (least + most).div_ceil(2);
    bits.iter().map(|bit| u8::from(*bit >= middle && most > least)).collect()
}
/// The time at which the minute after these bits begins, and whether a second is added.
fn minute(b: &[u8], now: i64) -> Option<(i64, u8)> {
    let of = |at: usize, count: usize| -> i64 {
        const WORTH: [i64; 8] = [1, 2, 4, 8, 10, 20, 40, 80];
        b[at..at + count].iter().zip(WORTH).map(|(bit, worth)| i64::from(*bit) * worth).sum()
    };
    let even = |from: usize, to: usize| b[from..=to].iter().map(|bit| u32::from(*bit)).sum::<u32>() % 2 == 0;
    let good = b[0] == 0 && b[20] == 1 && b[17] != b[18] && even(21, 28) && even(29, 35) && even(36, 58);
    if !good || !(1..8).contains(&(of(42, 3))) {
        return None;
    }
    let date = Date::Month(of(45, 5), of(36, 6));
    let civil = Civil::new(Year::Two(of(50, 8)), date, [of(29, 6), of(21, 7), 0]);
    let time = Civil { east: german(b[17] == 1), ..civil }.resolve(now)?;
    Some((time, b[19]))
}
