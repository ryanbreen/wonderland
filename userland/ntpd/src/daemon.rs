//! The daemon: it asks its servers, keeps the clock, and answers others.
use crate::{
    access::{self, Access, Rate, Recent},
    clocks::{Fudge, Kind, Unit},
    config::{self, Command, Counters, Number, Secure, Source, Statistic, Switch, Target},
    discipline::{Action, Clock, Limits, Loop, State},
    ke::{self, Gain, Giver, Question},
    keys::Keys,
    leap::{self, Leaps},
    log::Log,
    net::{Arrival, Net},
    nts::{self, Jar, Reading},
    packet::{refid, Packet, CONTROL, HEADER, SERVER},
    peer::{flash, Event, Peer, KNOWN, PHI},
    stamp::{exp2, Stamp},
    stats::Statistics,
    system::{self, Rules},
};
use bu_sys::signal;
use std::{
    io,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The events of the system, as RFC 9327 numbers them.
#[derive(Clone, Copy)]
pub(super) enum Happening {
    FrequencySet = 2,
    Spike = 3,
    FrequencyMode = 4,
    ClockSync = 5,
    Restart = 6,
    PanicStop = 7,
    NoPeer = 8,
    LeapArmed = 9,
    LeapDisarmed = 10,
    ClockStep = 12,
    Tai = 14,
}
impl Happening {
    fn name(self) -> &'static str {
        match self {
            Self::FrequencySet => "freq_set",
            Self::Spike => "spike_detect",
            Self::FrequencyMode => "freq_mode",
            Self::ClockSync => "clock_sync",
            Self::Restart => "restart",
            Self::PanicStop => "panic_stop",
            Self::NoPeer => "no_sys_peer",
            Self::LeapArmed => "leap_armed",
            Self::LeapDisarmed => "leap_disarmed",
            Self::ClockStep => "clock_step",
            Self::Tai => "TAI",
        }
    }
}

/// What this host tells others about its time.
pub(super) struct System {
    pub leap: u8,
    pub stratum: u8,
    pub root_delay: f64,
    root_dispersion: f64,
    pub refid: [u8; 4],
    pub reference: Stamp,
    /// The server that is followed.
    pub peer: Option<u16>,
    pub offset: f64,
    pub jitter: f64,
    updated: f64,
    /// The time of the last sample that moved the clock.
    used: f64,
    pub event: u8,
    pub events: u8,
}
impl System {
    fn new() -> Self {
        Self {
            leap: 3,
            stratum: 16,
            root_delay: 0.0,
            root_dispersion: 0.0,
            refid: *b"INIT",
            reference: Stamp(0),
            peer: None,
            offset: 0.0,
            jitter: 0.0,
            updated: f64::NEG_INFINITY,
            used: f64::NEG_INFINITY,
            event: 0,
            events: 0,
        }
    }
    pub fn dispersion(&self, now: f64) -> f64 {
        match self.reference.is_zero() {
            true => 0.0,
            false => self.root_dispersion + PHI * (now - self.updated),
        }
    }
}

/// The counters of `ntpq -c sysstats`.
#[derive(Clone, Default)]
pub(super) struct Served {
    pub received: u64,
    pub current: u64,
    pub older: u64,
    pub first: u64,
    pub first_client: u64,
    pub first_zero: u64,
    pub first_symmetric: u64,
    pub malformed: u64,
    pub bad_auth: u64,
    pub declined: u64,
    pub restricted: u64,
    pub limited: u64,
    pub kisses: u64,
    pub processed: u64,
}

/// The files that the daemon keeps.
#[derive(Default)]
pub(super) struct Files {
    pub drift: Option<PathBuf>,
    leap: Option<PathBuf>,
    pub pid: Option<PathBuf>,
}

/// What a thread found for the source with this number: the addresses of a
/// name, or keys.
enum Found {
    Addresses(u16, io::Result<Vec<SocketAddr>>),
    Keys(u16, Result<Gain, String>),
}

/// Network Time Security: what the file asks for, and what is done.
#[derive(Default)]
pub(super) struct Security {
    rules: ke::Rules,
    /// Both are here once this host gives keys to others.
    jar: Option<Arc<Mutex<Jar>>>,
    giver: Option<Giver>,
    pub counts: nts::Counts,
    /// What the counts were when they were last written to a file.
    written: (nts::Counts, nts::Cookies),
}
impl Security {
    pub fn cookies(&self) -> nts::Cookies {
        let jar = self.jar.as_ref().and_then(|jar| jar.lock().ok());
        jar.map_or(nts::Cookies::default(), |jar| jar.counts)
    }
}

pub(super) struct Daemon<C> {
    pub clock: C,
    pub log: Log,
    pub keys: Keys,
    pub access: Access,
    pub recent: Recent,
    pub net: Net,
    pub nts: Security,
    pub stats: Statistics,
    pub leaps: Leaps,
    pub rules: Rules,
    pub control: Loop,
    pub peers: Vec<Peer>,
    pub system: System,
    pub files: Files,
    /// The variables of setvar lines, and whether they are always listed.
    pub variables: Vec<(String, String, bool)>,
    /// `enable monitor`, and `disable ntp`, which leaves the clock alone.
    pub monitor: bool,
    discipline: bool,
    /// `enable calibrate`, and the fudge lines so far.
    calibrate: bool,
    fudges: Vec<(Kind, u8, Fudge)>,
    /// Options chose the interfaces, so the lines of the file do not.
    pub interfaces_set: bool,
    /// Set the clock once and end.
    pub quit: bool,
    /// No server is named, so those of the DHCP lease are used.
    pub dhcp: bool,
    /// The clock cannot be set. The number is the offset that stays.
    refused: Option<f64>,
    pub precision: i8,
    started: Instant,
    seed: [u8; 32],
    drawn: u64,
    next_id: u16,
    pub served: Served,
    pub earlier: Served,
    pub control_requests: u64,
    pub resets: [f64; 6],
    pub ticks: u64,
    sender: mpsc::Sender<Found>,
    found: mpsc::Receiver<Found>,
    waiting: usize,
    last_tick: f64,
    /// When these are due: the hour, the leap file, the lease, the
    /// interfaces, and the battery clock.
    hour: f64,
    day: f64,
    lease: f64,
    scan: f64,
    battery: f64,
    /// The frequency that the drift file has, and the change that is worth a
    /// write.
    written: Option<f64>,
    pub nonvolatile: f64,
    threshold: f64,
    /// When its date was last made new by a clock that was right.
    dated: f64,
    rate: Option<f64>,
    /// When the last server was lost.
    alone: f64,
    /// No source answers, and the ways out of this host, when that was last
    /// looked at.
    bereft: bool,
    paths: Vec<(bool, IpAddr)>,
    tai: i32,
    /// Called once, when the clock is first right.
    pub synchronized: Option<Box<dyn FnOnce()>>,
}

const HOUR: f64 = 3600.0;
const DAY: f64 = 24.0 * HOUR;
/// Between two looks at the addresses of this host.
const SCAN: f64 = 5.0;
/// Linux's interval for copying a good clock to the battery clock.
const BATTERY: f64 = 660.0;
/// The seconds between two looks at the DHCP lease.
const LEASE: f64 = 64.0;
/// How often a name is asked for before -q gives up on it.
const TRIES: u32 = 3;
/// The seconds between two questions for a server of a pool with keys.
const POOL: f64 = 4.0;
/// The battery clock that each step updates.
const RTC: &str = "/dev/rtc0";

impl<C: Clock> Daemon<C> {
    pub fn new(clock: C, log: Log) -> io::Result<Self> {
        let mut seed = [0; 32];
        bu_sys::random_bytes(&mut seed)?;
        let (sender, found) = mpsc::channel();
        Ok(Self {
            clock,
            log,
            keys: Keys::default(),
            access: Access::default(),
            recent: Recent::default(),
            net: Net::new(),
            nts: Security::default(),
            stats: Statistics::new(),
            leaps: Leaps::default(),
            rules: Rules::default(),
            control: Loop::new(Limits::default()),
            peers: Vec::new(),
            system: System::new(),
            files: Files::default(),
            variables: Vec::new(),
            monitor: true,
            discipline: true,
            calibrate: false,
            fudges: Vec::new(),
            interfaces_set: false,
            quit: false,
            dhcp: false,
            refused: None,
            precision: precision(),
            started: Instant::now(),
            seed,
            drawn: 0,
            next_id: 1,
            served: Served::default(),
            earlier: Served::default(),
            control_requests: 0,
            resets: [0.0; 6],
            ticks: 0,
            sender,
            found,
            waiting: 0,
            // The first one is at once.
            last_tick: -1.0,
            hour: HOUR,
            day: DAY,
            lease: 0.0,
            scan: 0.0,
            battery: 0.0,
            written: None,
            nonvolatile: 1e-7,
            threshold: 1e-7,
            dated: f64::NEG_INFINITY,
            rate: None,
            alone: 0.0,
            bereft: true,
            paths: Vec::new(),
            tai: 0,
            synchronized: None,
        })
    }
    pub fn now(&self) -> f64 {
        self.at(Instant::now())
    }
    fn at(&self, time: Instant) -> f64 {
        time.duration_since(self.started).as_secs_f64()
    }
    /// A number that nobody can guess, made from a secret and a counter.
    pub fn draw(&mut self) -> u64 {
        self.drawn += 1;
        let number = bu_mac::digest("sha256", &[&self.seed, &self.drawn.to_be_bytes()]);
        u64::from_be_bytes(number[..8].try_into().unwrap())
    }
    /// The same for some bytes: who has it was told it.
    pub fn sealed(&self, text: &[u8]) -> Vec<u8> {
        bu_mac::digest("sha256", &[&self.seed, b"seal", text])
    }

    /// Carry out one line of the configuration. An error leaves all as it is.
    pub fn apply(&mut self, command: Command) -> Result<(), String> {
        match command {
            Command::Source(source) => return self.mobilize(source, None, true),
            Command::Fudge(kind, unit, fudge) => {
                let is_it = |p: &&mut Unit| p.device.kind == kind && p.device.unit == unit;
                let clock = self.peers.iter_mut().filter_map(|p| p.clock.as_mut()).find(is_it);
                if let Some(clock) = clock {
                    clock.device.fudge.add(&fudge);
                }
                self.fudges.push((kind, unit, fudge));
            }
            Command::Unpeer(host) => {
                let id = std::str::from_utf8(&host).ok().and_then(|h| h.parse::<u16>().ok());
                let address = bu_inet::parse_ip(&host);
                // One name can stand for several servers. Like the original,
                // each line removes the one that came last, and those that a
                // pool gave stay without it.
                // A server of a pool has an address that the pool's line can name too.
                let has = |p: &Peer| address.is_some() && p.address.map(|a| a.ip()) == address;
                let own = |p: &Peer| {
                    Some(p.id) == id || p.configured && (p.source.host == host || has(p))
                };
                let index = self.peers.iter().rposition(own);
                let index = index.or_else(|| self.peers.iter().rposition(has));
                let Some(index) = index else {
                    return Err(format!("no server {}", String::from_utf8_lossy(&host)));
                };
                self.demobilize(index);
                self.log.say("CONFIG", &format!("unpeered {}", String::from_utf8_lossy(&host)));
            }
            Command::Restrict(Target::Source, flags) => {
                self.access.source = Some(self.access.source.unwrap_or(0) | flags);
                for ip in self.peers.iter().filter_map(|p| p.address).map(|a| a.ip()) {
                    self.access.admit(ip);
                }
            }
            Command::Restrict(Target::Net(ip, mask), flags) => self.access.add(ip, mask, flags),
            Command::Unrestrict(Target::Source, flags) => {
                self.access.source = match self.access.source {
                    Some(old) if flags != 0 => Some(old & !flags),
                    _ => None,
                };
            }
            Command::Unrestrict(Target::Net(ip, mask), flags) => self.access.relax(ip, mask, flags),
            Command::Set(number, value) => self.set(number, value),
            Command::Keys(path) => {
                let name = bu_quote::locale(path.as_os_str());
                match std::fs::read(&path) {
                    Ok(text) => {
                        self.log.say("AUTH", &format!("reading keys from {name}"));
                        let log = &mut self.log;
                        self.keys.load(&text, &mut |text| log.say("AUTH", &text));
                    }
                    Err(e) => {
                        let reason = bu_diag::file_error(&e);
                        self.log.say("AUTH", &format!("cannot read keys: {name}: {reason}"));
                    }
                }
            }
            Command::Trust(first, last) => self.keys.trust(first, last),
            Command::Control(key) => self.keys.control = Some(key),
            Command::Drift(path) => self.files.drift = path,
            Command::Leap(path) => {
                self.files.leap = Some(path);
                self.load_leaps();
            }
            Command::Log(path) => {
                let name = bu_quote::locale(path.as_os_str());
                self.log.say("LOG", &format!("switching logging to file {name}"));
                if let Err(e) = self.log.open(&path) {
                    let reason = bu_diag::file_error(&e);
                    self.log.error(&format!("cannot open log file {name}: {reason}"));
                }
            }
            Command::Pid(path) => self.files.pid = Some(path),
            Command::StatsDir(path) => self.stats.directory = path,
            Command::Statistics(kind) => self.stats.enable(kind),
            Command::Generation(kind, change) => self.stats.change(kind, change),
            Command::Interface(action, which) => {
                if !self.interfaces_set {
                    self.net.rules.push((action, which));
                    self.scan = 0.0;
                }
            }
            Command::Variable(name, value, default) => {
                self.variables.retain(|(old, ..)| *old != name);
                self.variables.push((name, value, default));
            }
            Command::Switch(switch, on) => match switch {
                Switch::Calibrate => self.calibrate = on,
                Switch::Monitor => self.monitor = on,
                Switch::Ntp => self.discipline = on,
                Switch::Stats => self.stats.on = on,
                // Here no server comes unasked, and the discipline is never
                // in the kernel.
                Switch::Auth | Switch::Kernel => {}
            },
            Command::LogConfig(sign, bits) => {
                self.log.mask = match sign {
                    '+' => self.log.mask | bits,
                    '-' => self.log.mask & !bits,
                    _ => bits,
                }
            }
            Command::Reset(what) => self.reset(what),
            Command::Secure(word) => return self.secure(word),
            Command::Note(text) => self.log.say("CONFIG", &text),
            Command::Lost(_) => {}
        }
        Ok(())
    }

