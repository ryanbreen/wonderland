//! Reference clocks: receivers at a serial port, a segment of shared memory
//! that another program fills, a device that notes pulses, and the clock of
//! this host itself. Each is a source as a server is, whose address is
//! 127.127.TYPE.UNIT and which is read instead of asked.
//!
//! A serial port has a thread of its own, which notes when each byte came. The
//! formats are in `text`, `radio`, and `tsip`, and know no ports.
mod calendar;
mod radio;
mod text;
#[cfg(test)]
mod tests;
mod tsip;

use bu_sys::{terminal::poll_inputs, timing::{modem_lines, serial_port, Pulses, Segment, SerialLine}};
use calendar::{unrolled, Civil, ERA, NS};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr},
    os::fd::AsFd,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Local = 1,
    Spectracom = 4,
    Generic = 8,
    Arbiter = 11,
    Nmea = 20,
    Pps = 22,
    Hpgps = 26,
    Shm = 28,
    Trimble = 29,
    Jjy = 40,
    Zyfer = 42,
}

/// What a driver is called, shows, and opens when no line says otherwise.
struct About {
    kind: Kind,
    name: &'static str,
    refid: &'static [u8],
    precision: i8,
    path: &'static str,
    device: &'static str,
}
const KINDS: [About; 11] = {
    const fn about(
        kind: Kind,
        name: &'static str,
        refid: &'static [u8],
        precision: i8,
        path: &'static str,
        device: &'static str,
    ) -> About {
        About { kind, name, refid, precision, path, device }
    }
    [
        about(Kind::Local, "local", b"LOCL", 0, "", "Undisciplined local clock"),
        about(Kind::Spectracom, "spectracom", b"GPS", -13, "/dev/spectracom", "Spectracom GPS Receiver"),
        about(Kind::Generic, "generic", b"DCFa", -23, "/dev/refclock-", ""),
        about(Kind::Arbiter, "arbiter", b"GPS", -20, "/dev/gps", "Arbiter 1088A/B GPS Receiver"),
        about(Kind::Nmea, "nmea", b"GPS", -9, "/dev/gps", "NMEA GPS Clock"),
        about(Kind::Pps, "pps", b"PPS", -20, "/dev/pps", "PPS Clock Discipline"),
        about(Kind::Hpgps, "hpgps", b"GPS", -10, "/dev/hpgps", "HP GPS Time and Frequency Reference Receiver"),
        about(Kind::Shm, "shm", b"SHM", -20, "", "SHM/Shared memory interface"),
        about(Kind::Trimble, "trimble", b"GPS", -20, "/dev/trimble", "Trimble GPS receiver"),
        about(Kind::Jjy, "jjy", b"JJY", -3, "/dev/jjy", "JJY Receiver"),
        about(Kind::Zyfer, "zyfer", b"GPS", -20, "/dev/zyfer", "Zyfer GPStarplus"),
    ]
};
/// Drivers of other builds of the original, which have a number too.
const OTHERS: [(&str, u8); 4] = [("truetime", 5), ("modem", 18), ("oncore", 30), ("gpsd", 46)];

impl Kind {
    fn about(self) -> &'static About {
        KINDS.iter().find(|about| about.kind == self).expect("each kind is in the list")
    }
    pub fn named(name: &str) -> Option<Self> {
        KINDS.iter().find(|about| about.name.eq_ignore_ascii_case(name)).map(|about| about.kind)
    }
    pub fn numbered(number: u8) -> Option<Self> {
        KINDS.iter().find(|about| about.kind as u8 == number).map(|about| about.kind)
    }
}
/// Whether another build of the original has a driver of this name.
pub(super) fn is_elsewhere(name: &str) -> bool {
    OTHERS.iter().any(|(other, _)| other.eq_ignore_ascii_case(name))
}

