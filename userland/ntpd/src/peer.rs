//! One server that is asked for the time: the peer and poll processes of
//! RFC 5905 (sections 8 to 10 and 13). Times called `now` are seconds of the
//! daemon's own clock, which nothing sets.
use crate::{
    clocks::{Kind, Measured, Unit},
    config::Source,
    nts::Session,
    packet::{Packet, CLIENT, SERVER},
    stamp::{exp2, Stamp},
};
use std::net::SocketAddr;

/// The rate at which an unwatched clock may go wrong, in seconds a second.
pub(super) const PHI: f64 = 15e-6;
const MAX_DISPERSION: f64 = 16.0;
const STAGES: usize = 8;
/// The packets of an iburst and of a burst, and the seconds between them.
const IBURST: u8 = 6;
const BURST: u8 = 8;
const GAP: f64 = 2.0;
/// Polls without an answer after which the interval grows.
const UNREACH: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Sample {
    pub offset: f64,
    pub delay: f64,
    pub dispersion: f64,
    pub at: f64,
}
const DUMMY: Sample =
    Sample { offset: 0.0, delay: MAX_DISPERSION, dispersion: MAX_DISPERSION, at: f64::NEG_INFINITY };

/// The bits of the flash variable, which say why a packet or a server is not
/// used. ntpq names them.
pub(super) mod flash {
    pub const DUPLICATE: u16 = 1;
    pub const BOGUS: u16 = 1 << 1;
    pub const DENIED: u16 = 1 << 3;
    pub const AUTH: u16 = 1 << 4;
    pub const UNSYNC: u16 = 1 << 5;
    pub const HEADER: u16 = 1 << 6;
    pub const STRATUM: u16 = 1 << 9;
    pub const DISTANCE: u16 = 1 << 10;
    pub const LOOP: u16 = 1 << 11;
    pub const UNREACH: u16 = 1 << 12;
}

/// The events of a server, as RFC 9327 numbers them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Event {
    Mobilize = 1,
    Demobilize,
    Unreachable,
    Reachable,
    Restart,
    RateExceeded = 7,
    AccessDenied,
    SystemPeer = 10,
    BadAuth = 12,
}
impl Event {
    pub fn name(self) -> &'static str {
        match self {
            Self::Mobilize => "mobilize",
            Self::Demobilize => "demobilize",
            Self::Unreachable => "unreachable",
            Self::Reachable => "reachable",
            Self::Restart => "restart",
            Self::RateExceeded => "rate_exceeded",
            Self::AccessDenied => "access_denied",
            Self::SystemPeer => "sys_peer",
            Self::BadAuth => "bad_auth",
        }
    }
}

struct Request {
    /// The number in the request that the answer has to bring back.
    cookie: Stamp,
    sent: Stamp,
    at: f64,
    /// Since when nothing has come, also where requests follow each other
    /// faster than a server is waited for.
    silent: f64,
}

#[derive(Default)]
pub(super) struct Counts {
    pub sent: u64,
    pub received: u64,
    pub bad_auth: u64,
    pub bogus: u64,
    pub duplicate: u64,
    /// How often it was too uncertain, and how often the others disagreed.
    pub far: u64,
    pub broken: u64,
}

