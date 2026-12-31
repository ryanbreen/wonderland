//! Trimble's binary packets (TSIP), as the manuals of the ThunderBolt, the
//! Palisade, and the Copernicus II have them: DLE, a number, the data, DLE,
//! and ETX, where a DLE in the data comes twice, and all numbers have their
//! high byte first.
use super::{
    calendar::{unrolled, week, Civil, Date, Year, NS},
    text::plain,
    Driver, Talk, Wrong,
};
use bu_sys::timing::SerialLine;

const DLE: u8 = 0x10;
const ETX: u8 = 3;

/// The receivers by the subtypes of the trimble driver.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Model {
    Palisade,
    Praecis,
    Thunderbolt,
    Acutime,
    Smt,
    Ace,
    Copernicus,
    /// What the generic driver calls a receiver of TSIP, with firmware like
    /// that of the SVeeSix.
    Sv6,
}
impl Model {
    pub fn numbered(mode: u32) -> Option<Self> {
        Some(match mode {
            0 => Self::Palisade,
            1 => Self::Praecis,
            2 => Self::Thunderbolt,
            3 => Self::Acutime,
            5 => Self::Smt,
            6 => Self::Ace,
            7 => Self::Copernicus,
            _ => return None,
        })
    }
    fn line(self) -> SerialLine {
        match self {
            Self::Thunderbolt => plain(9600),
            Self::Copernicus => plain(38400),
            _ => SerialLine { parity: Some(true), ..plain(9600) },
        }
    }
    /// Whether it answers a pulse with the time at which that came.
    fn catches(self) -> bool {
        matches!(self, Self::Palisade | Self::Praecis | Self::Acutime)
    }
}