/// What a refclock line and the fudge lines after it say.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Device {
    pub kind: Kind,
    pub unit: u8,
    pub mode: u32,
    pub path: Option<PathBuf>,
    pub pulses: Option<PathBuf>,
    pub baud: Option<u32>,
    pub fudge: Fudge,
}
/// What a fudge line can change, where nothing is what the driver has.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Fudge {
    pub flags: [Option<bool>; 4],
    pub first: Option<f64>,
    /// The eras of GPS that a g or G after the number adds.
    pub eras: i64,
    pub second: Option<f64>,
    pub stratum: Option<u8>,
    pub refid: Option<[u8; 4]>,
}
impl Fudge {
    pub fn add(&mut self, other: &Self) {
        for (own, new) in self.flags.iter_mut().zip(other.flags) {
            *own = new.or(*own);
        }
        if other.first.is_some() {
            (self.first, self.eras) = (other.first, other.eras);
        }
        self.second = other.second.or(self.second);
        self.stratum = other.stratum.or(self.stratum);
        self.refid = other.refid.or(self.refid);
    }
    /// A number of seconds that can have letters after it: 0.12 or 0.12g.
    pub fn time(&mut self, word: &str) -> bool {
        let number = word.trim_end_matches(['g', 'G']);
        let Some(value) = number.parse::<f64>().ok().filter(|v| v.is_finite() && v.abs() < 1e9) else {
            return false;
        };
        let eras = word[number.len()..].bytes().map(|b| if b == b'g' { 1 } else { 8 }).sum::<i64>();
        (self.first, self.eras) = (Some(value), eras);
        eras < 100
    }
    pub fn flag(&self, number: usize) -> bool {
        self.flags[number - 1].unwrap_or(false)
    }
}

impl Device {
    pub fn new(kind: Kind, unit: u8) -> Self {
        Self { kind, unit, mode: 0, path: None, pulses: None, baud: None, fudge: Fudge::default() }
    }
    /// The address that stands for it: 127.127.TYPE.UNIT.
    pub fn address(&self) -> SocketAddr {
        SocketAddr::new(Ipv4Addr::new(127, 127, self.kind as u8, self.unit).into(), 123)
    }
    /// The name of statistics and of ntpq, such as NMEA(0).
    pub fn label(&self) -> String {
        format!("{}({})", self.name(), self.unit)
    }
    pub fn name(&self) -> String {
        match self.receiver() {
            Some(receiver) => receiver.name.into(),
            None => self.kind.about().name.to_ascii_uppercase(),
        }
    }
    fn receiver(&self) -> Option<&'static radio::Receiver> {
        (self.kind == Kind::Generic).then(|| radio::receiver(self.mode)).flatten()
    }
    pub fn text(&self) -> &'static str {
        self.receiver().map_or(self.kind.about().device, |receiver| receiver.device)
    }
    /// The highest priority is a stratum of 0, which this host adds one to.
    pub fn stratum(&self) -> u8 {
        self.fudge.stratum.unwrap_or(if self.kind == Kind::Local { 5 } else { 0 })
    }
    pub fn refid(&self) -> [u8; 4] {
        self.fudge.refid.unwrap_or_else(|| {
            let own = self.receiver().map_or(self.kind.about().refid, |receiver| receiver.refid);
            let mut four = [0; 4];
            four[..own.len()].copy_from_slice(own);
            four
        })
    }
    /// What time1 is with no line about it.
    pub fn first(&self) -> f64 {
        self.fudge.first.unwrap_or(self.receiver().map_or(0.0, |receiver| receiver.late))
    }
    /// Why it cannot be used, which stops the start.
    pub fn check(&self) -> Result<(), String> {
        let name = self.kind.about().name;
        match self.kind {
            Kind::Generic if self.receiver().is_none() => Err(radio::unknown(self.mode)),
            Kind::Trimble if tsip::Model::numbered(self.mode).is_none() => {
                Err(format!("{name}: no receiver has the subtype {}", self.mode))
            }
            Kind::Jjy if text::Jjy::line(self.mode).is_none() => {
                Err(format!("{name}: no receiver has the subtype {}", self.mode))
            }
            _ => Ok(()),
        }
    }
    fn port(&self) -> PathBuf {
        let own = || format!("{}{}", self.kind.about().path, self.unit).into();
        self.path.clone().unwrap_or_else(own)
    }
    /// The device that notes the pulses which make a receiver's seconds
    /// sharper, if they are asked for.
    fn pulse_port(&self) -> Option<PathBuf> {
        let (wanted, own) = match self.kind {
            Kind::Pps => (true, "/dev/pps"),
            Kind::Nmea => (self.fudge.flag(1), "/dev/gpspps"),
            Kind::Spectracom => (self.fudge.flag(1), "/dev/pps"),
            Kind::Generic => (self.mode & 128 != 0, "/dev/refclockpps-"),
            _ => return None,
        };
        let named = self.pulses.clone().or(self.path.clone().filter(|_| self.kind == Kind::Pps));
        wanted.then(|| named.unwrap_or_else(|| format!("{own}{}", self.unit).into()))
    }
    fn driver(&self) -> Option<Box<dyn Driver>> {
        let fudge = &self.fudge;
        Some(match self.kind {
            Kind::Local | Kind::Shm | Kind::Pps => return None,
            Kind::Spectracom => Box::new(text::Spectracom::default()),
            Kind::Generic => {
                let trust = fudge.second.filter(|_| fudge.flag(1));
                Box::new(radio::Radio::new(self.mode, trust))
            }
            Kind::Arbiter => Box::new(text::Arbiter::new(fudge.flag(4))),
            Kind::Nmea => Box::new(text::Nmea::new(self.mode)),
            Kind::Hpgps => Box::new(text::Hpgps::new(self.mode)),
            Kind::Trimble => {
                let model = tsip::Model::numbered(self.mode).expect("the subtype was checked");
                Box::new(tsip::Tsip::new(model, fudge.second.unwrap_or(0.0)))
            }
            Kind::Jjy => Box::new(text::Jjy::new(self.mode.max(1), fudge.flag(1))),
            Kind::Zyfer => Box::new(text::Zyfer::default()),
        })
    }
}