pub(super) struct Peer {
    pub id: u16,
    pub source: Source,
    /// A line of the file made it, and not a pool or DHCP.
    pub configured: bool,
    /// DHCP offered it, and it goes when the lease no longer has it.
    pub leased: bool,
    /// Nothing until a name has been looked up, and never for a pool.
    pub address: Option<SocketAddr>,
    /// The address here that the server sees.
    pub local: Option<SocketAddr>,
    pub last: Packet,
    /// When the last request left and when the last answer came.
    pub sent: Stamp,
    pub received: Stamp,
    request: Option<Request>,
    previous: Stamp,
    pub filter: [Sample; STAGES],
    pub offset: f64,
    pub delay: f64,
    pub dispersion: f64,
    pub jitter: f64,
    /// When the sample that is in use came.
    pub updated: f64,
    /// When the dispersion was added up. It grows from then on.
    measured: f64,
    pub hpoll: i8,
    least: i8,
    pub reach: u8,
    pub unreach: u32,
    burst: u8,
    started: bool,
    /// The first burst is over, with or without an answer.
    pub tried: bool,
    pub next: f64,
    pub heard: Option<f64>,
    /// When it last became reachable or unreachable.
    pub reached: f64,
    /// The server said not to ask again.
    pub denied: bool,
    pub authentic: bool,
    pub selection: u8,
    pub events: u8,
    pub event: u8,
    /// What happened and was not reported yet.
    pub news: Vec<Event>,
    pub flash: u16,
    pub counts: Counts,
    /// What protects the packets, once a server has given keys.
    pub nts: Option<Session>,
    /// A thread is asking for keys since `asked`. The number is of the times
    /// that this was done since the last answer that was of use, and `retry`
    /// is when it is done again (RFC 8915 section 4.2).
    pub asking: bool,
    pub asked: f64,
    pub attempts: u32,
    pub retry: f64,
    /// How many of these found this host without a network. No server heard
    /// of them, so they count only until it is back.
    pub unsent: u32,
    /// The intervals that began since the last answer that was of use.
    idle: u32,
    /// There was a way to the address when that was last looked at.
    pub routed: bool,
    /// Another line had the address that came last, which is told once.
    pub known: bool,
    /// How often keys were asked for in all.
    pub turns: usize,
    /// A reference clock, which is read here.
    pub clock: Option<Unit>,
}

/// The first wait between two questions for keys, how much each one is longer
/// than the last, and the longest: ten seconds, one and a half, and five days.
const RETRY: (f64, f64, f64) = (10.0, 1.5, 432_000.0);
/// The wait after an address that another line has.
pub(super) const KNOWN: f64 = 1024.0;
/// The longest one for a host that has no other source.
const ALONE: f64 = 3600.0;
/// The intervals without an answer of use after which new keys are asked for.
const IDLE: u32 = 8;

impl Peer {
    pub fn new(id: u16, source: Source, configured: bool, now: f64) -> Self {
        let least = source.minpoll;
        let hpoll = if source.pool { 8 } else { least };
        Self {
            id,
            source,
            configured,
            leased: false,
            address: None,
            local: None,
            last: Packet::default(),
            sent: Stamp(0),
            received: Stamp(0),
            request: None,
            previous: Stamp(0),
            filter: [DUMMY; STAGES],
            offset: 0.0,
            delay: 0.0,
            dispersion: MAX_DISPERSION,
            jitter: 0.0,
            updated: f64::NEG_INFINITY,
            measured: now,
            hpoll,
            least,
            reach: 0,
            unreach: 0,
            burst: 0,
            started: false,
            tried: false,
            next: now,
            heard: None,
            reached: now,
            denied: false,
            authentic: false,
            selection: 0,
            events: 0,
            event: 0,
            news: Vec::new(),
            flash: 0,
            counts: Counts::default(),
            nts: None,
            asking: false,
            asked: f64::NEG_INFINITY,
            attempts: 0,
            retry: f64::NEG_INFINITY,
            unsent: 0,
            idle: 0,
            routed: true,
            known: false,
            turns: 0,
            clock: None,
        }
        .cleared()
    }
    fn cleared(mut self) -> Self {
        self.last = Packet { leap: 3, stratum: 16, refid: *b"INIT", ..Packet::default() };
        if self.source.pool {
            self.last.refid = *b"POOL";
        }
        self
    }
    /// Forget what was measured: the clock was set, or the server was silent.
    pub fn restart(&mut self, now: f64, why: &[u8; 4]) {
        self.last = Packet { leap: 3, stratum: 16, refid: *why, ..Packet::default() };
        self.unmeasure();
        self.request = None;
        (self.reach, self.unreach, self.burst, self.selection) = (0, 0, 0, 0);
        self.hpoll = self.least;
        (self.started, self.reached) = (false, now);
        self.next = now;
        self.note(Event::Restart);
    }