pub(super) struct Tsip {
    model: Model,
    /// The seconds for which a ThunderBolt is used that no longer has its signal.
    holdover: f64,
    /// Its own time by the packet AB, which counts once AC says how good it is.
    primary: Option<(Option<i64>, i64)>,
    packet: Vec<u8>,
    mark: i64,
    inside: bool,
    escaped: bool,
    /// The receiver said that it has the signal of satellites.
    fixes: bool,
    asked: bool,
}
impl Tsip {
    pub fn new(model: Model, holdover: f64) -> Self {
        let fixes = !matches!(model, Model::Ace | Model::Copernicus | Model::Sv6);
        Self {
            model,
            holdover,
            primary: None,
            packet: Vec::new(),
            mark: 0,
            inside: false,
            escaped: false,
            fixes,
            asked: false,
        }
    }
    fn send(talk: &mut Talk, packet: &[u8]) {
        talk.out.push(DLE);
        for byte in packet {
            talk.out.extend(std::iter::repeat_n(*byte, if *byte == DLE { 2 } else { 1 }));
        }
        talk.out.extend([DLE, ETX]);
    }
    fn packet(&mut self, end: i64, talk: &mut Talk) {
        let packet = std::mem::take(&mut self.packet);
        match packet[..] {
            [0x8f, 0xab, ..] if packet.len() == 18 => self.primary(&packet[1..], talk),
            [0x8f, 0xac, ..] if packet.len() >= 17 => self.supplemental(&packet[1..], end, talk),
            [0x8f, 0xad, ..] if packet.len() == 23 => self.event(&packet[1..], talk),
            [0x41, ..] if packet.len() == 11 => self.gps(&packet, end, talk),
            // The health of the receiver: 0 while it finds its place or the time.
            [0x46, state, _] => self.fixes = state == 0,
            _ => {}
        }
    }
    /// 8F-AB: the second that began before it.
    fn primary(&mut self, b: &[u8], talk: &mut Talk) {
        if !matches!(self.model, Model::Thunderbolt | Model::Smt) {
            return;
        }
        // UTC, for its time and its pulses, and neither unset nor made up.
        let good = b[9] & 0x1f == 3;
        let year = Year::Full(i64::from(u16::from_be_bytes([b[15], b[16]])));
        let of = |at: usize| i64::from(b[at]);
        let civil = Civil::new(year, Date::Month(of(14), of(13)), [of(12), of(11), of(10)]);
        talk.line(&shown(b));
        if b[9] & 3 != 3 {
            self.choose(talk);
        }
        self.primary = Some((civil.resolve(self.mark).map(unrolled).filter(|_| good), self.mark));
    }
    fn choose(&self, talk: &mut Talk) {
        // UTC for the time and the pulses, and a packet for each and for its state.
        Self::send(talk, &[0x8e, 0xa2, 3]);
        Self::send(talk, &[0x8e, 0xa5, 0, 5]);
    }
    /// 8F-AC: how good that second is.
    fn supplemental(&mut self, b: &[u8], end: i64, talk: &mut Talk) {
        let Some((time, mark)) = self.primary.take() else { return };
        let alone = u32::from_be_bytes([b[4], b[5], b[6], b[7]]);
        let critical = u16::from_be_bytes([b[8], b[9]]) & 0x1f;
        let minor = u16::from_be_bytes([b[10], b[11]]);
        let good = match (self.model, b[2]) {
            (_, 0) if b[12] == 0 => true,
            (Model::Thunderbolt, 2 | 3) => f64::from(alone) <= self.holdover,
            // It has only just lost its satellites.
            (Model::Thunderbolt, 0) => self.holdover > 0.0,
            _ => false,
        };
        let good = good && critical & 0xf == 0 && minor & 0x100 == 0;
        // The page of the driver has the delays of both, which are until the
        // first packet of the one and after the second of the other.
        let at = if self.model == Model::Smt { end } else { mark };
        match time {
            Some(time) if good => talk.time(time, at, u8::from(minor & 0x80 != 0), false),
            _ => talk.wrong(Wrong::Signal),
        }
    }
    /// 8F-AD: when the pulse came, by the receiver.
    fn event(&mut self, b: &[u8], talk: &mut Talk) {
        let fired = std::mem::take(&mut talk.fired);
        let count = u16::from_be_bytes([b[1], b[2]]);
        // Without a pulse of this host, it is one of those that it sends each second.
        if !self.model.catches() || fired == 0 || count == 0 && self.model != Model::Praecis {
            talk.fired = fired;
            return;
        }
        let part = f64::from_be_bytes(b[3..11].try_into().unwrap());
        let of = |at: usize| i64::from(b[at]);
        let year = Year::Full(i64::from(u16::from_be_bytes([b[16], b[17]])));
        let civil = Civil::new(year, Date::Month(of(15), of(14)), [of(11), of(12), of(13)]);
        let good = matches!(b[18], 0 | 1 | 13) && b[19] & 1 != 0;
        talk.line(&shown(b));
        let time = (0.0..1.0).contains(&part).then(|| civil.resolve(fired)).flatten().map(unrolled);
        match time {
            Some(time) if good => {
                talk.time(time + (part * NS as f64) as i64, fired, b[19] >> 5 & 1, false);
            }
            Some(_) => talk.wrong(Wrong::Signal),
            None => talk.wrong(Wrong::Date),
        }
    }
    /// 41: the week, the seconds in it, and how far GPS is ahead of UTC.
    fn gps(&mut self, b: &[u8], end: i64, talk: &mut Talk) {
        if !matches!(self.model, Model::Ace | Model::Copernicus | Model::Sv6) {
            return;
        }
        // The answer to a question counts, and not the packets of its own accord.
        if self.model != Model::Copernicus && !std::mem::take(&mut self.asked) {
            return;
        }
        let single = |at: usize| f64::from(f32::from_be_bytes(b[at..at + 4].try_into().unwrap()));
        let (seconds, ahead) = (single(1), single(7));
        let number = i64::from(i16::from_be_bytes([b[5], b[6]]));
        talk.line(&shown(b));
        let Some(time) = week(number, seconds).filter(|_| (0.0..1000.0).contains(&ahead)) else {
            return talk.wrong(Wrong::Format);
        };
        if ahead == 0.0 || !self.fixes {
            return talk.wrong(Wrong::Signal);
        }
        // The one that has the time ready says it of the whole second before.
        let time = if self.model == Model::Copernicus { time / NS * NS } else { time };
        talk.time(unrolled(time - ahead as i64 * NS), end, 0, false);
    }
}
/// The packet in base 16.
fn shown(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect::<Vec<_>>().join(" ").into_bytes()
}
impl Driver for Tsip {
    fn port(&self) -> SerialLine {
        self.model.line()
    }
    fn start(&mut self, talk: &mut Talk) {
        match self.model {
            Model::Thunderbolt | Model::Smt => self.choose(talk),
            _ => {}
        }
    }
    fn second(&mut self, _: u64, talk: &mut Talk) {
        match self.model {
            Model::Ace | Model::Sv6 => {
                if self.model == Model::Sv6 {
                    Self::send(talk, &[0x26]);
                }
                Self::send(talk, &[0x21]);
                self.asked = true;
            }
            model if model.catches() => talk.fire = true,
            _ => {}
        }
    }
    fn take(&mut self, byte: u8, at: i64, talk: &mut Talk) {
        if self.escaped {
            self.escaped = false;
            match byte {
                DLE if self.inside => self.add(DLE),
                ETX if self.inside => {
                    self.inside = false;
                    self.packet(at, talk);
                }
                // A new packet begins, also in the middle of one that lost its end.
                DLE | ETX => {}
                _ => {
                    (self.packet, self.inside) = (vec![byte], true);
                }
            }
        } else if byte == DLE {
            self.escaped = true;
            if !self.inside {
                self.mark = at;
            }
        } else if self.inside {
            self.add(byte);
        }
    }
}
impl Tsip {
    fn add(&mut self, byte: u8) {
        if self.packet.len() == 300 {
            (self.packet, self.inside) = (Vec::new(), false);
        } else {
            self.packet.push(byte);
        }
    }
}