/// What a receiver can say instead of a time: the clock events of RFC 9327.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wrong {
    Silent = 1,
    Format,
    Signal = 4,
    Date,
    Time,
}
const EVENTS: [&str; 7] = [
    "clk_unspec",
    "clk_no_reply",
    "clk_bad_format",
    "clk_fault",
    "clk_bad_signal",
    "clk_bad_date",
    "clk_bad_time",
];

/// How one receiver talks. Times are nanoseconds since 1970 by the clock of
/// this host, which is what the receiver is compared with.
trait Driver: Send {
    fn port(&self) -> SerialLine;
    /// DTR and RTS, where a receiver has its power from them.
    fn signals(&self) -> (Option<bool>, Option<bool>) {
        (None, None)
    }
    /// The port is open.
    fn start(&mut self, _: &mut Talk) {}
    /// ntpd is about to use what came.
    fn poll(&mut self, _: &mut Talk) {}
    /// Once a second, with the number of seconds before it.
    fn second(&mut self, _: u64, _: &mut Talk) {}
    fn take(&mut self, byte: u8, at: i64, talk: &mut Talk);
}

/// What a thread tells the daemon.
#[derive(Debug, PartialEq)]
enum Word {
    /// How far the true time is after the one of this host in nanoseconds,
    /// whether a leap second comes, and whether that is the scale of GPS.
    Time(i64, u8, bool),
    /// The last thing that the receiver said.
    Line(Vec<u8>),
    /// A line for clockstats.
    Said(String),
    Wrong(Wrong),
    Count(usize),
    /// The port failed, or came back.
    Port(Option<String>),
}
/// What a driver does while it reads.
struct Talk {
    words: Sender<Word>,
    /// Bytes for the receiver.
    out: Vec<u8>,
    /// Give a pulse, and the time at which that was done.
    fire: bool,
    fired: i64,
}
impl Talk {
    fn new(words: Sender<Word>) -> Self {
        Self { words, out: Vec::new(), fire: false, fired: 0 }
    }
    /// The daemon ends the thread when it goes, so nobody misses a word.
    fn tell(&self, word: Word) {
        let _ = self.words.send(word);
    }
    fn count(&self, what: usize) {
        self.tell(Word::Count(what));
    }
    fn line(&self, bytes: &[u8]) {
        self.tell(Word::Line(bytes[..bytes.len().min(MOST)].to_vec()));
    }
    fn said(&self, text: String) {
        self.tell(Word::Said(text));
    }
    fn wrong(&self, what: Wrong) {
        self.tell(Word::Wrong(what));
    }
    /// It was `time` when this host had `at`.
    fn time(&self, time: i64, at: i64, leap: u8, gps: bool) {
        self.tell(Word::Time(time.saturating_sub(at), leap, gps));
    }
    /// The same of a date that is read, or is not, from a receiver that is
    /// good, or is not.
    fn judge(&self, civil: Option<Civil>, good: bool, at: i64, leap: u8) {
        self.scaled(civil, good, at, leap, false);
    }
    fn scaled(&self, civil: Option<Civil>, good: bool, at: i64, leap: u8, gps: bool) {
        match civil.map(|civil| civil.resolve(at)) {
            None => self.wrong(Wrong::Format),
            Some(None) => self.wrong(Wrong::Date),
            Some(Some(_)) if !good => self.wrong(Wrong::Signal),
            Some(Some(time)) => self.time(unrolled(time), at, leap, gps),
        }
    }
}
/// The most bytes of a line that are kept.
const MOST: usize = 128;