    fn unmeasure(&mut self) {
        self.filter = [DUMMY; STAGES];
        (self.offset, self.delay, self.jitter) = (0.0, 0.0, 0.0);
        self.dispersion = MAX_DISPERSION;
        self.updated = f64::NEG_INFINITY;
    }

    /// The state of RFC 9327: configured, keys in use, authentic, reachable,
    /// how the selection sees it, the number of events, and the last one.
    pub fn status(&self) -> u16 {
        u16::from(self.configured) << 15
            | u16::from(self.source.key != 0 || self.source.nts.is_some()) << 14
            | u16::from(self.authentic) << 13
            | u16::from(self.reach != 0) << 12
            | u16::from(self.source.pool) << 11
            | u16::from(self.selection) << 8
            | u16::from(self.events) << 4
            | u16::from(self.event)
    }
    pub fn note(&mut self, event: Event) {
        let code = event as u8;
        // The count is of the same event, and ends at its four bits.
        self.events = if self.event == code { (self.events + 1).min(15) } else { 1 };
        self.event = code;
        self.news.push(event);
    }

    /// It is time to ask. The request says nothing about this host but the
    /// version; the time it left stays here, and a number that nobody can
    /// guess stands in its place (RFC 8633 section 4, and RFC 9109).
    /// `constant` is the exponent of the loop's interval.
    pub fn poll(&mut self, now: f64, constant: i8, cookie: Stamp, spread: f64) -> Option<Packet> {
        if self.denied {
            self.next = f64::INFINITY;
            return None;
        }
        if self.burst > 0 {
            self.burst -= 1;
        } else {
            self.turn(now, constant);
        }
        let silent = match &self.request {
            Some(old) if self.tried => old.silent,
            _ => now,
        };
        self.next = if self.burst > 0 {
            now + GAP
        } else {
            self.tried = true;
            now + exp2(self.hpoll) * (1.0 - spread / 16.0)
        };
        self.sent = Stamp::now();
        self.request = Some(Request { cookie, sent: self.sent, at: now, silent });
        self.counts.sent += 1;
        Some(Packet {
            version: self.source.version,
            mode: CLIENT,
            precision: 32,
            transmit: cookie,
            ..Packet::default()
        })
    }
    /// Whether a reference clock said something since the last time, or had
    /// its first interval for that.
    pub fn is_due(&self, now: f64) -> bool {
        let ready = self.clock.as_ref().is_none_or(Unit::is_ready);
        self.started || ready || now - self.reached >= exp2(self.hpoll)
    }
    /// The same as a request and its answer for a reference clock. True means
    /// that there is a new sample.
    pub fn read(&mut self, measured: Option<Measured>, now: f64, constant: i8, own: i8) -> bool {
        self.source.iburst = true;
        self.poll(now, constant, Stamp(0), 0.0);
        self.request = None;
        let (Some(new), Some(unit)) = (measured, &self.clock) else { return false };
        let precision = unit.precision().unwrap_or(own);
        self.counts.received += 1;
        self.flash = 0;
        self.last = Packet {
            leap: new.leap,
            version: self.source.version,
            mode: SERVER,
            stratum: unit.device.stratum(),
            poll: self.hpoll,
            precision,
            refid: unit.device.refid(),
            reference: Stamp::now(),
            // Nobody corrects this host then, so it is not sure of its time.
            root_dispersion: if unit.device.kind == Kind::Local { 0.01 } else { 0.0 },
            ..Packet::default()
        };
        self.received = self.last.reference;
        self.heard = Some(now);
        self.authentic = false;
        if self.reach == 0 {
            self.reached = now;
            self.note(Event::Reachable);
        }
        self.reach |= 1;
        let sample = Sample {
            offset: new.offset + self.source.bias,
            delay: 0.0,
            dispersion: exp2(precision) + new.jitter,
            at: now,
        };
        self.shift(sample, now, exp2(own))
    }
    /// The request is sealed now and leaves, which is later than it was made.
    pub fn leave(&mut self, now: f64) {
        self.sent = Stamp::now();
        if let Some(request) = &mut self.request {
            (request.sent, request.at) = (self.sent, now);
        }
    }
    /// Whether keys are needed before anything can be asked, and whether new
    /// ones have to come, with an address. That is so when there was no answer
    /// of use for eight intervals, whatever the cause is, and sooner when it is
    /// plain that none can come: there is no cookie, or the server lost the
    /// keys and did not answer the request after that either.
    pub fn needs_keys(&self) -> (bool, bool) {
        let empty = self.nts.as_ref().is_none_or(|session| session.cookies.is_empty());
        let refused = self.nts.as_ref().and_then(|session| session.refused);
        let refused = refused.is_some_and(|at| self.counts.sent > at);
        (empty, empty || refused || self.idle >= IDLE)
    }
    /// Somebody asks for keys now. Until there is an answer of use, this counts
    /// as one more failure.
    pub fn ask_keys(&mut self, now: f64) {
        let (first, growth, most) = RETRY;
        (self.asking, self.asked) = (true, now);
        self.retry = now + (first * growth.powi(self.attempts.min(100) as i32)).min(most);
        self.attempts += 1;
        self.turns += 1;
    }
    /// When keys can be asked for again.
    pub fn due(&self, alone: bool) -> f64 {
        if alone { self.retry.min(self.asked + ALONE) } else { self.retry }
    }
    /// They can be asked for at once, or as soon as the least wait is over.
    pub fn hasten(&mut self, now: f64) {
        self.retry = self.retry.min(now.max(self.asked + RETRY.0));
    }
    /// The network is back.
    pub fn wake(&mut self, now: f64) {
        self.attempts = self.attempts.saturating_sub(std::mem::take(&mut self.unsent));
        self.next = self.next.min(now);
        self.hasten(now);
    }
    /// The keys gave an address that another line has, which is no failure.
    pub fn defer(&mut self, now: f64) {
        self.attempts = self.attempts.saturating_sub(1);
        self.retry = now + KNOWN;
        (self.tried, self.known) = (true, true);
    }
    /// New keys are here, for the server that has the address now.
    pub fn arm(&mut self, session: Session, now: f64) {
        (self.nts, self.idle, self.next) = (Some(session), 0, now);
        (self.routed, self.known) = (true, false);
    }
    /// It has another address, or none for now. What the old server said, and how often it
    /// wanted to be asked, is not about the new one.
    pub fn moved(&mut self, now: f64) {
        (self.least, self.denied) = (self.source.minpoll, false);
        self.restart(now, b"INIT");
    }
    /// It is time to ask, and there are no keys to do that with.
    pub fn miss(&mut self, now: f64, constant: i8) {
        if self.started {
            self.turn(now, constant);
            self.burst = 0;
        }
    }
    /// A new interval begins.
    fn turn(&mut self, now: f64, constant: i8) {
        self.idle = self.idle.saturating_add(1);
        // The first packet of an interval moves the register on.
        let old = self.reach;
        self.reach <<= 1;
        if self.started && self.reach & 7 == 0 {
            self.shift(DUMMY, now, 0.0);
        }
        if old != 0 && self.reach == 0 {
            self.reached = now;
            self.note(Event::Unreachable);
            self.authentic = false;
            self.unmeasure();
        }
        if self.reach == 0 {
            self.unreach += 1;
            if self.unreach > UNREACH && self.hpoll < self.source.maxpoll {
                self.unreach = 1;
                self.hpoll += 1;
            }
        } else {
            self.unreach = 0;
            self.hpoll = constant.clamp(self.least, self.source.maxpoll.max(self.least));
        }
        let first = !std::mem::replace(&mut self.started, true) || old != 0 && self.reach == 0;
        if self.source.iburst && first {
            self.burst = IBURST - 1;
        } else if self.source.burst && self.reach != 0 {
            self.burst = BURST - 1;
        }
    }
    /// Whether the first burst has ended and its last answer had time to come.
    pub fn exhausted(&self, now: f64) -> bool {
        self.denied || self.tried && self.request.as_ref().is_none_or(|r| now - r.silent >= GAP)
    }