    /// One word of an nts line.
    fn secure(&mut self, word: Secure) -> Result<(), String> {
        let rules = &mut self.nts.rules;
        let running = self.ticks > 0;
        match word {
            Secure::Authorities(path) => rules.authorities = Some(path),
            Secure::Aead(aead) => rules.aead = aead,
            // Those who come for keys are served by threads that have the rules of the start.
            _ if running => return Err("nts: only ca and aead can change while ntpd runs".into()),
            Secure::Serve(on) => rules.serve = on,
            Secure::Certificate(path) => rules.certificate = path,
            Secure::Key(path) => rules.key = path,
            Secure::Cookies(path) => rules.cookies = path,
            Secure::Suites(suites) => rules.suites = suites,
            Secure::Groups(groups) => rules.groups = groups,
        }
        Ok(())
    }

    fn set(&mut self, number: Number, value: f64) {
        let whole = value as usize;
        match number {
            Number::MinSane => self.rules.minsane = whole,
            Number::MinClock => self.rules.minclock = whole,
            Number::MaxClock => self.rules.maxclock = whole,
            Number::Floor => self.rules.floor = value as u8,
            Number::Ceiling => self.rules.ceiling = value as u8,
            Number::MaxDistance => self.rules.max_distance = value,
            Number::MinDistance => self.rules.min_distance = value,
            Number::Orphan => self.rules.orphan = value as u8,
            Number::OrphanWait => self.rules.orphan_wait = value,
            Number::Allan => self.control.limits.allan = value as i8,
            Number::Frequency => self.control.know(value / 1e6),
            Number::Panic => self.control.limits.panic = value,
            Number::StepBack => self.control.limits.step_back = value,
            Number::StepForward => self.control.limits.step_forward = value,
            Number::Stepout => self.control.limits.stepout = value,
            Number::LimitAverage => self.recent.limit.average = value,
            Number::LimitBurst => self.recent.limit.burst = value,
            Number::LimitKod => self.recent.limit.kod = value,
            Number::MruMost => self.recent.room.most = whole,
            Number::MruMemory => self.recent.room.most = (whole * 1024 / access::ENTRY).max(1),
            Number::MruLeast => self.recent.room.least = whole,
            Number::MruOldest => self.recent.room.oldest = value,
            Number::MruYoungest => self.recent.room.youngest = value,
            Number::Nonvolatile => (self.nonvolatile, self.threshold) = (value, value),
            Number::Dscp => self.net.dscp = value as i32,
            Number::Files => {
                use bu_sys::shell::{limit, set_limit, Limit};
                let value = value as u64;
                let hard = limit(Limit::Files).ok().and_then(|[_, hard]| hard);
                let hard = hard.map(|hard| hard.max(value));
                if let Err(e) = set_limit(Limit::Files, [Some(value), hard]) {
                    let reason = bu_diag::file_error(&e);
                    self.log.error(&format!("rlimit filenum {value}: {reason}"));
                }
            }
        }
    }

    fn reset(&mut self, what: Counters) {
        let now = self.now();
        match what {
            Counters::Peers => {
                self.peers.iter_mut().for_each(|p| p.counts = crate::peer::Counts::default());
            }
            Counters::Keys => self.keys.counts = crate::keys::Counts::default(),
            Counters::Control => self.control_requests = 0,
            Counters::Io => {
                self.net.counts = crate::net::Counts::default();
                for port in &mut self.net.ports {
                    (port.sent, port.received, port.failed) = (0, 0, 0);
                }
            }
            Counters::System => {
                add(&mut self.earlier, &std::mem::take(&mut self.served));
            }
            Counters::Timer => self.ticks = 0,
        }
        self.resets[what as usize] = now;
    }

    /// A new association. Those that have an address are asked at once, and a
    /// name is looked up first.
    fn mobilize(
        &mut self,
        mut source: Source,
        address: Option<SocketAddr>,
        configured: bool,
    ) -> Result<(), String> {
        if let Some(device) = &mut source.clock {
            let own = |(kind, unit, _): &&(Kind, u8, Fudge)| (*kind, *unit) == (device.kind, device.unit);
            let lines: Vec<_> = self.fudges.iter().filter(own).map(|(.., fudge)| fudge.clone()).collect();
            lines.iter().for_each(|fudge| device.fudge.add(fudge));
        }
        let name = String::from_utf8_lossy(&source.host).into_owned();
        // With Network Time Security, the line names the host that gives keys.
        let plain = !source.pool && source.nts.is_none();
        let numeric = bu_inet::parse_ip(&source.host).filter(|_| plain);
        let address = address.or(numeric.map(|ip| SocketAddr::new(ip, source.port)));
        // One name can be asked for both kinds of address, or at two ports.
        let line = |s: &Source| (s.host.clone(), s.port, s.nts.as_ref().map(|nts| nts.port));
        let same = |p: &Peer| {
            address.is_some() && p.address == address
                || configured
                    && p.configured
                    && line(&p.source) == line(&source)
                    && (p.source.v4 == source.v4 || p.source.v4.is_none() || source.v4.is_none())
        };
        if let Some(index) = self.peers.iter().position(same) {
            if !configured || !self.peers[index].leased {
                return Err(format!("{name}: duplicate, ignored"));
            }
            // The user's own line stays when the lease no longer has it.
            self.demobilize(index);
        }
        if let Some(address) = address {
            if !config::unicast(address.ip()) {
                return Err(format!("{name}: not an address of one host, ignored"));
            }
            if source.clock.is_none() {
                self.access.admit(address.ip());
            }
        }
        let clock = source.clock.clone().map(Unit::open);
        let (clock, faults) = clock.map_or((None, Vec::new()), |(unit, faults)| (Some(unit), faults));
        faults.iter().for_each(|fault| self.log.error(fault));
        let key = source.key;
        if key != 0 && !self.keys.usable(key) {
            let what = if self.keys.has(key) { "not trusted" } else { "not found" };
            self.log.error(&format!("key {key} is {what}, so {name} cannot be used"));
        }
        while self.next_id == 0 || self.peers.iter().any(|p| p.id == self.next_id) {
            self.next_id = self.next_id.wrapping_add(1);
        }
        let mut peer = Peer::new(self.next_id, source, configured, self.now());
        self.next_id = self.next_id.wrapping_add(1);
        peer.source.iburst |= self.quit;
        peer.address = address;
        if clock.is_some() {
            peer.local = Some(SocketAddr::new([127, 0, 0, 1].into(), 123));
        }
        peer.clock = clock;
        peer.note(Event::Mobilize);
        self.peers.push(peer);
        self.report(self.peers.len() - 1);
        Ok(())
    }
    fn demobilize(&mut self, index: usize) {
        self.peers[index].note(Event::Demobilize);
        self.report(index);
        let peer = self.peers.remove(index);
        self.release(peer.id, peer.address);
    }
    /// A source has this address no more.
    fn release(&mut self, id: u16, address: Option<SocketAddr>) {
        let ip = address.map(|a| a.ip());
        if let Some(ip) = ip.filter(|_| self.peers.iter().all(|p| p.address.map(|a| a.ip()) != ip)) {
            self.access.dismiss(ip);
        }
        if self.system.peer == Some(id) {
            self.system.peer = None;
            self.alone = self.now();
        }
    }

    /// Tell what happened to a server.
    fn report(&mut self, index: usize) {
        let peer = &mut self.peers[index];
        let news = std::mem::take(&mut peer.news);
        let (name, id, status) = (name_of(peer), peer.id, peer.status());
        for event in news {
            let detail = match event {
                Event::Mobilize | Event::Demobilize => format!(" assoc {id}"),
                _ => String::new(),
            };
            let text =
                format!("{name} {status:04x} {:02x} {}{detail}", 0x80 | event as u8, event.name());
            self.log.kind(config::PEER_EVENTS, "PROTO", &text);
            self.write(Statistic::Protocol, &text);
        }
    }
    /// The state of RFC 9327: the leap bits, the kind of the source, the
    /// number of events, and the last one.
    pub fn status(&self) -> u16 {
        u16::from(self.system.leap) << 14
            | u16::from(self.system.events) << 4
            | u16::from(self.system.event)
    }
    pub fn event(&mut self, event: Happening, detail: &str) {
        let system = &mut self.system;
        let code = event as u8;
        system.events = if system.event == code { (system.events + 1).min(15) } else { 1 };
        system.event = code;
        let blank = if detail.is_empty() { "" } else { " " };
        let text =
            format!("0.0.0.0 {:04x} {code:02x} {}{blank}{detail}", self.status(), event.name());
        self.log.kind(config::SYSTEM_EVENTS, "PROTO", &text);
        self.write(Statistic::Protocol, &text);
    }
    pub fn write(&mut self, kind: Statistic, text: &str) {
        if let Err(e) = self.stats.write(kind, text) {
            // A full disk is told once, and the clock is still kept.
            self.stats.on = false;
            let reason = bu_diag::file_error(&e);
            self.log.error(&format!("cannot write statistics, and stops them: {reason}"));
        }
    }