/// Bytes as text, for people and for ntpq, which shows them in double quotes.
fn shown(bytes: &[u8]) -> String {
    let one = |byte: &u8| match byte {
        b' ' | b'!' | b'#'..=b'[' | b']'..=b'~' => char::from(*byte).to_string(),
        _ => format!("\\x{byte:02x}"),
    };
    bytes.iter().map(one).collect()
}
fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_nanos() as i64)
}

/// A serial port, and what is needed to open it again: a receiver on USB can
/// be pulled out and put back.
struct Port {
    path: PathBuf,
    how: SerialLine,
    signals: (Option<bool>, Option<bool>),
    /// The byte that is the pulse, where the line for data gives it.
    by_data: bool,
}
impl Port {
    fn open(&self) -> io::Result<File> {
        let file = serial_port(&self.path, self.how)?;
        if self.signals != (None, None) {
            // A port that has no such lines may still have a receiver.
            let _ = modem_lines(file.as_fd(), self.signals.0, self.signals.1);
        }
        Ok(file)
    }
    /// The same for a port that is gone. The error is only for the first time that it is of its
    /// kind: a device can come back and be out of reach for the account of -u.
    fn again(&self, told: &mut Vec<io::ErrorKind>) -> Result<File, Option<String>> {
        self.open().map_err(|e| {
            let new = !told.contains(&e.kind());
            told.extend(new.then_some(e.kind()));
            let name = bu_quote::locale(self.path.as_os_str());
            new.then(|| format!("{name}: {}", bu_diag::file_error(&e)))
        })
    }
    fn fire(&self, file: &mut File) -> io::Result<i64> {
        if self.by_data {
            let at = unix_now();
            file.write_all(&[0xff])?;
            return Ok(at);
        }
        modem_lines(file.as_fd(), None, Some(true))?;
        let at = unix_now();
        modem_lines(file.as_fd(), None, Some(false))?;
        Ok(at)
    }
}

/// Between two tries to open a port that failed.
const AGAIN: Duration = Duration::from_secs(5);
/// How long an order of the daemon can wait.
const LONGEST: Duration = Duration::from_millis(250);