    /// Take an answer that came at `now` on the daemon's clock. `trusted` is
    /// whether it had the key that it needs, if any. True means that there is
    /// a new sample.
    pub fn answer(&mut self, packet: &Packet, trusted: bool, now: f64, precision: f64) -> bool {
        self.counts.received += 1;
        self.flash = 0;
        if packet.transmit == self.previous && !packet.transmit.is_zero() {
            self.flash = flash::DUPLICATE;
            self.counts.duplicate += 1;
            return false;
        }
        let expected = self.request.as_ref().is_some_and(|r| r.cookie == packet.origin);
        if !expected || packet.mode != SERVER || packet.version != self.source.version {
            self.flash = flash::BOGUS;
            self.counts.bogus += 1;
            return false;
        }
        if !trusted {
            self.flash = flash::AUTH;
            self.counts.bad_auth += 1;
            if self.event != Event::BadAuth as u8 {
                self.note(Event::BadAuth);
            }
            return false;
        }
        let request = self.request.take().expect("a request was expected");
        self.previous = packet.transmit;
        self.heard = Some(now);
        if packet.stratum == 0 && packet.leap == 3 {
            self.kiss(packet, now);
            return false;
        }
        self.last = *packet;
        self.last.stratum = if packet.stratum == 0 { 16 } else { packet.stratum };
        // The local clock may be moved between a request and its answer, so
        // the time of arrival is that of the request and what passed since.
        let elapsed = now - request.at;
        let arrival = request.sent.plus(elapsed);
        self.received = arrival;
        if packet.leap == 3 || self.last.stratum >= 16 {
            self.flash |= flash::UNSYNC;
        }
        let distance = packet.root_delay / 2.0 + packet.root_dispersion;
        let held = packet.transmit.since(packet.receive);
        // A server that goes by its own clock alone names no time at which
        // that was set.
        let set = packet.reference;
        if packet.receive.is_zero()
            || packet.transmit.is_zero()
            || held < 0.0
            || distance >= MAX_DISPERSION
            || !set.is_zero() && packet.transmit.since(set) < 0.0
        {
            self.flash |= flash::HEADER;
        }
        if self.flash != 0 {
            return false;
        }
        (self.idle, self.attempts, self.unsent) = (0, 0, 0);
        self.authentic = true;
        if self.reach == 0 {
            self.reached = now;
            self.note(Event::Reachable);
        }
        self.reach |= 1;
        let there = packet.receive.since(request.sent);
        let back = packet.transmit.since(arrival);
        let sample = Sample {
            offset: (there + back) / 2.0 + self.source.bias,
            delay: (elapsed - held).max(precision),
            dispersion: exp2(packet.precision) + precision + PHI * elapsed,
            at: now,
        };
        self.shift(sample, now, precision)
    }