    /// The steps before this program becomes the account of -u: its ports and the file of -p.
    pub fn start(&mut self) -> io::Result<()> {
        let tick = exp2(self.precision) * 1e6;
        self.log.say("INIT", &format!("precision = {tick:.3} usec ({})", self.precision));
        if self.keys.trusted() > 0 {
            self.log.say("INIT", &format!("Found {} trusted keys.", self.keys.trusted()));
        }
        let now = self.now();
        self.net.open(now, &mut self.log)?;
        self.access.own(self.net.own());
        self.paths = self.net.paths();
        self.scan = now + SCAN;
        if self.dhcp {
            self.lease = now + LEASE;
            self.follow_lease(Path::new(config::PNP));
        }
        if let Some(path) = &self.files.pid {
            use std::io::Write;
            let file = crate::log::open(path, self.log.guard);
            let id = std::process::id().to_string();
            let write = |mut file: std::fs::File| {
                file.set_len(0)?;
                file.write_all(id.as_bytes())
            };
            if let Err(e) = file.and_then(|(file, _)| write(file)) {
                let name = bu_quote::locale(path.as_os_str());
                self.log.say("LOG", &format!("pid file {name}: {}", bu_diag::file_error(&e)));
            }
        }
        Ok(())
    }
    /// The steps after that, with the other files.
    pub fn settle(&mut self) {
        self.log.guard = None;
        for (kind, text) in self.stats.held.take().into_iter().flatten() {
            self.write(kind, &text);
        }
        if let Some(path) = self.files.drift.clone().filter(|_| self.control.state == State::Unset) {
            self.read_drift(&path);
        }
        // Whatever ran before this daemon may have left the clock fast.
        self.keep_rate();
        let ppm = self.control.frequency * 1e6;
        self.event(Happening::FrequencySet, &format!("{ppm:.6} PPM"));
        self.event(Happening::Restart, "");
    }
    /// Give keys to others, if the file says so. The files are read by the
    /// account that this program has from now on, which reads them again.
    pub fn give_keys(&mut self) -> io::Result<()> {
        if !self.nts.rules.serve || self.quit {
            return Ok(());
        }
        let rules = &self.nts.rules;
        let name = bu_quote::locale(rules.cookies.as_os_str());
        let (jar, note) = Jar::open(rules.cookies.clone(), unix())
            .map_err(|e| io::Error::other(format!("nts: {name}: {}", bu_diag::file_error(&e))))?;
        let jar = Arc::new(Mutex::new(jar));
        let giver = Giver::start(rules, &jar, self.net.only);
        self.nts.giver =
            Some(giver.map_err(|e| io::Error::other(format!("nts: {}", bu_diag::file_error(&e))))?);
        self.nts.jar = Some(jar);
        if let Some(note) = note {
            self.log.error(&format!("nts: {name} {note}"));
        }
        self.log.say("NTS", &format!("giving keys on port {}", nts::PORT));
        Ok(())
    }
    /// Read the certificate again, and change the key of the cookies when it
    /// is a day old.
    fn renew_keys(&mut self) {
        let Security { rules, jar, giver, .. } = &self.nts;
        let mut faults = Vec::new();
        if let Some(Err(e)) = giver.as_ref().map(|giver| giver.renew(rules)) {
            faults.push(format!("nts: {}: the old one stays", bu_diag::file_error(&e)));
        }
        let sure = self.system.leap != 3;
        let done = jar.as_ref().and_then(|jar| jar.lock().ok()).map(|mut jar| jar.renew(unix(), sure));
        if let Some(Err(e)) = done {
            let name = bu_quote::locale(rules.cookies.as_os_str());
            faults.push(format!("nts: {name}: {}: the old key stays", bu_diag::file_error(&e)));
        }
        faults.iter().for_each(|text| self.log.error(text));
    }
    /// Those who came for keys since the last time.
    fn count_given(&mut self) {
        let Some(giver) = &self.nts.giver else { return };
        for said in giver.said.try_iter() {
            let (count, took, worked) = &mut self.nts.counts.given[said.class];
            (*count, *took, *worked) = (*count + 1, *took + said.took, *worked + said.worked);
            self.log.debug(1, || said.text);
        }
    }
    fn write_security(&mut self) {
        let (new, cookies) = (self.nts.counts, self.nts.cookies());
        let (old, before) = std::mem::replace(&mut self.nts.written, (new, cookies));
        let mut text = (HOUR as u64).to_string();
        let packets = [new.client, new.server].concat();
        let earlier = [old.client, old.server].concat();
        let all = packets.iter().zip(&earlier).map(|(new, old)| new - old);
        let of = |c: &nts::Cookies, strange| {
            [c.made, strange, c.read, c.ages[0], c.ages[1], c.ages[2], c.ages[3], c.old, c.bad]
        };
        let own = of(&cookies, new.strange).into_iter().zip(of(&before, old.strange));
        for value in all.chain(own.map(|(new, old)| new - old)) {
            text += &format!(" {value}");
        }
        self.write(Statistic::Nts, &text);
        let mut text = (HOUR as u64).to_string();
        for (new, old) in new.given.iter().zip(old.given) {
            text += &format!(" {} {:.3} {:.3}", new.0 - old.0, new.1 - old.1, new.2 - old.2);
        }
        text += &format!(" {} {}", new.got[0] - old.got[0], new.got[1] - old.got[1]);
        self.write(Statistic::NtsKeys, &text);
    }
    fn read_drift(&mut self, path: &Path) {
        let name = bu_quote::locale(path.as_os_str());
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let word = text.split_whitespace().next().and_then(|w| w.parse::<f64>().ok());
                match word.filter(|w| w.is_finite()) {
                    Some(ppm) => {
                        self.control.know(ppm / 1e6);
                        self.written = Some(self.control.frequency);
                    }
                    None => self.log.error(&format!("format error in frequency file {name}")),
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                let reason = bu_diag::file_error(&e);
                self.log.error(&format!("cannot read frequency file {name}: {reason}"));
            }
        }
    }

    /// Run until a signal or, with -q, until the clock is set.
    pub fn run(&mut self) -> io::Result<()> {
        use signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM};
        let ends = [(SIGTERM, "Terminated"), (SIGINT, "Interrupt"), (SIGQUIT, "Quit")];
        for sig in ends.iter().map(|(sig, _)| *sig).chain([SIGHUP]) {
            sigaction(sig, Some(&Sigaction::counted()), None)?;
        }
        let mut hangups = 0;
        loop {
            for (sig, name) in ends {
                if bu_sys::handlers::caught(sig) != 0 {
                    self.save_drift(true);
                    self.log.error(&format!("ntpd exiting on signal {sig} ({name})"));
                    return Ok(());
                }
            }
            if bu_sys::handlers::caught(SIGHUP) != hangups {
                hangups = bu_sys::handlers::caught(SIGHUP);
                self.log.reopen();
                self.stats.close();
                self.load_leaps();
                self.renew_keys();
            }
            while let Ok(found) = self.found.try_recv() {
                self.waiting -= 1;
                match found {
                    Found::Addresses(id, result) => self.resolved(id, result),
                    Found::Keys(id, result) => self.agreed(id, result),
                }
            }
            if self.now() - self.last_tick >= 1.0 {
                self.tick();
            }
            for id in self.peers.iter().map(|p| p.id).collect::<Vec<_>>() {
                let due = |p: &Peer| p.id == id && p.next <= self.now();
                if let Some(index) = self.peers.iter().position(due) {
                    if self.ask(index)? {
                        return Ok(());
                    }
                }
            }
            if self.quit && self.peers.iter().all(|p| p.exhausted(self.now())) {
                // The answers that are here may still give a time.
                if self.consider()? {
                    return Ok(());
                }
                self.log.tell("SYNC", "no servers found");
                return Ok(());
            }
            let now = self.now();
            let next = self.peers.iter().map(|p| p.next).fold(self.last_tick + 1.0, f64::min);
            // The name servers answer a thread, which cannot end this wait.
            let most = if self.waiting > 0 { 0.05 } else { 1.0 };
            let wait = Duration::from_secs_f64((next - now).clamp(0.0, most));
            for arrival in self.net.receive(wait)? {
                if self.arrived(&arrival)? {
                    return Ok(());
                }
            }
        }
    }

    /// Send one request, or look a name up. True ends the daemon.
    fn ask(&mut self, index: usize) -> io::Result<bool> {
        if self.peers[index].clock.is_some() {
            return self.read_clock(index);
        }
        if self.peers[index].source.nts.is_some() && self.peers[index].needs_keys().0 {
            // Nothing can be asked until `seek` has led to keys.
            let (now, constant, full) = (self.now(), self.control.constant, self.full());
            let peer = &mut self.peers[index];
            peer.miss(now, constant);
            peer.next = now + exp2(peer.hpoll);
            peer.tried |= peer.source.pool && full;
            let (id, lost) = (peer.id, peer.reach == 0);
            self.report(index);
            if !self.peers[index].configured {
                self.give_way(index);
            }
            return if lost && self.system.peer == Some(id) { self.consider() } else { Ok(false) };
        }
        let Some(address) = self.peers[index].address else {
            self.look_up(index);
            return Ok(false);
        };
        let route = self.net.route(address);
        self.peers[index].local = route.map(|(_, local)| local);
        self.peers[index].routed &= route.is_some();
        let (cookie, spread) = (Stamp(self.draw()), self.draw());
        let spread = spread as f64 / 2f64.powi(64);
        let constant = self.control.constant;
        let now = self.now();
        let peer = &mut self.peers[index];
        if let Some(packet) = peer.poll(now, constant, cookie, spread) {
            if let Some((port, _)) = route {
                let mut bytes = packet.bytes();
                if peer.source.key != 0 {
                    self.keys.sign(peer.source.key, &mut bytes);
                }
                if let Some(session) = &mut peer.nts {
                    session.protect(&mut bytes)?;
                    self.nts.counts.client[0] += 1;
                    peer.leave(self.started.elapsed().as_secs_f64());
                }
                self.net.send(port, address, None, &bytes);
            }
        }
        self.report(index);
        // The servers of a pool give way when they are of no use.
        let peer = &self.peers[index];
        let lost = peer.reach == 0 && self.system.peer == Some(peer.id);
        if !peer.configured && !self.quit && (peer.denied || peer.unreach > 8) {
            self.give_way(index);
        }
        // Nothing comes from a silent server that would make another take
        // its place.
        if lost {
            return self.consider();
        }
        Ok(false)
    }

    /// Take what a reference clock said since the last time.
    fn hear(&mut self, index: usize) {
        let tai = self.leaps.tai(unix());
        let Some(unit) = &mut self.peers[index].clock else { return };
        let (label, news) = (unit.device.label(), unit.hear(tai));
        news.log.iter().for_each(|text| self.log.error(text));
        for text in news.said {
            self.write(Statistic::Clock, &format!("{label} {text}"));
        }
    }
    /// The poll of a reference clock. True ends the daemon.
    fn read_clock(&mut self, index: usize) -> io::Result<bool> {
        self.hear(index);
        let (now, constant, own) = (self.now(), self.control.constant, self.precision);
        let ahead = self.system.peer.filter(|id| *id != self.peers[index].id);
        let better = ahead.filter(|_| self.calibrate).map(|_| self.system.offset);
        let peer = &mut self.peers[index];
        if !peer.is_due(now) {
            peer.next = now + 1.0;
            return Ok(false);
        }
        let Some(unit) = &mut peer.clock else { return Ok(false) };
        let before = unit.event;
        let (measured, line) = unit.gather();
        let label = unit.device.label();
        if unit.event != before {
            let text = format!("{label} {:04x} {:02x} {}", unit.status(), 0x80 | unit.event, unit.state());
            self.log.kind(config::PEER_EVENTS, "REFCLOCK", &text);
        }
        if let (Some(new), Some(better)) = (measured, better) {
            // Slowly, so that what is random in either does not get into it.
            let first = unit.device.first() + (better - new.offset) / 32.0;
            unit.device.fudge.first = Some(first);
        }
        let fresh = peer.read(measured, now, constant, own);
        let lost = peer.reach == 0 && self.system.peer == Some(peer.id);
        if let Some(line) = line {
            self.write(Statistic::Clock, &format!("{label}{line}"));
        }
        self.report(index);
        if fresh {
            return self.sampled(index);
        }
        if lost { self.consider() } else { Ok(false) }
    }

    /// Whether as many servers are asked as `tos maxclock` allows. A pool line
    /// is none itself.
    fn full(&self) -> bool {
        self.peers.iter().filter(|p| !p.source.pool).count() >= self.rules.maxclock
    }
    fn look_up(&mut self, index: usize) {
        let now = self.now();
        let full = self.full();
        let peer = &mut self.peers[index];
        peer.next = now + exp2(peer.hpoll);
        if peer.source.pool && full {
            peer.tried = true;
            return;
        }
        let (id, source, sender) = (peer.id, peer.source.clone(), self.sender.clone());
        self.waiting += 1;
        std::thread::spawn(move || {
            let found =
                bu_inet::endpoints_of(&source.host, source.port, config::family(source.v4));
            let _ = sender.send(Found::Addresses(id, found));
        });
    }
    /// The least that the clock can truly say: when this program was built, and when the drift
    /// file was written (RFC 8915 section 8.5). A host without a battery starts in 1970, when
    /// no certificate is valid.
    fn since(&self) -> i64 {
        let built = env!("NTPD_BUILT").parse().unwrap_or(0);
        let drift = self.files.drift.as_ref().and_then(|path| std::fs::metadata(path).ok());
        let written = drift.and_then(|file| file.modified().ok());
        let written = written.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        written.map_or(built, |time| built.max(time.as_secs() as i64))
    }
    /// A server of a pool is of no use any more. The pool gives another one, and at once if keys
    /// come with it: these servers get no new ones themselves.
    fn give_way(&mut self, index: usize) {
        let (now, source) = (self.now(), self.peers[index].source.clone());
        self.demobilize(index);
        let pool = |p: &&mut Peer| p.source.pool && p.source.nts.is_some() && p.source.host == source.host;
        self.peers.iter_mut().filter(pool).for_each(|pool| pool.hasten(now));
    }
    /// Another line has the address of a server that was asked for with NTS. It has to find another
    /// one, or goes if it is no line of the user, unless it has NTS too, which this tells.
    fn yielded(&mut self, id: u16, address: SocketAddr) -> bool {
        let others = self.peers.iter().filter(|p| p.id != id && p.address == Some(address));
        let (secure, plain): (Vec<_>, Vec<_>) = others.partition(|p| p.source.nts.is_some());
        let (free, plain) = (secure.is_empty(), plain.iter().map(|p| p.id).collect::<Vec<_>>());
        for id in plain {
            let Some(index) = self.peers.iter().position(|p| p.id == id) else { continue };
            let name = name_of(&self.peers[index]);
            let text = format!("{name}: a line with nts has this address now, and the other one leaves it");
            self.log.say("CONFIG", &text);
            if self.peers[index].configured {
                let now = self.now();
                self.peers[index].address = None;
                self.peers[index].moved(now);
                self.release(id, Some(address));
            } else {
                self.demobilize(index);
            }
        }
        free
    }

    /// The one place that decides when a line with NTS asks for keys, and for an address with
    /// them. It is looked at each second, so no state of a source depends on another timer:
    ///
    /// - It has no keys yet, or no cookie is left: it asks as soon as `Peer::due` allows it.
    /// - A thread is asking: each step of `ke::obtain` has an end, and `agreed` takes what comes.
    /// - The server for keys gave none: each wait is one and a half times the last one, up to five
    ///   days, or an hour while no source at all answers.
    /// - The address that came is in use by another line with NTS: it keeps what it has, and asks
    ///   again after `KNOWN`, which does not grow. Each question begins with another address.
    /// - It has keys and an address, and there is no route, no answer, a refusal with a seal, or an
    ///   answer from a server that has no time: it is polled as usual, and after eight such
    ///   intervals it asks for new keys, which can come with another address. That is a failure
    ///   too, so the waits grow until an answer is of use.
    /// - The server lost the keys: it asks when the next request has no good answer.
    /// - The server wants to be asked less often: that holds until the address changes.
    /// - It is a pool, and there is room: it asks after `POOL` when the last server was new, after
    ///   `KNOWN` when it was not, and at once when one of its servers goes.
    ///
    /// `revive` ends the wait when the last source or the network changes.
    fn seek(&mut self, index: usize) -> Option<Question> {
        let (now, full, alone) = (self.now(), self.full(), self.bereft);
        let peer = &self.peers[index];
        let security = peer.source.nts.clone().filter(|_| peer.configured)?;
        if peer.asking || peer.source.pool && full || !peer.needs_keys().1 || now < peer.due(alone) {
            return None;
        }
        let since = self.since();
        let peer = &mut self.peers[index];
        peer.ask_keys(now);
        let (rules, source) = (&self.nts.rules, &peer.source);
        Some(Question {
            host: source.host.clone(),
            port: security.port,
            v4: source.v4.or(self.net.only),
            time_port: source.port,
            aead: security.aead.unwrap_or(rules.aead),
            authorities: security.authorities.or(rules.authorities.clone()),
            anyone: security.anyone,
            since,
            turn: peer.turns - 1,
            suites: rules.suites.clone(),
            groups: rules.groups.clone(),
        })
    }
    /// Ask a server for keys, on a thread.
    fn inquire(&mut self, id: u16, question: Question) {
        let sender = self.sender.clone();
        let thread = std::thread::Builder::new().spawn(move || {
            let _ = sender.send(Found::Keys(id, ke::obtain(&question)));
        });
        match thread {
            Ok(_) => self.waiting += 1,
            Err(e) => self.agreed(id, Err(bu_diag::file_error(&e))),
        }
    }
    /// Lines with NTS do not wait for long when no source is left, or when the network, or the way
    /// to their server, is back. The network is looked at only now and then.
    fn revive(&mut self, now: f64, look: bool) {
        let own = |p: &Peer| p.clock.as_ref().is_some_and(|unit| unit.device.kind == Kind::Local);
        let bereft = self.peers.iter().all(|p| p.reach == 0 || own(p));
        let lost = !std::mem::replace(&mut self.bereft, bereft) && bereft;
        let mut back = false;
        if look {
            let paths = self.net.paths();
            back = paths.iter().any(|path| !self.paths.contains(path));
            self.paths = paths;
        }
        for peer in self.peers.iter_mut().filter(|p| p.source.nts.is_some() && p.reach == 0) {
            let away = look && !peer.routed;
            let found = away && peer.address.is_some_and(|a| self.net.route(a).is_some());
            peer.routed |= found;
            if back || found {
                peer.wake(now);
            } else if lost {
                peer.hasten(now);
            }
        }
    }
    /// A server for keys has answered, or has not. What follows is in `seek`.
    fn agreed(&mut self, id: u16, result: Result<Gain, String>) {
        let Some(index) = self.peers.iter().position(|p| p.id == id) else { return };
        let (now, alone, offline) = (self.now(), self.bereft, self.paths.is_empty());
        let peer = &mut self.peers[index];
        peer.asking = false;
        let source = peer.source.clone();
        let host = String::from_utf8_lossy(&source.host).into_owned();
        let port = source.nts.as_ref().map_or(nts::PORT, |nts| nts.port);
        self.nts.counts.got[usize::from(result.is_err())] += 1;
        let gain = match result {
            Ok(gain) => gain,
            Err(why) => {
                peer.tried = peer.attempts >= TRIES;
                peer.unsent += u32::from(offline);
                let wait = (peer.due(alone) - now).max(0.0);
                let text = format!("{host}:{port}: {why}. The next try is in {wait:.0} s");
                return self.log.say("NTS", &text);
            }
        };
        let (address, said) = (gain.address, format!("{host}:{port}: {}", gain.said));
        let known = peer.known;
        if !known {
            self.log.say("NTS", &said);
        }
        let peer = &mut self.peers[index];
        if source.pool {
            peer.defer(now);
            let free = self.yielded(id, address);
            let child = Source { pool: false, ..source };
            if !free || self.full() || self.mobilize(child, Some(address), false).is_err() {
                return;
            }
            self.peers.last_mut().expect("the new server").nts = Some(gain.session);
            // The next question may give another server.
            let Some(peer) = self.peers.iter_mut().find(|p| p.id == id) else { return };
            (peer.attempts, peer.unsent, peer.retry, peer.known) = (0, 0, now + POOL, false);
            if known {
                self.log.say("NTS", &said);
            }
            return;
        }
        let free = self.yielded(id, address);
        let Some(index) = self.peers.iter().position(|p| p.id == id) else { return };
        if !free {
            self.peers[index].defer(now);
            if !known {
                let text = format!("{host}: another line has {address}. A try each {KNOWN} s follows");
                self.log.say("CONFIG", &text);
            }
            return;
        }
        if known {
            self.log.say("NTS", &said);
        }
        let old = self.peers[index].address.replace(address);
        if old != Some(address) {
            let ip = old.map(|a| a.ip());
            let used = |ip| self.peers.iter().any(|p| p.address.map(|a| a.ip()) == Some(ip));
            if let Some(ip) = ip.filter(|ip| !used(*ip)) {
                self.access.dismiss(ip);
            }
            self.access.admit(address.ip());
            if old.is_some() {
                self.peers[index].moved(now);
            }
        }
        self.peers[index].arm(gain.session, now);
    }
    fn resolved(&mut self, id: u16, result: io::Result<Vec<SocketAddr>>) {
        let Some(index) = self.peers.iter().position(|p| p.id == id) else { return };
        let now = self.now();
        let only = self.net.only;
        let usable = |a: &SocketAddr| {
            config::unicast(a.ip()) && only.is_none_or(|v4| v4 == a.is_ipv4())
        };
        let found = result.map(|all| all.into_iter().filter(usable).collect::<Vec<_>>());
        let addresses = match found {
            Ok(addresses) if !addresses.is_empty() => addresses,
            other => {
                let reason = match other {
                    Err(e) => bu_diag::file_error(&e),
                    Ok(_) => "no usable address".into(),
                };
                let peer = &mut self.peers[index];
                peer.unreach += 1;
                peer.tried = peer.unreach >= TRIES;
                peer.next = now + exp2(peer.unreach.min(10) as i8);
                if peer.unreach == 1 {
                    let name = String::from_utf8_lossy(&peer.source.host).into_owned();
                    self.log.say("DNS", &format!("{name}: {reason}, will try again"));
                }
                return;
            }
        };
        let source = self.peers[index].source.clone();
        self.peers[index].unreach = 0;
        if source.pool {
            self.peers[index].tried = true;
            for address in addresses {
                if self.full() {
                    break;
                }
                // The other names of the pool can give the same servers.
                let _ = self.mobilize(Source { pool: false, ..source.clone() }, Some(address), false);
            }
            return;
        }
        // With a choice, take one that no other line has, one that this host
        // can reach, and one that is not asked yet. Only without that does a
        // server of the lease give way to the line.
        let free = |a: &&SocketAddr| self.peers.iter().all(|p| p.leased || p.address != Some(**a));
        let mut free: Vec<_> = addresses.iter().filter(free).copied().collect();
        let asked = |a: &SocketAddr| self.peers.iter().any(|p| p.address == Some(*a));
        free.sort_by_key(|a| (self.net.route(*a).is_none(), asked(a)));
        let Some(address) = free.first().copied() else {
            let name = String::from_utf8_lossy(&source.host).into_owned();
            let peer = &mut self.peers[index];
            (peer.tried, peer.next) = (true, now + KNOWN);
            if !std::mem::replace(&mut peer.known, true) {
                let text = format!("{name}: other lines have its addresses. A try each {KNOWN} s follows");
                self.log.say("CONFIG", &text);
            }
            return;
        };
        (self.peers[index].address, self.peers[index].known) = (Some(address), false);
        self.peers[index].next = now;
        if let Some(old) = self.peers.iter().position(|p| p.leased && p.address == Some(address)) {
            self.demobilize(old);
        }
        self.access.admit(address.ip());
    }

    /// Follow the servers of the DHCP lease.
    fn follow_lease(&mut self, pnp: &Path) {
        let offered = config::dhcp(pnp);
        let gone = |p: &Peer| p.leased && p.address.is_some_and(|a| !offered.contains(&a.ip()));
        while let Some(index) = self.peers.iter().position(gone) {
            self.demobilize(index);
        }
        for ip in offered {
            let source = Source { iburst: true, ..Source::new(ip.to_string().as_bytes(), false) };
            if self.mobilize(source, None, false).is_ok() {
                self.peers.last_mut().expect("the new server").leased = true;
            }
        }
    }

    /// Handle one packet. True when -q has set the clock.
    fn arrived(&mut self, arrival: &Arrival) -> io::Result<bool> {
        let now = self.at(arrival.when);
        let bytes = &arrival.bytes;
        let from = arrival.from;
        self.served.received += 1;
        let first = bytes.first().copied().unwrap_or(0);
        let (mode, version) = (first & 7, first >> 3 & 7);
        let flags = self.access.flags(from.ip(), from.port());
        if flags & access::IGNORE != 0 {
            self.served.restricted += 1;
            return Ok(false);
        }
        if flags & access::FLAKE != 0 && self.draw() % 10 == 0 {
            self.served.limited += 1;
            return Ok(false);
        }
        let rate = if self.monitor || flags & access::LIMITED != 0 {
            let port = || self.net.ports.get(arrival.port).map(|p| p.address.ip());
            let local = arrival.local.or_else(port).unwrap_or(NOWHERE);
            self.recent.note((from.ip(), from.port()), local, first & 0x3f, flags, now)
        } else {
            Rate::Within
        };
        if mode == CONTROL {
            if flags & access::NOQUERY != 0 {
                self.served.restricted += 1;
                return Ok(false);
            }
            self.control_requests += 1;
            for answer in self.query(from, bytes, flags) {
                self.net.send(arrival.port, from, arrival.local, &answer);
            }
            return Ok(false);
        }
        let Some(packet) = Packet::read(bytes) else {
            self.served.malformed += 1;
            return Ok(false);
        };
        match version {
            4 => self.served.current += 1,
            2 | 3 => self.served.older += 1,
            1 => {
                self.served.first += 1;
                match mode {
                    0 => self.served.first_zero += 1,
                    1 => self.served.first_symmetric += 1,
                    _ => self.served.first_client += 1,
                }
            }
            _ => {
                self.served.malformed += 1;
                return Ok(false);
            }
        }
        if flags & access::VERSION != 0 && version != 4 {
            self.served.restricted += 1;
            return Ok(false);
        }
        if mode == SERVER {
            return self.answered(arrival, &packet, flags, now);
        }
        if mode == crate::packet::CLIENT || mode == 0 && version == 1 {
            self.serve(arrival, &packet, flags, rate);
        } else {
            self.served.declined += 1;
        }
        Ok(false)
    }

    /// Give the time to a host that asks for it.
    fn serve(&mut self, arrival: &Arrival, request: &Packet, flags: u16, rate: Rate) {
        let bytes = &arrival.bytes;
        // Who asks too often costs no work with keys. A kiss needs it: the RATE of a server with
        // NTS is sealed.
        if flags & access::NOSERVE != 0 {
            self.served.restricted += 1;
            return;
        }
        if rate == Rate::Over {
            self.served.limited += 1;
            return;
        }
        let mut secure = None;
        if request.version == 4 && nts::is_extended(bytes) {
            let jar = self.nts.jar.as_ref().and_then(|jar| jar.lock().ok());
            let Some(mut jar) = jar else {
                self.nts.counts.strange += 1;
                self.served.bad_auth += 1;
                return;
            };
            secure = Some(match nts::read(bytes, &mut jar) {
                Reading::Good(good) => {
                    self.nts.counts.server[1] += 1;
                    let Ok(cookies) = good.fill(&mut jar) else { return };
                    Ok((good, cookies))
                }
                Reading::Bad(unique) => {
                    self.nts.counts.server[2] += 1;
                    Err(unique)
                }
                Reading::Other => {
                    self.nts.counts.server[2] += 1;
                    self.served.bad_auth += 1;
                    return;
                }
            });
        }
        let key = match bytes.len() {
            HEADER => None,
            _ if secure.is_some() => None,
            // What follows the header has to be a code that is right.
            _ => match self.keys.check(bytes, HEADER) {
                Some(key) => Some(key),
                None => {
                    self.served.bad_auth += 1;
                    return;
                }
            },
        };
        if flags & access::NOTRUST != 0 && key.is_none() && !matches!(secure, Some(Ok(_))) {
            self.served.restricted += 1;
            return;
        }
        let now = self.now();
        let mut answer = Packet {
            leap: self.system.leap,
            version: request.version,
            mode: SERVER,
            stratum: self.system.stratum % 16,
            poll: request.poll,
            precision: self.precision,
            root_delay: self.system.root_delay,
            root_dispersion: self.system.dispersion(now).min(16.0),
            refid: self.system.refid,
            reference: self.system.reference,
            origin: request.transmit,
            receive: arrival.at,
            transmit: Stamp(0),
        };
        let stranger = matches!(secure, Some(Err(_)));
        if rate == Rate::Kiss || stranger {
            self.served.limited += u64::from(rate == Rate::Kiss);
            self.served.kisses += 1;
            answer = Packet {
                leap: 3,
                stratum: 0,
                refid: if stranger { *b"NTSN" } else { *b"RATE" },
                poll: request.poll.max(6),
                root_delay: 0.0,
                root_dispersion: 0.0,
                reference: Stamp(0),
                // It holds no time, and nobody can take it for one.
                receive: request.transmit,
                transmit: request.transmit,
                ..answer
            };
        } else {
            answer.transmit = Stamp::now();
        }
        self.served.processed += 1;
        let mut out = answer.bytes();
        if let Some(key) = key {
            self.keys.sign(key, &mut out);
        }
        match &secure {
            Some(Ok((good, cookies))) => {
                // Without random numbers there is no answer.
                if good.answer(&mut out, cookies).is_err() {
                    return;
                }
                self.nts.counts.server[0] += 1;
            }
            Some(Err(unique)) => nts::refuse(&mut out, unique),
            None => {}
        }
        self.net.send(arrival.port, arrival.from, arrival.local, &out);
    }

    /// Take the answer of a server.
    fn answered(
        &mut self,
        arrival: &Arrival,
        packet: &Packet,
        flags: u16,
        now: f64,
    ) -> io::Result<bool> {
        let from = arrival.from;
        let index = self.peers.iter().position(|p| {
            p.clock.is_none() && p.address.is_some_and(|a| a.ip() == from.ip() && a.port() == from.port())
        });
        let Some(index) = index else {
            self.served.declined += 1;
            return Ok(false);
        };
        // The line of the server can ask for a key, and so can a rule.
        let key = self.peers[index].source.key;
        let trusted = match key != 0 || flags & access::NOTRUST != 0 {
            true => self.keys.check(&arrival.bytes, HEADER).is_some_and(|k| key == 0 || k == key),
            false => true,
        };
        let precision = exp2(self.precision);
        let peer = &mut self.peers[index];
        let mut trusted = trusted && (peer.source.nts.is_none() || peer.nts.is_some());
        let mut cookies = None;
        if let Some(session) = &mut peer.nts {
            cookies = session.check(&arrival.bytes);
            trusted = cookies.is_some();
            self.nts.counts.client[if trusted { 1 } else { 2 }] += 1;
            if !trusted && session.is_answer(&arrival.bytes) && peer.refused(packet) {
                self.served.processed += 1;
                return Ok(false);
            }
        }
        let fresh = peer.answer(packet, trusted, now, precision);
        let unasked = flash::DUPLICATE | flash::BOGUS;
        if let Some(cookies) = cookies.filter(|_| peer.flash & unasked == 0) {
            if let Some(session) = &mut peer.nts {
                session.take(cookies);
            }
        }
        // What nobody asked for could be anyone's, and fill the disk.
        let forged = flash::DUPLICATE | flash::BOGUS | flash::AUTH;
        if self.stats.wants(Statistic::Raw) && self.peers[index].flash & forged == 0 {
            self.write_raw(index, arrival, packet);
        }
        self.report(index);
        self.served.processed += 1;
        let peer = &self.peers[index];
        self.log.debug(1, || {
            format!(
                "receive: {from} stratum {} offset {:.6} delay {:.6} dispersion {:.6} flash {:#x}",
                peer.last.stratum, peer.offset, peer.delay, peer.dispersion, peer.flash
            )
        });
        if peer.flash != 0 {
            return Ok(false);
        }
        if !fresh {
            // The certainty of a server grows with each answer.
            return self.consider();
        }
        self.sampled(index)
    }
    /// A source has a new sample.
    fn sampled(&mut self, index: usize) -> io::Result<bool> {
        let peer = &self.peers[index];
        let text = format!(
            "{} {:04x} {:.9} {:.9} {:.9} {:.9}",
            peer.clock.as_ref().map_or_else(|| name_of(peer), |unit| unit.device.label()),
            peer.status(),
            peer.offset,
            peer.delay,
            peer.dispersion,
            peer.jitter
        );
        self.write(Statistic::Peer, &text);
        self.consider()
    }
    fn write_raw(&mut self, index: usize, arrival: &Arrival, packet: &Packet) {
        let peer = &self.peers[index];
        let local = peer.local.map(|a| a.ip().to_string()).unwrap_or_default();
        // The request had a number that says nothing in the place of the time.
        let sent = if packet.origin.is_zero() { Stamp(0) } else { peer.sent };
        let text = format!(
            "{} {local} {} {} {} {} {} {} {} {} {} {} {:.6} {:.6} {} 0 0 0",
            arrival.from.ip(),
            sent.decimal(),
            packet.receive.decimal(),
            packet.transmit.decimal(),
            arrival.at.decimal(),
            packet.leap,
            packet.version,
            packet.mode,
            packet.stratum,
            packet.poll,
            packet.precision,
            packet.root_delay,
            packet.root_dispersion,
            refid(packet.refid, packet.stratum),
        );
        self.write(Statistic::Raw, &text);
    }

    /// Choose among the servers and correct the clock. True when -q has done
    /// what it was for.
    fn consider(&mut self) -> io::Result<bool> {
        let now = self.now();
        let old = self.peers.iter().position(|p| Some(p.id) == self.system.peer);
        let choice = system::select(&mut self.peers, old, &self.rules, now);
        let Some(choice) = choice else {
            if self.system.peer.take().is_some() {
                self.alone = now;
                self.event(Happening::NoPeer, "");
            }
            return Ok(false);
        };
        // The first correction can be a big one. Let the servers that have
        // answered finish their burst before it, so that one with a wrong
        // time is not alone.
        let busy = |p: &Peer| {
            p.heard.is_some() && p.selection == system::place::REJECT && !p.source.noselect
                && p.last.leap != 3 && !p.exhausted(now)
        };
        if self.system.reference.is_zero() && self.peers.iter().any(busy) {
            return Ok(false);
        }
        let peer = &mut self.peers[choice.peer];
        if self.system.peer != Some(peer.id) {
            self.system.peer = Some(peer.id);
            peer.note(Event::SystemPeer);
            self.report(choice.peer);
        }
        let peer = &self.peers[choice.peer];
        if peer.updated <= self.system.used {
            // An older sample is still the best, and is worth more now.
            if !self.system.reference.is_zero() {
                self.stand_on(choice.peer, now);
            }
            return Ok(false);
        }
        self.system.used = peer.updated;
        let (least, most) = (peer.source.minpoll, peer.source.maxpoll);
        (self.system.offset, self.system.jitter) = (choice.offset, choice.jitter);
        if self.discipline {
            let before = self.control.state;
            match self.control.update(choice.offset, now, least, most) {
                Action::Panic => {
                    self.event(Happening::PanicStop, "");
                    let text = format!("Panic: offset too big: {:.3}", choice.offset);
                    self.log.say("CLOCK", &text);
                    return Err(io::Error::other(text));
                }
                Action::Wait => {
                    if before == State::Synchronized && self.control.state == State::Spike {
                        self.event(Happening::Spike, &format!("{:+.6} s", choice.offset));
                    }
                    return Ok(false);
                }
                Action::Step(by) => {
                    if self.quit {
                        return self.set_once(by, true);
                    }
                    self.step(by, now);
                }
                Action::Slew if self.quit => return self.set_once(choice.offset, false),
                Action::Slew => {}
            }
            self.changed(before);
        } else if self.quit {
            return Ok(true);
        }
        // After a step the servers are measured again before this host gives
        // the time to others.
        if self.system.peer.is_none() {
            return Ok(false);
        }
        self.follow(choice.peer, choice.leap, now);
        Ok(false)
    }

    /// Take over what the server that is followed says about itself.
    fn stand_on(&mut self, index: usize, now: f64) {
        let peer = &self.peers[index];
        let address = peer.address.map_or([127, 0, 0, 1].into(), |a| a.ip());
        self.system.stratum = (peer.last.stratum + 1).min(16);
        // A source without a server above it is known by its letters.
        self.system.refid = match (&peer.clock, peer.last.stratum) {
            (Some(_), 0) => peer.last.refid,
            _ => system::identifier(address),
        };
        self.system.root_delay = peer.last.root_delay + peer.delay;
        let age = PHI * (now - peer.updated).max(0.0);
        let own = (peer.dispersion + age + self.system.offset.abs() + self.system.jitter)
            .max(self.rules.min_distance);
        self.system.root_dispersion = peer.last.root_dispersion + own;
        self.system.reference = peer.received;
        self.system.updated = now;
    }
    /// The same after a correction, and tell the kernel and others of it.
    fn follow(&mut self, index: usize, leap: u8, now: f64) {
        self.stand_on(index, now);
        let leap = self.leap_today(leap);
        self.arm(leap);
        // Where the clock cannot be set and is wrong, this host has no time
        // to give.
        let wrong = self.refused.is_some_and(|by| by.abs() > self.control.limits.step_forward);
        if wrong {
            self.system.leap = 3;
        }
        self.tell(now);
        let text = format!(
            "{:.9} {:.6} {:.9} {:.6} {}",
            self.system.offset,
            self.control.frequency * 1e6,
            self.control.jitter,
            self.control.wander * 1e6,
            self.control.constant
        );
        self.write(Statistic::Loop, &text);
        if !wrong {
            if let Some(tell) = self.synchronized.take() {
                tell();
            }
        }
    }
    /// Report a new state of the loop.
    fn changed(&mut self, before: State) {
        if before == self.control.state {
            return;
        }
        match self.control.state {
            State::Measuring => self.event(Happening::FrequencyMode, ""),
            State::Synchronized if before != State::Spike => {
                let ppm = self.control.frequency * 1e6;
                if before == State::Measuring {
                    self.event(Happening::FrequencySet, &format!("{ppm:.6} PPM"));
                }
                self.event(Happening::ClockSync, "");
            }
            _ => {}
        }
        self.keep_rate();
    }

    /// Set the clock. All that was measured before is worth nothing then.
    fn step(&mut self, by: f64, now: f64) {
        if let Err(e) = self.clock.step(by) {
            self.refuse(by, &e);
            return;
        }
        self.refused = None;
        self.event(Happening::ClockStep, &format!("{by:+.6} s"));
        self.log.kind(config::CLOCK, "CLOCK", &format!("time stepped by {by:.6}"));
        for index in 0..self.peers.len() {
            if self.peers[index].address.is_some() && !self.peers[index].denied {
                let why = if self.peers[index].heard.is_some() { b"STEP" } else { b"INIT" };
                self.peers[index].restart(now, why);
                if let Some(unit) = &mut self.peers[index].clock {
                    unit.forget();
                }
            }
        }
        self.system = System {
            refid: *b"STEP",
            event: self.system.event,
            events: self.system.events,
            offset: self.system.offset,
            ..System::new()
        };
        self.alone = now;
        self.battery = 0.0;
        self.save_battery(now);
    }
    /// -q: the one correction. It may be refused; the original ends well then
    /// too.
    fn set_once(&mut self, by: f64, step: bool) -> io::Result<bool> {
        let done = if step { self.clock.step(by) } else { self.clock.slew(by, 0.0) };
        if let Err(e) = done {
            self.log.error(&e.to_string());
            self.log.tell("CLOCK", &format!("the time was not set. It is off by {by:+.6} s"));
            return Ok(true);
        }
        let what = if step { "set" } else { "slew" };
        self.log.kind(config::CLOCK, "CLOCK", &format!("time {what} {by:+.6} s"));
        if let Err(e) = crate::rtc::write(Path::new(RTC)) {
            self.log.error(&format!("{RTC}: {}", bu_diag::file_error(&e)));
        }
        // Whoever ran the command wants to see this, wherever the log is.
        use io::Write;
        writeln!(bu_sys::stdout(), "ntpd: time {what} {by:+.6}s")?;
        Ok(true)
    }
    fn refuse(&mut self, by: f64, e: &io::Error) {
        if self.refused.is_none() {
            self.log.error(&format!("{e}: the clock is not kept"));
        }
        self.refused = Some(by);
    }

    /// The work of each second.
    fn tick(&mut self) {
        let now = self.now();
        let passed = now - std::mem::replace(&mut self.last_tick, now);
        self.ticks += 1;
        (0..self.peers.len()).for_each(|index| self.hear(index));
        self.stats.age = now as u64;
        if self.discipline && !self.quit && self.control.state != State::Unset {
            let part = self.control.tick(now, passed);
            match self.clock.slew(part, passed) {
                Ok(()) => self.refused = None,
                Err(e) => self.refuse(self.system.offset, &e),
            }
            self.keep_rate();
        }
        if self.dhcp && now >= self.lease {
            self.lease = now + LEASE;
            self.follow_lease(Path::new(config::PNP));
        }
        let look = now >= self.scan;
        if look {
            self.scan = now + SCAN;
            if self.net.scan(now, &mut self.log) {
                self.access.own(self.net.own());
            }
        }
        self.revive(now, look);
        for index in 0..self.peers.len() {
            if let Some(question) = self.seek(index) {
                self.inquire(self.peers[index].id, question);
            }
        }
        self.orphan(now);
        self.count_given();
        if self.system.leap != 3 {
            let leap = self.leap_today(self.system.leap);
            if self.arm(leap) {
                self.tell(now);
            }
            self.save_battery(now);
        }
        if now >= self.hour {
            self.hour = now + HOUR;
            self.save_drift(false);
            self.write_system(now);
            self.renew_keys();
            self.write_security();
        }
        if now >= self.day {
            self.day = now + DAY;
            self.load_leaps();
        }
    }
    fn keep_rate(&mut self) {
        if self.quit && self.control.state == State::Unset || !self.discipline {
            return;
        }
        let rate = self.control.frequency;
        if self.rate != Some(rate) {
            match self.clock.rate(rate) {
                Ok(()) => self.rate = Some(rate),
                Err(e) => self.refuse(self.system.offset, &e),
            }
        }
    }
    fn tell(&mut self, now: f64) {
        let error = self.system.root_delay / 2.0 + self.system.dispersion(now);
        // The kernel moves the clock at midnight of the day on which it hears
        // of a leap second, and those end June or December.
        let leap = match self.system.leap {
            1 | 2 if !leap_day(unix()) => 0,
            leap => leap,
        };
        if self.discipline {
            if let Err(e) = self.clock.tell(error, self.system.jitter, leap, self.tai) {
                self.refuse(self.system.offset, &e);
            }
        }
    }
    /// tos orphan: a host that has had no server for some time gives its own
    /// time, so that those around it stay together.
    fn orphan(&mut self, now: f64) {
        let ready = self.rules.orphan < 16
            && self.system.peer.is_none()
            && now - self.alone >= self.rules.orphan_wait;
        if ready && self.system.refid != [127, 0, 0, 1] {
            self.system = System {
                leap: 0,
                stratum: self.rules.orphan.max(1),
                refid: [127, 0, 0, 1],
                event: self.system.event,
                events: self.system.events,
                ..System::new()
            };
        }
    }

    /// Whether today ends with a leap second: 1 for one more and 2 for one
    /// less. The file knows it, and without one the servers.
    fn leap_today(&self, servers: u8) -> u8 {
        let now = unix();
        if self.leaps.table.is_empty() || now >= self.leaps.expires {
            return servers;
        }
        match self.leaps.next(now) {
            Some((at, change)) if at - now <= 86400 => {
                if change > 0 { 1 } else { 2 }
            }
            _ => 0,
        }
    }
    /// True when the leap bits or the offset of TAI changed.
    fn arm(&mut self, leap: u8) -> bool {
        let tai = self.leaps.tai(unix());
        let changed = std::mem::replace(&mut self.tai, tai) != tai;
        let before = std::mem::replace(&mut self.system.leap, leap);
        match (before, leap) {
            (0 | 3, 1 | 2) => self.event(Happening::LeapArmed, ""),
            (1 | 2, 0) => self.event(Happening::LeapDisarmed, ""),
            _ => {}
        }
        changed || before != leap
    }
    fn load_leaps(&mut self) {
        let Some(path) = &self.files.leap else { return };
        let name = bu_quote::locale(path.as_os_str());
        let read = std::fs::read_to_string(path);
        let leaps = match read.and_then(|text| Leaps::parse(&text)) {
            Ok(leaps) if leaps == self.leaps => return,
            Ok(leaps) => leaps,
            // The table that is in use stays.
            Err(e) => {
                let reason = bu_diag::file_error(&e);
                return self.log.error(&format!("leapsecond file {name}: {reason}"));
            }
        };
        let signature = if leaps.signed { "good hash signature" } else { "no hash signature" };
        self.log.say("CLOCK", &format!("leapsecond file {name}: {signature}"));
        let (last, offset) = leaps.last();
        let (expire, last) = (leap::date(leaps.expires), leap::date(last));
        self.log.say(
            "CLOCK",
            &format!("leapsecond file {name}: loaded, expire={expire} last={last} ofs={offset}"),
        );
        let late = unix() - leaps.expires;
        if late >= 0 {
            let days = late / 86400;
            self.log.error(&format!("leapsecond file {name}: expired {days} days ago"));
        }
        self.leaps = leaps;
        let tai = self.leaps.tai(unix());
        self.event(Happening::Tai, &format!("{tai} leap {last} expire {expire}"));
    }

    /// Write the frequency when it changed by more than the threshold, which
    /// falls until it does. Its date tells `since` when the clock was last
    /// right, so the file is new each day also without a change, while
    /// another clock than that of this host is followed.
    fn save_drift(&mut self, end: bool) {
        let Some(path) = self.files.drift.clone().filter(|_| self.control.learned()) else {
            return;
        };
        let (now, frequency) = (self.now(), self.control.frequency);
        let own = |p: &Peer| p.clock.as_ref().is_some_and(|unit| unit.device.kind == Kind::Local);
        let followed = self.peers.iter().any(|p| Some(p.id) == self.system.peer && !own(p));
        let right = followed && self.system.leap != 3 && self.discipline;
        let old = right && now >= self.dated + DAY;
        if !old && self.written.is_some_and(|old| (old - frequency).abs() <= self.threshold) {
            if !end {
                self.threshold /= 2.0;
            }
            return;
        }
        let text = format!("{:.6}\n", frequency * 1e6);
        let mut temporary = path.clone().into_os_string();
        temporary.push(".TEMP");
        let temporary = PathBuf::from(temporary);
        let done = std::fs::write(&temporary, &text).and_then(|()| std::fs::rename(&temporary, &path));
        match done {
            Ok(()) => {
                (self.written, self.threshold) = (Some(frequency), self.nonvolatile);
                self.dated = if right { now } else { self.dated };
            }
            Err(e) => {
                let _ = std::fs::remove_file(&temporary);
                let name = bu_quote::locale(path.as_os_str());
                let reason = bu_diag::file_error(&e);
                self.log.error(&format!("cannot write frequency file {name}: {reason}"));
            }
        }
    }
    /// The battery clock is written on a thread: it waits for a full second.
    fn save_battery(&mut self, now: f64) {
        if self.refused.is_some() || !self.discipline || self.battery.is_infinite() {
            return;
        }
        if now >= self.battery {
            self.battery = now + BATTERY;
            // An account that may not open it leaves this to the kernel.
            if std::fs::OpenOptions::new().write(true).open(RTC).is_err() {
                self.battery = f64::INFINITY;
                return;
            }
            std::thread::spawn(|| crate::rtc::write(Path::new(RTC)));
        }
    }
    fn write_system(&mut self, now: f64) {
        let s = &self.served;
        let text = format!(
            "{} {} {} {} {} {} {} {} {} {} {} {}",
            (now - self.resets[Counters::System as usize]) as u64,
            s.received,
            s.processed,
            s.current,
            s.older,
            s.restricted,
            s.malformed,
            s.bad_auth,
            s.declined,
            s.limited,
            s.kisses,
            s.first,
        );
        self.write(Statistic::System, &text);
    }
}