/// The thread of one port. It ends when the daemon lets go of `orders`.
fn listen(
    mut driver: Box<dyn Driver>,
    port: &Port,
    first: io::Result<File>,
    words: Sender<Word>,
    orders: &Receiver<()>,
) {
    let mut talk = Talk::new(words);
    // Who opened it first has told that error.
    let (mut file, mut told) = match first {
        Ok(file) => (Some(file), Vec::new()),
        Err(e) => (None, vec![e.kind()]),
    };
    loop {
        if let Some(file) = &mut file {
            match serve(&mut *driver, port, file, &mut talk, orders) {
                Ok(()) => return,
                Err(e) => talk.tell(Word::Port(Some(bu_diag::file_error(&e)))),
            }
        }
        // An order, which can come more often than that, does not begin the wait again.
        let mut end = Instant::now() + AGAIN;
        loop {
            match orders.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Err(RecvTimeoutError::Disconnected) => return,
                Ok(()) => continue,
                Err(RecvTimeoutError::Timeout) => end = Instant::now() + AGAIN,
            }
            match port.again(&mut told) {
                Ok(new) => {
                    file = Some(new);
                    told.clear();
                    talk.tell(Word::Port(None));
                    break;
                }
                Err(Some(why)) => talk.tell(Word::Port(Some(why))),
                Err(None) => {}
            }
        }
    }
}
fn serve(
    driver: &mut dyn Driver,
    port: &Port,
    file: &mut File,
    talk: &mut Talk,
    orders: &Receiver<()>,
) -> io::Result<()> {
    let mut bytes = [0; 512];
    // What came before this was at another time.
    for _ in 0..1000 {
        if !matches!(file.read(&mut bytes), Ok(1..)) {
            break;
        }
    }
    driver.start(talk);
    let (mut next, mut count) = (Instant::now(), 0);
    loop {
        match orders.try_recv() {
            Ok(()) => driver.poll(talk),
            Err(TryRecvError::Disconnected) => return Ok(()),
            Err(TryRecvError::Empty) => {}
        }
        let now = Instant::now();
        if now >= next {
            driver.second(count, talk);
            count += 1;
            next = now + Duration::from_secs(1);
        }
        if std::mem::take(&mut talk.fire) {
            talk.fired = port.fire(file)?;
        }
        if !talk.out.is_empty() {
            match file.write(&talk.out) {
                Ok(done) => drop(talk.out.drain(..done)),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => talk.out.truncate(1024),
                Err(e) => return Err(e),
            }
        }
        let wait = next.saturating_duration_since(now).min(LONGEST);
        if !poll_inputs(&[file.as_fd()], wait.as_millis() as i32 + 1)?[0] {
            continue;
        }
        match file.read(&mut bytes) {
            // The other side hung up.
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => {
                let at = unix_now();
                bytes[..count].iter().for_each(|byte| driver.take(*byte, at, talk));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
}

enum Input {
    /// The clock of this host, which is always right by itself.
    Own,
    Shared(Segment),
    Port { words: Receiver<Word>, orders: Sender<()> },
    /// Pulses alone, or nothing as they cannot be read.
    None,
}

/// A reference clock that is in use.
pub(super) struct Unit {
    pub device: Device,
    input: Input,
    pulses: Option<Pulses>,
    /// The number of the last pulse.
    pulse: Option<u32>,
    samples: Vec<Heard>,
    /// What the receiver said last.
    pub line: Vec<u8>,
    pub polls: u64,
    pub silent: u64,
    pub format: u64,
    pub data: u64,
    pub events: u8,
    pub event: u8,
    /// What it said since the last poll that was wrong.
    wrong: Option<Wrong>,
    /// Counters of clockstats, which begin again with each poll.
    tallies: [u32; 6],
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Heard {
    offset: f64,
    leap: u8,
}
/// What a poll of a clock gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Measured {
    pub offset: f64,
    /// How much the samples differ.
    pub jitter: f64,
    pub leap: u8,
}
/// What is to be told after a clock was read: lines for clockstats, and
/// messages for the log.
#[derive(Default)]
pub(super) struct News {
    pub said: Vec<String>,
    pub log: Vec<String>,
}

/// The samples of one interval that are kept.
const ROOM: usize = 64;
/// The number under which shared memory of the unit 0 is known.
const SHARED: u32 = 0x4e54_5030;
/// The seconds that GPS is ahead of UTC since 2017.
const AHEAD: i64 = 18;

impl Unit {
    /// Open what the device needs. What fails is said, and tried again where
    /// that can help.
    pub fn open(device: Device) -> (Self, Vec<String>) {
        let mut faults = Vec::new();
        let label = device.label();
        let mut fault = |path: &Path, e: &io::Error| {
            let name = bu_quote::locale(path.as_os_str());
            faults.push(format!("{label}: {name}: {}", bu_diag::file_error(e)));
        };
        let pulses = device.pulse_port().and_then(|path| {
            let opened = Pulses::open(&path, device.fudge.flag(2));
            opened.map_err(|e| fault(&path, &e)).ok()
        });
        let input = match device.driver() {
            Some(driver) => {
                let mut how = driver.port();
                how.baud = device.baud.unwrap_or(how.baud);
                let (path, signals) = (device.port(), driver.signals());
                let port = Port { path, how, signals, by_data: device.fudge.flag(3) };
                let file = port.open().inspect_err(|e| fault(&port.path, e));
                let ((tell, words), (orders, told)) = (mpsc::channel(), mpsc::channel());
                std::thread::spawn(move || listen(driver, &port, file, tell, &told));
                Input::Port { words, orders }
            }
            None if device.kind == Kind::Local => Input::Own,
            None if device.kind == Kind::Shm => {
                // Others than root can write the ones from 2 on.
                let private = device.unit < 2 && device.mode & 1 == 0;
                let key = SHARED + u32::from(device.unit);
                match Segment::attach(key, 96, if private { 0o600 } else { 0o666 }) {
                    Ok(segment) => Input::Shared(segment),
                    Err(e) => {
                        fault(Path::new(&format!("shared memory {key:#x}")), &e);
                        Input::None
                    }
                }
            }
            None => Input::None,
        };
        let unit = Self {
            device,
            input,
            pulses,
            pulse: None,
            samples: Vec::new(),
            line: Vec::new(),
            polls: 0,
            silent: 0,
            format: 0,
            data: 0,
            events: 0,
            event: 0,
            wrong: None,
            tallies: [0; 6],
        };
        (unit, faults)
    }

    /// Take what came since the last time, which is done each second. `tai`
    /// is how far International Atomic Time is ahead of UTC, or 0.
    pub fn hear(&mut self, tai: i32) -> News {
        let mut news = News::default();
        let words: Vec<_> = match &self.input {
            Input::Port { words, .. } => words.try_iter().take(4096).collect(),
            _ => Vec::new(),
        };
        for word in words {
            match word {
                Word::Time(offset, leap, gps) => {
                    let ahead = if tai > 19 { i64::from(tai) - 19 } else { AHEAD };
                    self.add(offset - if gps { ahead * NS } else { 0 }, leap);
                }
                Word::Line(line) => self.line = line,
                Word::Said(text) => news.said.push(text),
                Word::Wrong(what) => self.note(what),
                Word::Count(which) => self.tallies[which] += 1,
                Word::Port(what) => {
                    let what = what.unwrap_or_else(|| "open again".into());
                    news.log.push(format!("{}: {what}", self.device.label()));
                }
            }
        }
        match &self.input {
            Input::Own => self.add(0, 0),
            Input::Shared(_) => self.share(),
            Input::None if self.device.kind == Kind::Pps => {
                if let Some((number, at)) = self.newest() {
                    if self.pulse.replace(number) != Some(number) {
                        // It says when a second begins, and not which.
                        let whole = (at + NS / 2).div_euclid(NS) * NS;
                        self.push(whole - at + nanos(self.device.first()), 0);
                    }
                }
            }
            _ => {}
        }
        news
    }
    /// The number and the time of the last pulse.
    fn newest(&self) -> Option<(u32, i64)> {
        let (number, seconds, rest) = self.pulses.as_ref()?.last().ok()??;
        Some((number, seconds.checked_mul(NS)?.checked_add(i64::from(rest))?))
    }
    fn note(&mut self, what: Wrong) {
        match what {
            Wrong::Format => self.format += 1,
            _ => self.data += 1,
        }
        self.wrong = Some(what);
    }
    fn push(&mut self, offset: i64, leap: u8) {
        if self.samples.len() == ROOM {
            self.samples.remove(0);
        }
        self.samples.push(Heard { offset: offset as f64 / NS as f64, leap });
    }
    /// A time with the corrections of the fudge line, and by the pulse that
    /// belongs to it if there is one.
    fn add(&mut self, offset: i64, leap: u8) {
        let kind = self.device.kind;
        let (first, second) = (self.device.first(), self.device.fudge.second.unwrap_or(0.0));
        let paired = matches!(kind, Kind::Nmea | Kind::Spectracom);
        let offset = offset
            .saturating_add(nanos(if paired { second } else { first }))
            .saturating_add(self.device.fudge.eras.saturating_mul(ERA * NS));
        let more = match kind {
            Kind::Generic if !self.device.fudge.flag(1) => second,
            Kind::Generic => 0.0,
            _ => first,
        };
        let Some((number, at)) = self.newest() else { return self.push(offset, leap) };
        let Some(there) = at.checked_add(offset) else { return };
        let whole = (there + NS / 2).div_euclid(NS) * NS;
        if (whole - there).abs() < 2 * NS / 5 && self.pulse.replace(number) != Some(number) {
            self.tallies[5] += 1;
            self.push(whole - at + nanos(more), leap);
        } else {
            self.push(offset, leap);
        }
    }
    /// The segment that ntpsec's page about the driver shm describes, whose
    /// numbers are as wide as those of C here.
    fn share(&mut self) {
        let Input::Shared(all) = &self.input else { return };
        let long = |word: usize| i64::from(all.get(word)) | i64::from(all.get(word + 1)) << 32;
        self.tallies[0] += 1;
        let (mode, before) = (all.get(0), all.get(1));
        all.fence();
        let (seconds, received) = (long(2), long(6));
        let (micro, micro_received) = (all.get(4), all.get(8));
        let (nano, nano_received) = (all.get(13), all.get(14));
        let (leap, valid) = (all.get(9), all.get(12));
        all.fence();
        let after = all.get(1);
        if valid == 0 {
            self.tallies[2] += 1;
            return;
        }
        // Whoever writes gets to know that it was read.
        all.set(12, 0);
        all.set(1, after.wrapping_add(1));
        if mode == 1 && before != after {
            self.tallies[4] += 1;
            return;
        }
        // Old writers know nothing of nanoseconds.
        let time = |seconds: i64, micro: u32, nano: u32| {
            let part = if nano / 1000 == micro { nano } else { micro.checked_mul(1000)? };
            let part = Some(i64::from(part)).filter(|part| *part < NS)?;
            seconds.checked_mul(NS)?.checked_add(part)
        };
        let both = time(seconds, micro, nano).zip(time(received, micro_received, nano_received));
        self.line = format!("{seconds}.{nano:09}").into_bytes();
        let offset = both.and_then(|(time, at)| {
            let new = (unix_now().checked_sub(at)?).abs() < 5 * NS;
            let offset = time.checked_sub(at).filter(|_| new && mode < 2 && leap < 4)?;
            // Far more than a clock can be wrong is a fault of the writer.
            let most = self.device.fudge.second.unwrap_or(4.0 * 3600.0);
            (!self.device.fudge.flag(1) || offset.abs() < nanos(most)).then_some(offset)
        });
        match offset {
            Some(_) if leap == 3 => self.note(Wrong::Signal),
            Some(offset) => {
                self.tallies[1] += 1;
                self.add(offset, leap as u8);
            }
            None => {
                self.tallies[3] += 1;
                self.note(Wrong::Time);
            }
        }
    }
    /// Whether something was heard since the last poll.
    pub fn is_ready(&self) -> bool {
        !self.samples.is_empty()
    }
    /// The clock of this host was set, so what was heard is worth nothing.
    pub fn forget(&mut self) {
        self.hear(0);
        self.samples.clear();
    }
    /// The samples since the last poll as one, and the line for clockstats.
    /// Those that are farthest from the middle are left out, two of five.
    pub fn gather(&mut self) -> (Option<Measured>, Option<String>) {
        self.polls += 1;
        if let Input::Port { orders, .. } = &self.input {
            let _ = orders.send(());
        }
        let mut all = std::mem::take(&mut self.samples);
        let leap = all.last().map_or(0, |last| last.leap);
        all.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        let mut kept = &all[..];
        while kept.len() > (all.len() * 3).div_ceil(5) {
            let middle = kept[kept.len() / 2].offset;
            let low = middle - kept[0].offset > kept[kept.len() - 1].offset - middle;
            kept = if low { &kept[1..] } else { &kept[..kept.len() - 1] };
        }
        let measured = (!kept.is_empty()).then(|| {
            let count = kept.len() as f64;
            let offset = kept.iter().map(|heard| heard.offset).sum::<f64>() / count;
            let square: f64 = kept.iter().map(|heard| (heard.offset - offset).powi(2)).sum();
            Measured { offset, jitter: (square / count).sqrt(), leap }
        });
        let wrong = std::mem::take(&mut self.wrong);
        let event = match measured {
            Some(_) => 0,
            None => {
                self.silent += u64::from(wrong.is_none());
                wrong.unwrap_or(Wrong::Silent) as u8
            }
        };
        if event != self.event {
            (self.event, self.events) = (event, (self.events + 1).min(15));
        }
        let tallies = std::mem::take(&mut self.tallies);
        let fudge = &self.device.fudge;
        let hidden = fudge.flag(4) && self.device.kind == Kind::Nmea;
        let line = if hidden { text::hidden(&self.line) } else { self.line.clone() };
        let line = match self.device.kind {
            Kind::Shm if fudge.flag(4) => tallies[..5].iter().map(|n| format!(" {n:3}")).collect(),
            Kind::Local | Kind::Shm | Kind::Pps => return (measured, None),
            Kind::Nmea if self.device.mode & 0x10000 != 0 => {
                let [total, used, lost, bad, other, pulses] = tallies;
                format!(" {}  {total} {used} {lost} {bad} {other} {pulses}", shown(&line))
            }
            _ if line.is_empty() => return (measured, None),
            _ => format!(" {}", shown(&line)),
        };
        (measured, Some(line))
    }
    /// Its state in the words of RFC 9327: how many events, and the last one.
    pub fn status(&self) -> u16 {
        u16::from(self.events) << 4 | u16::from(self.event)
    }
    pub fn state(&self) -> &'static str {
        EVENTS[usize::from(self.event)]
    }
    /// The last thing that it said, as ntpq shows it.
    pub fn timecode(&self) -> String {
        let hidden = self.device.fudge.flag(4) && self.device.kind == Kind::Nmea;
        shown(&if hidden { text::hidden(&self.line) } else { self.line.clone() })
    }
    /// How precise its times are, where that is not as this host can tell them.
    pub fn precision(&self) -> Option<i8> {
        let own = self.device.kind.about().precision;
        (!matches!(self.device.kind, Kind::Local | Kind::Generic)).then_some(own)
    }
}
fn nanos(seconds: f64) -> i64 {
    (seconds * NS as f64) as i64
}