    /// The server lost the keys, which is all that it can say without them (RFC 8915 section
    /// 5.7). Anyone on the way can say so too, so the request still waits for its answer, and
    /// nothing changes but that new keys may be asked for later.
    pub fn refused(&mut self, packet: &Packet) -> bool {
        let expected = self.request.as_ref().is_some_and(|r| r.cookie == packet.origin);
        let kiss = packet.stratum == 0 && packet.leap == 3 && packet.refid == *b"NTSN";
        if !(expected && kiss && packet.mode == SERVER) {
            return false;
        }
        self.counts.received += 1;
        self.flash = flash::AUTH;
        if let Some(session) = &mut self.nts {
            session.refused.get_or_insert(self.counts.sent);
        }
        true
    }
    /// A kiss-o'-death packet (RFC 5905 section 7.4).
    fn kiss(&mut self, packet: &Packet, now: f64) {
        match &packet.refid {
            // A server that keys vouch for is asked again at its usual interval, as Debian's
            // ntpd does it. Nobody else could take its place.
            b"DENY" | b"RSTR" if self.source.nts.is_some() => {
                self.last.refid = packet.refid;
                self.burst = 0;
                self.flash = flash::DENIED;
                self.note(Event::AccessDenied);
            }
            b"DENY" | b"RSTR" => {
                self.restart(now, &packet.refid);
                self.denied = true;
                self.flash = flash::DENIED;
                self.note(Event::AccessDenied);
            }
            b"RATE" => {
                self.last.refid = packet.refid;
                self.burst = 0;
                self.tried = true;
                self.least = (self.least + 1).max(packet.poll.min(17)).min(17);
                self.hpoll = self.hpoll.max(self.least);
                self.next = now + exp2(self.hpoll);
                self.note(Event::RateExceeded);
            }
            // The server has no time to give yet.
            _ => {
                self.last.refid = packet.refid;
                self.flash = flash::UNSYNC;
            }
        }
    }