fn add(sum: &mut Served, part: &Served) {
    sum.received += part.received;
    sum.current += part.current;
    sum.older += part.older;
    sum.first += part.first;
    sum.first_client += part.first_client;
    sum.first_zero += part.first_zero;
    sum.first_symmetric += part.first_symmetric;
    sum.malformed += part.malformed;
    sum.bad_auth += part.bad_auth;
    sum.declined += part.declined;
    sum.restricted += part.restricted;
    sum.limited += part.limited;
    sum.kisses += part.kisses;
    sum.processed += part.processed;
}

/// A server's address, or its name until that is known.
pub(super) fn name_of(peer: &Peer) -> String {
    match peer.address {
        Some(address) => address.ip().to_string(),
        None => String::from_utf8_lossy(&peer.source.host).into_owned(),
    }
}
/// The system clock in seconds since 1970.
pub(super) fn unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}
fn leap_day(now: i64) -> bool {
    let time = bu_time::Timestamp::new(now, 0).ok();
    let day = time.and_then(|t| bu_time::Zone::utc().format(t, "%m%d").ok());
    matches!(day.as_deref(), Some("0630" | "1231"))
}
/// The least change that two readings of the clock show, as a power of two.
fn precision() -> i8 {
    let mut least = 1.0f64;
    let mut last = Stamp::now();
    for _ in 0..1000 {
        let next = Stamp::now();
        let passed = next.since(last);
        if passed > 0.0 {
            least = least.min(passed);
        }
        last = next;
    }
    (least.log2().round() as i8).max(-30)
}
/// The address of this host that a server without one is shown with.
pub(super) const NOWHERE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{daemon, reply, Folder};

    fn hosts<C>(daemon: &Daemon<C>) -> Vec<String> {
        daemon.peers.iter().map(|p| format!("{}:{}", name_of(p), p.source.port)).collect()
    }

    #[test]
    fn a_pool_line_takes_no_place_of_its_own() {
        for most in [1, 3] {
            let mut daemon = daemon(&format!("pool time.example\ntos maxclock {most}"));
            let found = (1..=5).map(|i| SocketAddr::from(([192, 0, 2, i], 123))).collect();
            daemon.resolved(1, Ok(found));
            assert_eq!(daemon.peers.len(), 1 + most);
        }
    }

    #[test]
    fn one_name_for_two_kinds_of_address_or_two_ports() {
        let mut daemon = daemon(
            "server -4 time.example\nserver -6 time.example\nserver time.example port 1123",
        );
        for text in ["server -4 time.example", "server time.example", "server -6 time.example"] {
            let command = config::line(text.as_bytes()).unwrap().remove(0);
            assert!(daemon.apply(command).unwrap_err().contains("duplicate"), "{text}");
        }
    }

    #[test]
    fn unpeer_removes_the_last_server_of_a_name() {
        let mut daemon =
            daemon("server -4 time.example\nserver -6 time.example\npool pool.example");
        daemon.resolved(3, Ok(vec![([192, 0, 2, 1], 123).into()]));
        let mut unpeer = |text: &str| {
            let done = daemon.apply(config::line(text.as_bytes()).unwrap().remove(0));
            (done.is_ok(), daemon.peers.iter().map(|p| p.id).collect::<Vec<_>>())
        };
        // As Debian's ntpd does it, whatever kind of address the line names.
        assert_eq!(unpeer("unpeer -4 time.example"), (true, vec![1, 3, 4]));
        assert_eq!(unpeer("unpeer time.example"), (true, vec![3, 4]));
        assert_eq!(unpeer("unpeer pool.example"), (true, vec![4]));
        assert_eq!(unpeer("unpeer pool.example"), (false, vec![4]));
        assert_eq!(unpeer("unpeer 192.0.2.1"), (true, vec![]));
        // The pool goes before the server that it gave.
        let mut daemon = self::daemon("pool 192.0.2.1");
        daemon.resolved(1, Ok(vec![([192, 0, 2, 1], 123).into()]));
        for left in [vec![2], vec![]] {
            daemon.apply(config::line(b"unpeer 192.0.2.1").unwrap().remove(0)).unwrap();
            assert_eq!(daemon.peers.iter().map(|p| p.id).collect::<Vec<_>>(), left);
        }
    }

    #[test]
    fn a_name_takes_an_address_that_the_lease_does_not_have() {
        let folder = Folder::new("both", &[("pnp", "ntpserver 192.0.2.1\n")]);
        let mut daemon = daemon("");
        daemon.follow_lease(&folder.0.join("pnp"));
        daemon.apply(config::line(b"server time.example").unwrap().remove(0)).unwrap();
        let id = daemon.peers.last().unwrap().id;
        let both = vec![([192, 0, 2, 1], 123).into(), ([192, 0, 2, 2], 123).into()];
        daemon.resolved(id, Ok(both));
        assert_eq!(hosts(&daemon), ["192.0.2.1:123", "192.0.2.2:123"]);
    }

    #[test]
    fn statistics_take_only_answers_that_were_asked_for() {
        let folder = Folder::new("raw", &[]);
        let mut daemon = daemon(&format!(
            "server 192.0.2.1\nstatsdir {}/\nstatistics rawstats\nfilegen rawstats type none",
            folder.0.display()
        ));
        let request = daemon.peers[0].poll(0.0, 6, Stamp(7), 0.0).unwrap();
        let good = reply(&request, 0.0);
        let from = ([192, 0, 2, 1], 123).into();
        for (packet, lines) in [(Packet { origin: Stamp(8), ..good }, 0), (good, 1), (good, 1)] {
            let (at, when) = (Stamp::now(), Instant::now());
            daemon.arrived(&Arrival { port: 0, from, local: None, bytes: packet.bytes(), at, when }).unwrap();
            let text = std::fs::read_to_string(folder.0.join("rawstats")).unwrap_or_default();
            assert_eq!(text.lines().count(), lines, "{text}");
        }
    }

    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    #[test]
    fn a_guarded_file_is_not_reached_by_a_link() {
        let folder = Folder::new("link", &[("theirs", "theirs"), ("own", "")]);
        let mut daemon = daemon(&format!(
            "statsdir {}/\nstatistics protostats\nfilegen protostats type none",
            folder.0.display()
        ));
        let link = folder.0.join("protostats");
        std::os::unix::fs::symlink(folder.0.join("theirs"), &link).unwrap();
        let guard = Some((bu_sys::user_ids().1, bu_sys::effective_gid()));
        (daemon.log.guard, daemon.stats.held) = (guard, Some(Vec::new()));
        // The statistics wait for the account.
        daemon.write(Statistic::Protocol, "x");
        assert!(daemon.log.open(&link).is_err());
        assert!(daemon.log.open(&folder.0.join("own")).is_ok());
        assert_eq!(std::fs::read(folder.0.join("theirs")).unwrap(), b"theirs");
        // A link in front of it is fine from this account, which owns the folder too.
        let way = folder.0.join("way");
        std::os::unix::fs::symlink(".", &way).unwrap();
        assert!(daemon.log.open(&way.join("new")).is_ok());
        assert!(folder.0.join("new").is_file());
        // Without the rights of the superuser, a link is no harm.
        daemon.settle();
        let text = std::fs::read_to_string(&link).unwrap();
        assert!(text.lines().next().unwrap().ends_with(" x"), "{text}");
        assert_eq!(text.lines().count(), 3, "{text}");
    }

    #[test]
    fn only_the_servers_of_the_lease_go_with_it() {
        let folder = Folder::new("lease", &[("pnp", "ntpserver 192.0.2.1\nntpserver 192.0.2.2\n")]);
        let pnp = folder.0.join("pnp");
        let mut daemon = daemon("");
        daemon.follow_lease(&pnp);
        assert_eq!(hosts(&daemon), ["192.0.2.1:123", "192.0.2.2:123"]);
        // One of the lease, one that is not in it, and a name of another one.
        for text in ["server 192.0.2.1", "server 192.0.2.3", "server time.example"] {
            daemon.apply(config::line(text.as_bytes()).unwrap().remove(0)).unwrap();
        }
        let id = daemon.peers.last().unwrap().id;
        daemon.resolved(id, Ok(vec![([192, 0, 2, 2], 123).into()]));
        daemon.follow_lease(&pnp);
        std::fs::write(&pnp, "ntpserver 192.0.2.4\n").unwrap();
        daemon.follow_lease(&pnp);
        assert_eq!(
            hosts(&daemon),
            ["192.0.2.1:123", "192.0.2.3:123", "192.0.2.2:123", "192.0.2.4:123"]
        );
    }

    #[test]
    fn orphan_mode_waits_after_the_last_server_was_removed() {
        let mut daemon = daemon("server 192.0.2.1\ntos orphan 5 orphanwait 100");
        daemon.alone = -1000.0;
        daemon.system.peer = Some(1);
        daemon.demobilize(0);
        let now = daemon.now();
        daemon.orphan(now + 99.0);
        assert_eq!(daemon.system.stratum, 16);
        daemon.orphan(now + 101.0);
        assert_eq!(daemon.system.stratum, 5);
    }

    #[test]
    fn a_server_with_nts_needs_what_only_it_can_say() {
        let folder = Folder::new("nts-daemon", &[]);
        let mut jar = Jar::open(folder.0.join("keys"), 0).unwrap().0;
        let own = nts::Keys { aead: 15, there: vec![1; 32], back: vec![2; 32] };
        let mut daemon = daemon("server time.example nts");
        let gain = |jar: &mut Jar| {
            let session = nts::Session::new(own.clone(), vec![jar.make(&own).unwrap(); 2]);
            Ok(Gain { address: ([192, 0, 2, 1], 123).into(), session, said: String::new() })
        };
        assert_eq!(daemon.peers[0].needs_keys(), (true, true));
        daemon.agreed(1, gain(&mut jar));
        assert_eq!((daemon.peers[0].needs_keys(), daemon.peers[0].status() >> 14), ((false, false), 3));
        let mut number = 0;
        let mut talk = |daemon: &mut Daemon<_>, how: &str| {
            number += 1;
            let peer = &mut daemon.peers[0];
            let request = peer.poll(0.0, 6, Stamp(number), 0.0).unwrap();
            let mut asked = request.bytes();
            peer.nts.as_mut().unwrap().protect(&mut asked).unwrap();
            let Reading::Good(good) = nts::read(&asked, &mut jar) else { panic!() };
            let kiss = |refid: &[u8; 4]| Packet { leap: 3, stratum: 0, refid: *refid, ..reply(&request, 0.0) };
            let unique = &asked[HEADER + 4..HEADER + 36];
            for how in how.split_whitespace() {
                let refid = how.trim_start_matches(['+', '-']).as_bytes().try_into();
                let mut bytes = refid.map_or(reply(&request, 0.0), |refid| kiss(refid)).bytes();
                // Sealed, with the number of the request alone, or with nothing.
                match how.as_bytes()[0] {
                    b'+' => good.answer(&mut bytes, &good.fill(&mut jar).unwrap()).unwrap(),
                    b'-' => nts::refuse(&mut bytes, unique),
                    _ => {}
                }
                let (at, when) = (Stamp::now(), Instant::now());
                let from = ([192, 0, 2, 1], 123).into();
                daemon.arrived(&Arrival { port: 0, from, local: None, bytes, at, when }).unwrap();
            }
            let peer = &daemon.peers[0];
            (peer.reach & 1, peer.needs_keys().1)
        };
        assert_eq!(talk(&mut daemon, "+"), (1, false));
        let interval = daemon.peers[0].hpoll;
        // What nothing vouches for has no effect, and the answer that comes after it counts.
        for how in ["x", "-", "DENY", "-DENY", "-RSTR", "-RATE", "-INIT", "NTSN"] {
            assert_eq!(talk(&mut daemon, how), (0, false), "{how}");
            assert_eq!(talk(&mut daemon, &format!("{how} +")), (1, false), "{how}");
        }
        // New keys come only when the request after the refusal has no good answer either.
        assert_eq!(talk(&mut daemon, "-NTSN +"), (1, false));
        assert_eq!(talk(&mut daemon, "-NTSN"), (0, false));
        assert_eq!(talk(&mut daemon, "-NTSN"), (0, true));
        assert_eq!(talk(&mut daemon, "+"), (1, false));
        // A server that says no with its seal is asked again, and no more often.
        assert_eq!(talk(&mut daemon, "+DENY"), (0, false));
        assert_eq!((daemon.peers[0].denied, daemon.peers[0].hpoll), (false, interval));
        assert_eq!(talk(&mut daemon, "+"), (1, false));
        assert_eq!(daemon.nts.counts.client, [0, 13, 19]);
        assert_eq!(daemon.peers[0].attempts, 0);
    }

    #[test]
    fn no_other_line_takes_the_place_of_one_with_nts() {
        let gain = || {
            let keys = nts::Keys { aead: 15, there: vec![1; 32], back: vec![2; 32] };
            let session = nts::Session::new(keys, vec![vec![7; 100]]);
            Ok(Gain { address: ([192, 0, 2, 1], 123).into(), session, said: String::new() })
        };
        let other = "server 192.0.2.1";
        for text in ["server time.example nts", "pool time.example nts"] {
            // Which of the two is there first makes no difference.
            for (lines, id) in [(format!("{other}\n{text}"), 2), (format!("{text}\n{other}"), 1)] {
                let mut daemon = daemon(&lines);
                daemon.agreed(id, gain());
                let of = |p: &&Peer| p.address.is_some();
                let own: Vec<_> = daemon.peers.iter().filter(of).map(|p| p.nts.is_some()).collect();
                assert_eq!(own, [true], "{lines}");
                assert!(daemon.apply(config::line(other.as_bytes()).unwrap().remove(0)).is_err());
                assert_eq!(daemon.peers.iter().filter(of).count(), 1);
            }
        }
        // A line with a name takes another address, and one that finds none looks again later.
        let mut daemon = daemon("server time.example nts\nserver other.example\nserver third.example");
        let two = |daemon: &mut Daemon<_>, id| {
            daemon.resolved(id, Ok([1, 2].map(|i| ([192, 0, 2, i], 123).into()).to_vec()));
            daemon.peers.iter().map(|p| p.address.map_or(0, |a| a.to_string().as_bytes()[8] - b'0')).collect::<Vec<_>>()
        };
        assert_eq!(two(&mut daemon, 2), [0, 1, 0]);
        daemon.agreed(1, gain());
        assert_eq!((two(&mut daemon, 2), two(&mut daemon, 3)), (vec![1, 2, 0], vec![1, 2, 0]));
        assert!(daemon.peers[2].next > daemon.now() + KNOWN - 9.0);
    }

    /// What a time server of a test does.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum How {
        Good,
        Silent,
        Lost,
        Deny,
        Unset,
    }
    /// A daemon whose network, servers, and time are those of a test.
    struct World {
        daemon: Daemon<crate::tests::NoClock>,
        /// Whether there is a way out with IPv4 and with IPv6.
        ways: std::rc::Rc<std::cell::Cell<[bool; 2]>>,
        /// The time servers that those for keys name, and whether these give keys.
        servers: Vec<(SocketAddr, How)>,
        gives: bool,
        /// When keys were asked for.
        asked: Vec<f64>,
        number: u64,
    }
    impl World {
        fn new(text: &str, servers: &[&str]) -> Self {
            let mut daemon = daemon(text);
            let ways = std::rc::Rc::new(std::cell::Cell::new([true, false]));
            let own = ways.clone();
            daemon.net.probe = Box::new(move |to| match to {
                SocketAddr::V4(_) => own.get()[0].then_some([10, 0, 0, 1].into()),
                SocketAddr::V6(_) => own.get()[1].then_some([0x2001, 0xdb8, 0, 0, 0, 0, 0, 9].into()),
            });
            // What goes out ends here, at a port where nobody is.
            for all in ["0.0.0.0:0", "[::]:0"] {
                let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
                let all = all.parse().unwrap();
                daemon.net.add("all".into(), all, socket, (true, false), false, 0.0, &mut daemon.log);
            }
            let servers = servers.iter().map(|text| (text.parse().unwrap(), How::Good)).collect();
            Self { daemon, ways, servers, gives: true, asked: Vec::new(), number: 0 }
        }
        fn gain(&self, question: &Question) -> Result<Gain, String> {
            let all = self.servers.iter().map(|(address, _)| *address).collect();
            let found = ke::usable(all, question.turn, |a| (self.daemon.net.probe)(*a).is_some())?;
            let keys = nts::Keys { aead: 15, there: vec![1; 32], back: vec![2; 32] };
            let session = nts::Session::new(keys, vec![vec![7; 100]; nts::COOKIES]);
            let gain = Gain { address: found[0], session, said: String::new() };
            Some(gain).filter(|_| self.gives).ok_or("no keys".into())
        }
        /// Let `seconds` pass, in steps, until `end` is so. It is how long that took.
        fn pass(&mut self, seconds: f64, step: f64, end: impl Fn(&Self) -> bool) -> f64 {
            let start = self.daemon.now();
            while self.daemon.now() < start + seconds && !end(self) {
                self.daemon.started -= Duration::from_secs_f64(step);
                let now = self.daemon.now();
                self.daemon.revive(now, true);
                for index in 0..self.daemon.peers.len() {
                    if let Some(question) = self.daemon.seek(index) {
                        self.asked.push(now);
                        let result = self.gain(&question);
                        self.daemon.agreed(self.daemon.peers[index].id, result);
                    }
                }
                for id in self.daemon.peers.iter().map(|p| p.id).collect::<Vec<_>>() {
                    let index = self.daemon.peers.iter().position(|p| p.id == id && p.next <= now);
                    if let Some(index) = index {
                        assert!(!self.daemon.ask(index).unwrap());
                        self.answer(id, now);
                    }
                }
            }
            self.daemon.now() - start
        }
        fn answer(&mut self, id: u16, now: f64) {
            let Some(peer) = self.daemon.peers.iter_mut().find(|p| p.id == id) else { return };
            let (Some(cookie), Some(address)) = (peer.cookie(), peer.address) else { return };
            let how = self.servers.iter().find(|(own, _)| *own == address).map_or(How::Silent, |s| s.1);
            if how == How::Silent || (self.daemon.net.probe)(address).is_none() {
                return;
            }
            self.number += 1;
            let request = Packet { transmit: cookie, ..Packet::default() };
            let good = Packet { transmit: Stamp::now().plus(self.number as f64 * 1e-6), ..reply(&request, 0.0) };
            let kiss = |refid| Packet { leap: 3, stratum: 0, refid, ..good };
            let answer = match how {
                How::Lost => return assert!(peer.refused(&kiss(*b"NTSN"))),
                How::Deny => kiss(*b"DENY"),
                How::Unset => Packet { leap: 3, ..good },
                _ => good,
            };
            peer.answer(&answer, true, now, 1e-6);
            peer.nts.as_mut().unwrap().take(vec![vec![7; 100]]);
        }
        fn is_up(&self) -> bool {
            self.daemon.peers.iter().any(|p| p.reach & 1 != 0 && p.address.is_some())
        }
        /// The least and the greatest time between two questions since the one with this number.
        fn waits(&self, from: usize) -> (f64, f64) {
            let waits = self.asked[from..].windows(2).map(|pair| pair[1] - pair[0]);
            waits.fold((f64::INFINITY, 0.0), |(least, most), wait| (least.min(wait), most.max(wait)))
        }
    }
    const EIGHT: f64 = 8.0 * 1024.0;

    #[test]
    fn a_source_with_nts_gets_out_of_each_state() {
        let line = "server time.example nts";
        let [one, two] = ["192.0.2.1:9", "192.0.2.2:9"];
        // The one server is not good any more for a day, and the other one is.
        for how in [How::Silent, How::Lost, How::Deny, How::Unset] {
            let mut world = World::new(line, &[one, two]);
            world.pass(3.0 * HOUR, 5.0, |_| false);
            assert_eq!((world.asked.len(), world.daemon.peers[0].address), (1, Some(one.parse().unwrap())));
            world.servers[0].1 = how;
            world.daemon.peers[0].reach = 0;
            let took = world.pass(DAY, 5.0, World::is_up);
            assert_eq!(world.daemon.peers[0].address, Some(two.parse().unwrap()), "{how:?}");
            assert!(took < EIGHT + 1100.0, "{how:?} {took}");
        }
        // Both are not, and no keys come at all, for three days. Nobody is asked too often.
        for how in [How::Silent, How::Lost, How::Deny, How::Unset] {
            let mut world = World::new(line, &[one, two]);
            world.pass(3.0 * HOUR, 5.0, |_| false);
            world.servers.iter_mut().for_each(|server| server.1 = how);
            world.pass(1.5 * DAY, 5.0, |_| false);
            world.gives = false;
            world.pass(1.5 * DAY, 5.0, |_| false);
            let (least, most) = world.waits(1);
            assert!(least >= 10.0 && most < EIGHT + 1100.0, "{how:?} {least} {most}");
            (world.servers[1].1, world.gives) = (How::Good, true);
            let took = world.pass(DAY, 5.0, World::is_up);
            assert!(took < 2.0 * EIGHT, "{how:?} {took}");
        }
        // With another source, the wait may be longer than an hour, but not after that one is lost.
        let mut world = World::new(&format!("server 192.0.2.7 port 9\n{line}"), &[one]);
        world.gives = false;
        for _ in 0..3 * 24 * 60 {
            world.daemon.peers[0].reach = 1;
            world.pass(60.0, 30.0, |_| false);
        }
        assert!(world.waits(0).1 > 5.0 * HOUR);
        // It is lost some minutes after a question.
        let from = world.asked.len();
        while world.asked.len() == from || world.daemon.now() < world.asked[from] + 600.0 {
            world.daemon.peers[0].reach = 1;
            world.pass(60.0, 30.0, |_| false);
        }
        let from = from + 1;
        world.daemon.peers[0].reach = 0;
        assert!(world.pass(DAY, 5.0, |world| world.asked.len() > from) < 15.0);
        world.pass(DAY, 5.0, |_| false);
        assert!(world.asked.len() - from >= 23 && world.waits(from).1 < HOUR + 10.0);
    }

    #[test]
    fn an_outage_of_hours_ends_with_the_network() {
        for text in ["server time.example nts", "pool time.example nts"] {
            let mut world = World::new(text, &["192.0.2.1:9", "192.0.2.2:9", "192.0.2.3:9"]);
            // It begins without a network, and has one after a while, and then loses it.
            for hours in [1.0, 5.0, 30.0] {
                world.ways.set([false; 2]);
                let from = world.asked.len();
                world.pass(hours * HOUR, 5.0, |_| false);
                assert!(!world.is_up() && world.waits(from).1 < HOUR + 10.0, "{text} {hours}");
                // The name servers, say, are not there at once.
                world.ways.set([true, false]);
                world.gives = false;
                world.pass(15.0, 1.0, |_| false);
                world.gives = true;
                let took = world.pass(HOUR, 1.0, World::is_up);
                assert!(took < 15.0, "{text} {hours} {took}");
                world.pass(HOUR, 5.0, |_| false);
            }
        }
    }

    #[test]
    fn a_host_with_ipv4_alone_takes_no_other_address() {
        let six = "[2001:db8::1]:9";
        let mut world = World::new("server time.example nts", &[six, "192.0.2.1:9", "[2001:db8::2]:9"]);
        // The first question fails, so the next one would begin with another address.
        for turn in 0..4 {
            world.daemon.peers[0].turns = turn;
            world.daemon.peers[0].nts = None;
            world.pass(HOUR, 5.0, World::is_up);
            assert_eq!(hosts(&world.daemon), ["192.0.2.1:123"]);
        }
        // It had IPv6, and moved to a network without that.
        let mut world = World::new("server time.example nts", &[six, "192.0.2.1:9"]);
        world.ways.set([true; 2]);
        world.pass(HOUR, 5.0, World::is_up);
        assert_eq!(hosts(&world.daemon), ["2001:db8::1:123"]);
        world.pass(3.0 * HOUR, 5.0, |_| false);
        world.ways.set([true, false]);
        world.pass(EIGHT + 1100.0, 5.0, |world| world.is_up() && world.daemon.peers[0].address.unwrap().is_ipv4());
        assert_eq!(hosts(&world.daemon), ["192.0.2.1:123"]);
    }

    #[test]
    fn a_pool_of_few_servers_is_asked_for_weeks_and_not_too_often() {
        let mut world = World::new("pool time.example nts", &["192.0.2.1:9", "192.0.2.2:9", "192.0.2.3:9"]);
        world.pass(14.0 * DAY, 20.0, |_| false);
        assert_eq!(world.daemon.peers.len(), 4);
        let most = (14.0 * DAY / KNOWN) as usize + 9;
        assert!(world.asked.len() <= most && world.waits(3).1 < KNOWN + 30.0, "{}", world.asked.len());
        // One server ends, and another one is there, which takes its place soon.
        world.servers[2].1 = How::Silent;
        world.servers.push(("192.0.2.4:9".parse().unwrap(), How::Good));
        world.daemon.rules.maxclock = 3;
        world.pass(DAY, 5.0, |world| world.daemon.peers.len() < 4);
        let from = world.asked.len();
        assert!(world.pass(DAY, 5.0, |world| world.asked.len() > from) < 15.0);
        // The network goes for some hours, and each server of the pool with it.
        world.ways.set([false; 2]);
        world.pass(12.0 * HOUR, 5.0, |_| false);
        assert_eq!(world.daemon.peers.len(), 1);
        world.ways.set([true, false]);
        assert!(world.pass(HOUR, 1.0, World::is_up) < 15.0);
    }

    #[test]
    fn two_lines_with_nts_and_one_address_both_stay() {
        let mut world = World::new("server a.example nts\nserver b.example nts", &["192.0.2.1:9"]);
        world.pass(DAY, 5.0, |_| false);
        assert_eq!(hosts(&world.daemon), ["192.0.2.1:123", "b.example:123"]);
        // This is no failure, so the waits do not grow.
        assert!(world.waits(2).1 < KNOWN + 10.0);
        world.servers.push(("192.0.2.2:9".parse().unwrap(), How::Good));
        world.pass(3.0 * KNOWN, 5.0, |_| false);
        assert_eq!(hosts(&world.daemon), ["192.0.2.1:123", "192.0.2.2:123"]);
    }

    #[test]
    fn the_date_of_the_drift_file_is_new_each_day() {
        let folder = Folder::new("dated", &[("drift", "1.500000\n")]);
        let path = folder.0.join("drift");
        let mut daemon = daemon(&format!("server 192.0.2.1\nrefclock local\ndriftfile {}", path.display()));
        daemon.read_drift(&path);
        daemon.control.state = State::Synchronized;
        let mut save = |leap, peer, days: f64| {
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(UNIX_EPOCH).unwrap();
            daemon.started -= Duration::from_secs_f64(days * DAY);
            (daemon.system.leap, daemon.system.peer) = (leap, peer);
            daemon.save_drift(false);
            let new = std::fs::metadata(&path).unwrap().modified().unwrap() != UNIX_EPOCH;
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "1.500000\n");
            new
        };
        // Not before the clock is right.
        assert_eq!([save(3, Some(1), 0.0), save(0, None, 0.0)], [false, false]);
        assert_eq!([save(0, Some(1), 0.0), save(0, Some(1), 0.5), save(0, Some(1), 0.6)], [true, false, true]);
        // The clock of this host itself says nothing about that. The lines of the file come first.
        assert_eq!([save(0, Some(2), 9.0), save(0, Some(1), 0.0)], [false, true]);
    }

    #[test]
    fn the_clock_is_no_earlier_than_what_is_known() {
        let folder = Folder::new("since", &[("drift", "1.5\n")]);
        let mut daemon = daemon("");
        let built = daemon.since();
        assert!((1_798_000_000..=unix()).contains(&built), "{built}");
        daemon.files.drift = Some(folder.0.join("drift"));
        for (time, known) in [(built - 9, built), (built + 1_000_000, built + 1_000_000)] {
            let file = std::fs::File::options().write(true).open(folder.0.join("drift")).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(time as u64)).unwrap();
            assert_eq!(daemon.since(), known);
        }
    }

    #[test]
    fn questions_for_keys_get_rarer() {
        let mut daemon = daemon("server time.example nts");
        let peer = &mut daemon.peers[0];
        let mut waits = Vec::new();
        for _ in 0..40 {
            peer.ask_keys(0.0);
            waits.push(peer.retry.round() as u32);
        }
        assert_eq!((waits[..5].to_vec(), waits[39]), (vec![10, 15, 23, 34, 51], 432_000));
    }

    #[test]
    fn notrust_is_for_the_answers_of_servers_too() {
        for (flags, reach) in [("", 1), (" notrust", 0)] {
            let mut daemon =
                daemon(&format!("server 192.0.2.1\nrestrict 192.0.2.0/24{flags}\ntrustedkey 1"));
            daemon.keys.load(b"1 MD5 apple\n2 MD5 pear\n", &mut |_| {});
            for (key, reach) in [(None, reach), (Some(2), reach), (Some(1), 1)] {
                let request = daemon.peers[0].poll(0.0, 6, Stamp(7), 0.0).unwrap();
                let mut bytes = reply(&request, 0.0).bytes();
                if let Some(key) = key {
                    daemon.keys.sign(key, &mut bytes);
                }
                let from = ([192, 0, 2, 1], 123).into();
                let (at, when) = (Stamp::now(), Instant::now());
                daemon.arrived(&Arrival { port: 0, from, local: None, bytes, at, when }).unwrap();
                assert_eq!(daemon.peers[0].reach & 1, reach, "{flags} {key:?}");
            }
        }
    }
}