    /// The number that the answer to the last request needs, for a server in a test.
    #[cfg(test)]
    pub fn cookie(&self) -> Option<Stamp> {
        self.request.as_ref().map(|request| request.cookie)
    }

    /// The clock filter: of the last eight samples, the one with the least
    /// delay is the best. False when that one was used before.
    fn shift(&mut self, sample: Sample, now: f64, precision: f64) -> bool {
        self.filter.rotate_right(1);
        self.filter[0] = sample;
        let mut sorted = self.filter;
        for stage in &mut sorted {
            stage.dispersion = aged(stage, now);
        }
        sorted.sort_by(|a, b| a.delay.total_cmp(&b.delay));
        let best = sorted[0];
        self.dispersion = sorted.iter().rev().fold(0.0, |sum, s| (sum + s.dispersion) / 2.0);
        if best.at == f64::NEG_INFINITY {
            return false;
        }
        let others = sorted.iter().skip(1).filter(|s| s.at != f64::NEG_INFINITY);
        let count = others.clone().count().max(1) as f64;
        let square: f64 = others.map(|s| (s.offset - best.offset).powi(2)).sum();
        self.jitter = (square / count).sqrt().max(precision);
        self.measured = now;
        if best.at <= self.updated {
            return false;
        }
        (self.offset, self.delay, self.updated) = (best.offset, best.delay, best.at);
        true
    }
    /// How far off the offset can be, as far as the packets say: half of the
    /// way there and back, and what the clocks can have gained since. The
    /// root distance has much more for a server that has answered a few times
    /// alone, which hides a wrong one behind the others for a while.
    pub fn error(&self, now: f64, least: f64) -> f64 {
        let used = self.filter.iter().find(|s| s.at == self.updated);
        ((self.last.root_delay + self.delay) / 2.0).max(least)
            + self.last.root_dispersion
            + used.map_or(self.dispersion, |s| s.dispersion_at(now))
            + self.jitter
    }
    /// The root distance: the error, and how little is known of the server.
    pub fn distance(&self, now: f64, least: f64) -> f64 {
        ((self.last.root_delay + self.delay) / 2.0).max(least)
            + self.last.root_dispersion
            + self.dispersion
            + PHI * (now - self.measured).max(0.0)
            + self.jitter
    }
}

/// A sample gets less certain with its age.
fn aged(sample: &Sample, now: f64) -> f64 {
    if sample.at == f64::NEG_INFINITY {
        return MAX_DISPERSION;
    }
    (sample.dispersion + PHI * (now - sample.at)).min(MAX_DISPERSION)
}
impl Sample {
    pub fn dispersion_at(&self, now: f64) -> f64 {
        aged(self, now)
    }
}
