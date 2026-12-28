//! A run of echo requests (RFC 792 and RFC 4443), as iputils's ping has it.
use crate::{
    options::{self, Options, Parsed},
    report::{loss, reply_time, trouble, Millis, Times},
    show,
};
use bu_inet::{
    echo::{checksum, Sent},
    reason, Family,
};
use bu_sys::{
    handlers::caught,
    icmp6::{interface_index, interface_name, source, Message, Setting, Socket, Trouble},
    signal::{sigaction, Sigaction, SIGINT, SIGQUIT},
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    os::fd::AsFd,
    process::ExitCode,
    time::{Duration, Instant, SystemTime},
};

/// The shortest interval for a user who is not root.
const USER_INTERVAL: Duration = Duration::from_millis(2);
/// The same for a multicast destination.
const USER_MULTICAST: Duration = Duration::from_secs(1);
/// How long a flood waits for a reply before the next request.
const FLOOD_WAIT: Duration = Duration::from_millis(10);
/// How long to wait for a name server.
const NAME_WAIT: Duration = Duration::from_secs(2);
/// The payload starts with the time it was sent when it has this much room.
const STAMP: usize = 16;

/// The end of a run that cannot start or go on.
pub struct Stop {
    pub status: u8,
    pub reason: OsString,
    /// Whether to point to --help.
    usage: bool,
}

impl Stop {
    pub fn new(status: u8, reason: impl Into<OsString>) -> Self {
        Self {
            status,
            reason: reason.into(),
            usage: false,
        }
    }
    pub fn usage(reason: OsString) -> Self {
        Self {
            status: bu_diag::TROUBLE,
            reason,
            usage: true,
        }
    }
    /// A system call that failed.
    fn call(what: &str, error: &io::Error) -> Self {
        Self::new(bu_diag::TROUBLE, format!("{what}: {}", reason(error)))
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::new(bu_diag::FAILURE, bu_diag::write_error(&error))
    }
}

/// Whether an address is good on one link only, so that it needs a scope.
fn link_local(ip: Ipv6Addr) -> bool {
    let [first, second, ..] = ip.octets();
    first == 0xfe && second & 0xc0 == 0x80 || first == 0xff && second & 0x0f == 2
}

/// An address with its interface's name if it is link-local, or with the
/// number of any other scope.
fn scoped(address: SocketAddr) -> String {
    let SocketAddr::V6(address) = address else {
        return address.ip().to_string();
    };
    let (ip, scope) = (address.ip(), address.scope_id());
    match scope {
        0 => ip.to_string(),
        _ => match interface_name(scope).filter(|_| link_local(*ip)) {
            Some(name) => format!("{ip}%{}", String::from_utf8_lossy(&name)),
            None => format!("{ip}%{scope}"),
        },
    }
}

pub struct Target {
    pub address: SocketAddr,
    /// The name that the lines at the start and at the end have.
    pub name: Vec<u8>,
    /// Whether the user gave the address itself.
    numeric: bool,
}

/// Find a host's address. What follows a `%` is the scope of an IPv6 one: a
/// number, or the name of an interface for a link-local address.
pub fn resolve(host: &OsStr, family: Family) -> Result<Target, Stop> {
    let fail = |reason: &str| {
        let mut text = host.to_os_string();
        text.push(": ");
        text.push(reason);
        Stop::new(bu_diag::TROUBLE, text)
    };
    let unknown = || fail("Name or service not known");
    let wrong_family = || fail("Address family for hostname not supported");
    let bytes = host.as_encoded_bytes();
    let literal = |address: SocketAddr| match family.has(&address) {
        true => Ok(Target {
            address,
            name: bytes.to_vec(),
            numeric: true,
        }),
        false => Err(wrong_family()),
    };
    let text = host.to_str().unwrap_or("");
    let (address, scope) = text
        .split_once('%')
        .map_or((text, None), |(ip, scope)| (ip, Some(scope)));
    if let Ok(ip) = address.parse::<Ipv6Addr>() {
        let scope = match scope {
            None => 0,
            Some(scope) => interface_index(scope.as_bytes())
                .ok()
                .filter(|_| link_local(ip))
                .or_else(|| scope.parse().ok())
                .ok_or_else(unknown)?,
        };
        return literal(SocketAddrV6::new(ip, 0, 0, scope).into());
    }
    if let Some(ip) = bu_inet::inet_aton(bytes) {
        return literal((ip, 0).into());
    }
    if text.is_empty() || text.contains([':', '%']) {
        return Err(unknown());
    }
    let (canonical, addresses) = bu_inet::named_endpoints(bytes, 0, Family::Any)
        .map_err(|error| fail(bu_inet::lookup_reason(&error)))?;
    let (at, address) = addresses
        .iter()
        .enumerate()
        .find(|(_, address)| family.has(address))
        .ok_or_else(wrong_family)?;
    // The canonical name belongs to the first address, and only IPv4 shows it.
    let name = if at == 0 && address.is_ipv4() {
        canonical
    } else {
        bytes.to_vec()
    };
    Ok(Target {
        address: *address,
        name,
        numeric: false,
    })
}

/// One request, which its sequence number finds.
#[derive(Clone, Copy)]
pub struct Request {
    pub sent: Sent,
    /// The number of this request, counted from 1.
    pub number: u64,
    pub answered: bool,
}

/// What a payload holds: the time it was sent, where there is room for it, and
/// then the pattern over and over, or bytes that count up from their place.
pub fn payload(size: usize, pattern: Option<&[u8]>, sent: SystemTime) -> Vec<u8> {
    let start = if size >= STAMP { STAMP } else { 0 };
    let fill = |at: usize| match pattern {
        Some(pattern) if !pattern.is_empty() => pattern[(at - start) % pattern.len()],
        _ => at as u8,
    };
    let since = sent
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let mut data = Vec::with_capacity(size);
    if start > 0 {
        data.extend(since.as_secs().to_ne_bytes());
        data.extend(u64::from(since.subsec_micros()).to_ne_bytes());
    }
    data.extend((start..size).map(fill));
    data
}

/// The identifier and the sequence number of an echo message of this type.
fn echo(data: &[u8], kind: u8) -> Option<(u16, u16)> {
    let header = data
        .first_chunk::<8>()
        .filter(|header| header[..2] == [kind, 0])?;
    Some((
        u16::from_be_bytes([header[4], header[5]]),
        u16::from_be_bytes([header[6], header[7]]),
    ))
}

/// The types of a request and of a reply.
pub const fn kinds(six: bool) -> (u8, u8) {
    if six {
        (128, 129)
    } else {
        (8, 0)
    }
}

/// When to send, and when to stop.
pub struct Schedule {
    count: Option<u64>,
    /// The time between two requests, or the least of it.
    interval: Duration,
    /// Send as soon as a reply arrives.
    on_reply: bool,
    /// How long to wait for that reply.
    patience: Duration,
    preload: u64,
    linger: Option<Duration>,
    /// Whether there is a deadline, which keeps requests going past the count.
    deadline: bool,
}

/// What happened so far.
#[derive(Default)]
pub struct Progress {
    pub sent: u64,
    pub received: u64,
    pub duplicates: u64,
    /// Replies with a wrong checksum, which count as no reply.
    pub corrupted: u64,
    pub errors: u64,
    /// The highest request that got a reply.
    pub answered: u64,
    /// The times of the first and the last request.
    pub first: Option<Instant>,
    pub last: Option<Instant>,
    /// The most requests that were under way when a reply arrived.
    pub pipe: u64,
    pub times: Times,
}

impl Progress {
    /// Something came back for this request.
    fn answer(&mut self, number: u64) {
        self.answered = self.answered.max(number);
        self.pipe = self.pipe.max(self.sent - number + 1);
    }
}

pub enum Next {
    Send,
    Finish,
    /// Wait for a message until then, or without a limit.
    Wait(Option<Instant>),
}

impl Schedule {
    pub fn new(o: &Options, root: bool) -> Self {
        let least = if root { Duration::ZERO } else { USER_INTERVAL };
        let interval = match o.interval {
            Some(interval) => interval,
            None if o.adaptive => least,
            None if o.flood => Duration::ZERO,
            None => Duration::from_secs(1),
        };
        Self {
            count: o.count,
            interval,
            on_reply: o.adaptive || interval.is_zero(),
            patience: if o.adaptive {
                Duration::from_secs(1)
            } else {
                FLOOD_WAIT
            },
            preload: o.preload,
            linger: o.linger,
            deadline: o.deadline.is_some(),
        }
    }

    pub fn next(&self, progress: &Progress, now: Instant) -> Next {
        let Some(last) = progress.last else {
            return Next::Send;
        };
        let enough = self.count.is_some_and(|count| {
            let all_sent = progress.sent >= count && !self.deadline;
            progress.received >= count || all_sent && progress.received + progress.errors >= count
        });
        if enough || self.deadline && progress.errors > 0 {
            return Next::Finish;
        }
        if self.deadline || self.count.is_none_or(|count| progress.sent < count) {
            let at = if progress.sent < self.preload {
                last
            } else if self.on_reply && progress.sent - progress.answered >= self.preload {
                last + self.interval.max(self.patience)
            } else {
                last + self.interval
            };
            return if now >= at {
                Next::Send
            } else {
                Next::Wait(Some(at))
            };
        }
        // All are sent. Without any reply the linger time counts, and else
        // twice the longest round trip so far.
        let wait = if progress.received == 0 {
            self.linger
        } else {
            Some(
                Duration::from_micros(2 * progress.times.max)
                    .max(self.interval)
                    .max(FLOOD_WAIT),
            )
        };
        match wait.map(|wait| last + wait) {
            Some(at) if now >= at => Next::Finish,
            at => Next::Wait(at),
        }
    }
}

pub struct Run<'a> {
    pub name: &'a str,
    pub o: &'a Options,
    pub socket: Socket,
    pub target: Target,
    pub identifier: u16,
    pub schedule: Schedule,
    pub progress: Progress,
    /// The latest requests, by sequence number.
    pub requests: Vec<Option<Request>>,
    pub buffer: Vec<u8>,
    /// The names found so far, where names are wanted.
    pub names: Option<HashMap<IpAddr, Option<Vec<u8>>>>,
    /// The route that the last reply recorded.
    pub route: Vec<u8>,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

impl Run<'_> {
    /// Whether to print a line for each message.
    fn lines(&self) -> bool {
        !self.o.quiet && !self.o.flood
    }

    fn stamp(&mut self) -> io::Result<()> {
        if self.o.stamps {
            let now = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default();
            write!(self.out, "[{}.{:06}] ", now.as_secs(), now.subsec_micros())?;
        }
        Ok(())
    }

    /// An address, after its name if it has one.
    fn who(&mut self, address: SocketAddr) -> Vec<u8> {
        let text = scoped(address);
        let ip = address.ip();
        let name = self.names.as_mut().and_then(|names| {
            let name = names
                .entry(ip)
                .or_insert_with(|| bu_dns::name_of(ip, NAME_WAIT));
            name.clone()
        });
        match name {
            Some(name) => [name.as_slice(), b" (", text.as_bytes(), b")"].concat(),
            None => text.into(),
        }
    }

    /// Print what a flood shows for one event.
    fn mark(&mut self, text: &str) -> io::Result<()> {
        if self.o.flood && !self.o.quiet {
            self.out.write_all(text.as_bytes())?;
            self.out.flush()?;
        }
        Ok(())
    }

    fn send(&mut self) -> io::Result<()> {
        let number = self.progress.sent + 1;
        let sequence = number as u16;
        if self.o.missing && number > 1 && self.lines() {
            let last = usize::from(sequence.wrapping_sub(1));
            if self.requests[last].is_some_and(|request| !request.answered) {
                self.stamp()?;
                writeln!(self.out, "no answer yet for icmp_seq={last}")?;
            }
        }
        let sent = Sent::now();
        let six = self.target.address.is_ipv6();
        let mut packet = vec![kinds(six).0, 0, 0, 0];
        packet.extend(self.identifier.to_be_bytes());
        packet.extend(sequence.to_be_bytes());
        packet.extend(payload(self.o.size, self.o.pattern.as_deref(), sent.wall()));
        if !six {
            let sum = checksum(&packet);
            packet[2..4].copy_from_slice(&sum.to_be_bytes());
        }
        let at = usize::from(sequence);
        if self.requests.len() <= at {
            self.requests.resize(at + 1, None);
        }
        self.requests[at] = Some(Request {
            sent,
            number,
            answered: false,
        });
        let now = Instant::now();
        self.progress.first.get_or_insert(now);
        self.progress.last = Some(now);
        self.progress.sent = number;
        self.mark(".")?;
        let target = (!self.o.connect).then_some(self.target.address);
        let mut result = self.socket.send(&packet, target);
        // A send also reports an error that an earlier request met. That one
        // waits in the queue, and this request was not sent.
        if result.is_err() && self.errors()? {
            result = self.socket.send(&packet, target);
        }
        if let Err(error) = result {
            self.progress.errors += 1;
            if self.o.flood {
                self.mark("E")?;
            } else {
                writeln!(self.err, "{}: sendmsg: {}", self.name, reason(&error))?;
            }
        }
        if let Some(identifier) = self.socket.identifier() {
            self.identifier = identifier;
        }
        Ok(())
    }

    /// Report the errors that wait in the queue. True if there was one.
    fn errors(&mut self) -> io::Result<bool> {
        let mut found = false;
        while let Ok(Some(message)) = self.socket.error(&mut self.buffer) {
            found = true;
            if let (Some(trouble), Some(from)) = (message.trouble, message.from) {
                let request = echo(&self.buffer[..message.size], kinds(from.is_ipv6()).0);
                self.trouble(request, trouble, from)?;
            }
        }
        Ok(found)
    }

    /// Report an error about one of this run's requests.
    fn trouble(
        &mut self,
        request: Option<(u16, u16)>,
        error: Trouble,
        from: SocketAddr,
    ) -> io::Result<()> {
        let Some((_, sequence)) = request.filter(|(identifier, _)| *identifier == self.identifier)
        else {
            return Ok(());
        };
        if error.target != self.target.address.ip() {
            return Ok(());
        }
        let Some(Some(request)) = self.requests.get(usize::from(sequence)) else {
            return Ok(());
        };
        self.progress.errors += 1;
        if error.target.is_ipv4() {
            self.progress.answer(request.number);
        }
        self.mark("\x08E")?;
        if self.lines() {
            self.stamp()?;
            let who = self.who(from);
            write!(self.out, "From ")?;
            self.out.write_all(&who)?;
            writeln!(self.out, " icmp_seq={sequence} {}", trouble(error))?;
        }
        Ok(())
    }

    /// An error on a host without an error queue arrives as a message, with
    /// the packet it is about after its own header.
    fn quoted(&mut self, message: &Message, from: SocketAddr) -> io::Result<()> {
        if cfg!(any(target_os = "linux", target_os = "breenix")) {
            return Ok(());
        }
        let found = quotation(&self.buffer[..message.size], from.is_ipv6());
        found.map_or(Ok(()), |(error, request)| {
            self.trouble(request, error, from)
        })
    }

    pub fn reply(&mut self, message: &Message, from: SocketAddr) -> io::Result<()> {
        let data = &self.buffer[..message.size];
        let (_, kind) = kinds(from.is_ipv6());
        let Some((identifier, sequence)) =
            echo(data, kind).filter(|(id, _)| *id == self.identifier)
        else {
            return Ok(());
        };
        let Some(Some(request)) = self.requests.get_mut(usize::from(sequence)) else {
            return Ok(());
        };
        let body = &data[8..];
        let sent = payload(self.o.size, self.o.pattern.as_deref(), request.sent.wall());
        let ip = self.target.address.ip();
        // A broadcast address answers with those of its hosts.
        let many = ip.is_multicast() || self.o.broadcast && ip.is_ipv4();
        let stranger = !many && from.ip() != ip;
        // Another host's reply with another payload answers another command
        // that uses the same identifier.
        if stranger && body != sent {
            return Ok(());
        }
        let short = body.len() < sent.len();
        // What a small payload has is not looked at.
        let wrong = (STAMP..body.len().min(sent.len())).find(|at| !short && body[*at] != sent[*at]);
        let mut text = wrong.map_or(Vec::new(), |at| show::difference(body, at, sent[at]));
        let corrupted = from.is_ipv4() && checksum(data) != 0;
        let duplicate = !corrupted && std::mem::replace(&mut request.answered, true);
        let arrival = message.time.filter(|_| !self.o.user_time);
        let micros = u64::try_from(request.sent.elapsed(arrival).as_micros()).unwrap_or(u64::MAX);
        let number = request.number;
        let progress = &mut self.progress;
        if duplicate {
            progress.duplicates += 1;
        } else {
            *(if corrupted {
                &mut progress.corrupted
            } else {
                &mut progress.received
            }) += 1;
            progress.answer(number);
        }
        let timed = self.o.size >= STAMP;
        if timed {
            progress.times.add(micros);
        }
        self.mark("\x08 \x08")?;
        if self.lines() {
            self.stamp()?;
            let who = self.who(from);
            write!(self.out, "{} bytes from ", message.size)?;
            self.out.write_all(&who)?;
            write!(self.out, ": icmp_seq={sequence}")?;
            if self.o.verbose && (self.socket.raw || self.o.identifier.is_some()) {
                write!(self.out, " ident={identifier}")?;
            }
            if let Some(hops) = message.hops {
                write!(self.out, " ttl={hops}")?;
            }
            if short {
                write!(self.out, " (truncated)")?;
            } else if timed {
                write!(self.out, " time={} ms", reply_time(micros, self.o.precise))?;
            }
            if duplicate && (!many || self.o.verbose) {
                write!(self.out, " (DUP!)")?;
            }
            if corrupted {
                write!(self.out, " (BAD CHECKSUM!)")?;
            }
            if stranger {
                write!(self.out, " (DIFFERENT ADDRESS!)")?;
            }
        }
        if self.o.audible && !self.o.quiet {
            write!(self.out, "\x07")?;
        }
        if self.lines() {
            let mut route = std::mem::take(&mut self.route);
            show::options(&mut text, &message.options, &mut route, |ip| {
                self.who((ip, 0).into())
            });
            self.route = route;
            self.out.write_all(&text)?;
            writeln!(self.out)?;
        }
        Ok(())
    }

    /// Handle the messages that have arrived, up to the last one wanted.
    fn drain(&mut self) -> io::Result<()> {
        loop {
            self.errors()?;
            if matches!(
                self.schedule.next(&self.progress, Instant::now()),
                Next::Finish
            ) {
                return Ok(());
            }
            let message = match self.socket.receive(&mut self.buffer) {
                Ok(message) => message,
                // Nothing waits, or an earlier request met an error, which the
                // queue details.
                Err(_) => return Ok(()),
            };
            let Some(from) = message.from else {
                continue;
            };
            match (from.is_ipv6(), self.buffer.first()) {
                (true, Some(1..=4)) | (false, Some(3 | 4 | 11 | 12)) => {
                    self.quoted(&message, from)?
                }
                _ => self.reply(&message, from)?,
            }
        }
    }

    fn run(&mut self) -> io::Result<()> {
        let (stops, asks) = (caught(SIGINT), caught(SIGQUIT));
        let mut answered_asks = asks;
        sigaction(SIGINT, Some(&Sigaction::counted()), None)?;
        sigaction(SIGQUIT, Some(&Sigaction::counted()), None)?;
        let end = self.o.deadline.map(|time| Instant::now() + time);
        while caught(SIGINT) == stops {
            if caught(SIGQUIT) != answered_asks {
                answered_asks = caught(SIGQUIT);
                self.status()?;
            }
            let now = Instant::now();
            if end.is_some_and(|end| now >= end) {
                break;
            }
            let until = match self.schedule.next(&self.progress, now) {
                Next::Finish => break,
                Next::Send => {
                    self.send()?;
                    if self.progress.sent >= self.o.preload {
                        self.drain()?;
                    }
                    continue;
                }
                Next::Wait(until) => until,
            };
            let until = [until, end].into_iter().flatten().min();
            let wait = until.map_or(Duration::from_secs(3600), |until| {
                until.saturating_duration_since(now)
            });
            match bu_sys::screen::poll_input(Some(self.socket.as_fd()), wait) {
                Ok(true) => self.drain()?,
                Ok(false) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// The totals so far, for the quit signal.
    fn status(&mut self) -> io::Result<()> {
        let Progress {
            sent,
            received,
            times,
            ..
        } = &self.progress;
        let lost = sent.saturating_sub(*received) * 100 / sent.max(&1);
        write!(self.err, "\r{received}/{sent} packets, {lost}% loss")?;
        if !times.is_empty() {
            write!(self.err, ", min/avg/ewma/max = {} ms", times.status())?;
        }
        writeln!(self.err)
    }

    fn summary(&mut self) -> io::Result<()> {
        let Progress {
            sent,
            received,
            duplicates,
            corrupted,
            errors,
            pipe,
            times,
            ..
        } = &self.progress;
        let out = &mut *self.out;
        write!(out, "\n--- ")?;
        out.write_all(&self.target.name)?;
        write!(
            out,
            " ping statistics ---\n{sent} packets transmitted, {received} received"
        )?;
        if *duplicates > 0 {
            write!(out, ", +{duplicates} duplicates")?;
        }
        if *corrupted > 0 {
            write!(out, ", +{corrupted} corrupted")?;
        }
        if *errors > 0 {
            write!(out, ", +{errors} errors")?;
        }
        let span = match (self.progress.first, self.progress.last) {
            (Some(first), Some(last)) => last - first,
            _ => Duration::ZERO,
        };
        writeln!(
            out,
            ", {}% packet loss, time {}ms",
            loss(*sent, *received),
            span.as_millis()
        )?;
        if !times.is_empty() {
            write!(out, "rtt min/avg/max/mdev = {} ms", times.summary())?;
        }
        if *pipe > 1 {
            write!(
                out,
                "{}pipe {pipe}",
                if times.is_empty() { "" } else { ", " }
            )?;
        }
        if !times.is_empty() {
            if *sent > 1 && (self.o.flood || self.schedule.on_reply) {
                let gap = Millis((span.as_micros() / u128::from(sent - 1)) as u64);
                write!(out, ", ipg/ewma {gap}/{} ms", times.smooth())?;
            }
        }
        writeln!(out)?;
        out.flush()
    }

    fn exit(&self) -> ExitCode {
        let short = self.schedule.deadline
            && self
                .o
                .count
                .is_some_and(|count| self.progress.received < count);
        ExitCode::from(if self.progress.received == 0 || short {
            bu_diag::FAILURE
        } else {
            bu_diag::SUCCESS
        })
    }
}

/// The error that a message holds, and the identifier and the sequence number
/// of the request that it quotes.
pub fn quotation(data: &[u8], six: bool) -> Option<(Trouble, Option<(u16, u16)>)> {
    let (header, packet) = data.split_first_chunk::<8>()?;
    // The protocol, the destination, and the length of the header that the
    // request had.
    let (protocol, target, length) = if six {
        (
            *packet.get(6)?,
            IpAddr::from(*packet.get(24..)?.first_chunk::<16>()?),
            40,
        )
    } else {
        let target = IpAddr::from(*packet.get(16..)?.first_chunk::<4>()?);
        (packet[9], target, usize::from(packet[0] & 15) * 4)
    };
    if protocol != if six { 58 } else { 1 } {
        return None;
    }
    let info = match (six, header[0]) {
        (false, 3) => u16::from_be_bytes([header[6], header[7]]).into(),
        (false, _) => header[4].into(),
        (true, _) => u32::from_be_bytes([header[4], header[5], header[6], header[7]]),
    };
    let error = Trouble {
        target,
        kind: header[0],
        code: header[1],
        info,
    };
    Some((error, echo(packet.get(length..)?, kinds(six).0)))
}

/// The interface of `-I`.
struct Device<'a> {
    name: &'a OsStr,
    index: u32,
}

/// Set what the options ask of the socket.
fn configure(
    socket: &Socket,
    o: &Options,
    six: bool,
    name: &str,
    err: &mut dyn Write,
) -> Result<(), Stop> {
    let set = |setting, value: Option<i32>, what: &str| match value
        .map(|value| socket.set(setting, value))
    {
        Some(Err(error)) => Err(Stop::call(what, &error)),
        _ => Ok(()),
    };
    let named = |six_name: &'static str, name: &'static str| if six { six_name } else { name };
    if o.debug {
        // Linux lets only an administrator set it, and then nothing reads it.
        let _ = socket.set(Setting::Debug, 1);
    }
    set(Setting::DontRoute, o.direct.then_some(1), "SO_DONTROUTE")?;
    set(
        Setting::MulticastLoop,
        o.no_loop.then_some(0),
        named("IPV6_MULTICAST_LOOP", "IP_MULTICAST_LOOP"),
    )?;
    if !six && o.hops == Some(0) {
        // Linux says so itself. macOS takes it, and no request leaves.
        return Err(Stop::new(
            bu_diag::TROUBLE,
            "cannot set unicast time-to-live: Invalid argument",
        ));
    }
    set(
        Setting::UnicastHops,
        o.hops,
        named("IPV6_UNICAST_HOPS", "cannot set unicast time-to-live"),
    )?;
    set(
        Setting::MulticastHops,
        o.hops,
        named("IPV6_MULTICAST_HOPS", "cannot set multicast time-to-live"),
    )?;
    set(
        Setting::TrafficClass,
        o.class,
        named("IPV6_TCLASS", "IP_TOS"),
    )?;
    set(
        Setting::Discovery,
        o.discovery,
        named("IPV6_MTU_DISCOVER", "IP_MTU_DISCOVER"),
    )?;
    if !six {
        set(Setting::Broadcast, o.broadcast.then_some(1), "SO_BROADCAST")?;
        let options = show::request(o.route, o.stamps_option);
        if !options.is_empty() {
            socket
                .send_options(&options)
                .map_err(|error| Stop::call("IP_OPTIONS", &error))?;
        }
    }
    // The BSDs' buffers hold 8 KiB, and a request to this host comes back
    // together with its reply.
    let larger =
        cfg!(any(target_os = "macos", target_os = "freebsd")).then_some(4 * o.size as i32 + 16384);
    set(Setting::SendBuffer, o.send_buffer.or(larger), "SO_SNDBUF")?;
    set(Setting::ReceiveBuffer, larger, "SO_RCVBUF")?;
    if let Some(mark) = o.mark {
        if let Err(error) = socket.set(Setting::Mark, mark as i32) {
            writeln!(
                err,
                "{name}: WARNING: failed to set mark: {mark}: {}",
                reason(&error)
            )?;
            if error.kind() == io::ErrorKind::PermissionDenied {
                let need = "cap_net_admin+p or cap_net_raw+p (since Linux 5.17)";
                writeln!(err, "{name}: => missing {need} capability?")?;
            }
        }
    }
    socket.request_details();
    Ok(())
}

fn open(o: &Options, six: bool, name: &str, err: &mut dyn Write) -> Result<Socket, Stop> {
    Socket::open(six, o.identifier == Some(0)).or_else(|(error, raw)| {
        let kind = if raw { "SOCK_RAW" } else { "SOCK_DGRAM" };
        writeln!(err, "{name}: socktype: {kind}")?;
        let stop = Stop::call("socket", &error);
        if error.kind() != io::ErrorKind::PermissionDenied {
            return Err(stop);
        }
        writeln!(err, "{name}: {}", stop.reason.display())?;
        // icmp(4) and icmp6(4) on FreeBSD have only raw sockets, which are root's.
        Err(Stop::new(
            stop.status,
            if cfg!(target_os = "freebsd") {
                "=> FreeBSD lets only root open an ICMP socket"
            } else {
                "=> missing cap_net_raw+p capability or setuid?"
            },
        ))
    })
}

/// Whether to print names. Those of a numeric host or a flood take an option.
fn wants_names(o: &Options, numeric: bool, name: &str, err: &mut dyn Write) -> io::Result<bool> {
    if let Some(names) = o.names {
        return Ok(names);
    }
    if numeric || o.flood {
        return Ok(false);
    }
    let off = std::env::var_os("IPUTILS_PING_PTR_LOOKUP").is_some_and(|value| value == "0");
    if off {
        writeln!(
            err,
            "{name}: WARNING: reverse DNS resolution (PTR lookup) disabled, enforce with -H"
        )?;
    }
    Ok(!off)
}

pub fn start(
    name: &str,
    o: &Options,
    root: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<ExitCode, Stop> {
    for warning in &o.warnings {
        writeln!(err, "{name}: {warning}")?;
    }
    // A wrong host or interface is reported as such, even to a user who may
    // not open the socket.
    let mut target = resolve(&o.host, o.family)?;
    let six = target.address.is_ipv6();
    let most = o.most(six);
    if o.size > most {
        let range = format!("out of range: 0 <= value <= {most}");
        return Err(Stop::new(
            bu_diag::FAILURE,
            format!("invalid -s value: '{}': {range}", o.size),
        ));
    }
    let device = match &o.device {
        None => None,
        Some(name) => {
            let shown = bu_diag::option_value(name);
            let unknown = |_| match six {
                true => Stop::new(bu_diag::TROUBLE, format!("unknown iface: {shown}")),
                false => Stop::new(
                    bu_diag::TROUBLE,
                    format!("SO_BINDTODEVICE {shown}: No such device"),
                ),
            };
            Some(Device {
                name,
                index: interface_index(name.as_encoded_bytes()).map_err(unknown)?,
            })
        }
    };
    let socket = open(o, six, name, err)?;
    let names = wants_names(o, target.numeric, name, err)?;
    if let Some(pattern) = o.pattern.as_ref().filter(|_| !o.quiet) {
        write!(out, "PATTERN: 0x")?;
        pattern
            .iter()
            .try_for_each(|byte| write!(out, "{byte:02x}"))?;
        writeln!(out)?;
    }
    configure(&socket, o, six, name, err)?;

    let schedule = Schedule::new(o, root);
    let mut many = target.address.ip().is_multicast();
    let ambiguous = match target.address {
        SocketAddr::V6(address) => link_local(*address.ip()) && address.scope_id() == 0,
        SocketAddr::V4(_) => false,
    };
    if ambiguous && !socket.raw {
        let hint = "use: address%<ifname|scope-id>";
        writeln!(
            err,
            "{name}: Warning: IPv6 link-local address on ICMP datagram socket may require ifname or scope-id => {hint}"
        )?;
    }
    let none = || -> SocketAddr {
        if six {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        }
    };
    let mut local = match (&device, &mut target.address) {
        (Some(device), SocketAddr::V6(address)) if ambiguous => {
            let device_name = bu_diag::option_value(device.name);
            writeln!(
                err,
                "{name}: Warning: source address might be selected on device other than: {device_name}"
            )?;
            address.set_scope_id(device.index);
            none()
        }
        (device, address) => {
            let device = device
                .as_ref()
                .map(|device| (device.name.as_encoded_bytes(), device.index));
            let mut local = source(*address, device, false);
            if !six
                && local
                    .as_ref()
                    .is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
            {
                if !o.broadcast {
                    let question = "Do you want to ping broadcast? Then -b. If not, check your local firewall rules";
                    return Err(Stop::new(bu_diag::TROUBLE, question));
                }
                writeln!(err, "WARNING: pinging broadcast address")?;
                many = true;
                local = source(*address, device, true);
            }
            match local {
                Ok(local) => local,
                Err(_) if ambiguous => none(),
                Err(error) => return Err(Stop::call("connect", &error)),
            }
        }
    };
    if many && !root && schedule.interval < USER_MULTICAST {
        let kind = if six { "multicast" } else { "broadcast" };
        let reason = format!(
            "minimal interval for {kind} ping for user must be >= 1000 ms, use -i 1 (or higher)"
        );
        return Err(Stop::new(bu_diag::TROUBLE, reason));
    }
    // 0.0.0.0 is this host.
    if !six && target.address.ip().is_unspecified() {
        target.address.set_ip(local.ip());
    }
    let shown = scoped(target.address);
    let ip = target.address.ip();
    let near = matches!(ip, IpAddr::V6(ip) if link_local(ip));
    if let Some(source) = o.source.filter(|source| source.is_ipv6() == six) {
        local = SocketAddr::new(source, 0);
    }
    if let Some(device) = &device {
        let bound = socket.bind_device(device.name.as_encoded_bytes(), device.index);
        if ip.is_multicast() {
            let what = if six {
                "IPV6_MULTICAST_IF"
            } else {
                "IP_MULTICAST_IF"
            };
            socket
                .set(Setting::MulticastInterface, device.index as i32)
                .map_err(|error| Stop::call(what, &error))?;
        } else if let Err(error) = bound {
            // The scope alone picks a link-local address's interface.
            if o.sticky || !near {
                return Err(Stop::call(
                    &format!("SO_BINDTODEVICE {}", bu_diag::option_value(device.name)),
                    &error,
                ));
            }
        }
    }
    let wanted = o.identifier.filter(|identifier| *identifier != 0);
    let port =
        wanted.filter(|_| !socket.raw && cfg!(any(target_os = "linux", target_os = "breenix")));
    if o.sticky || port.is_some() {
        let mut address = if o.sticky { local } else { none() };
        address.set_port(port.unwrap_or(0));
        if let (SocketAddr::V6(address), SocketAddr::V6(target)) = (&mut address, target.address) {
            address.set_scope_id(if link_local(*address.ip()) {
                target.scope_id()
            } else {
                0
            });
        }
        let what = if six { "bind icmp socket" } else { "bind" };
        socket
            .bind(address)
            .map_err(|error| Stop::call(what, &error))?;
    }
    if o.connect {
        socket
            .connect(target.address)
            .map_err(|error| Stop::call("connect", &error))?;
    }

    write!(out, "PING ")?;
    out.write_all(&target.name)?;
    write!(out, " ({shown})")?;
    if o.sticky || device.is_some() {
        write!(out, " from {} ", scoped(local))?;
        out.write_all(
            device
                .as_ref()
                .map_or(&[], |device| device.name.as_encoded_bytes()),
        )?;
        write!(out, ":")?;
    }
    if six {
        writeln!(out, " {} data bytes", o.size)?;
    } else {
        // With the ICMP header, and the IPv4 header and its options.
        let whole = o.size + 8 + 20 + show::request(o.route, o.stamps_option).len();
        writeln!(out, " {}({whole}) bytes of data.", o.size)?;
    }
    if !root && schedule.interval < USER_INTERVAL {
        let reason =
            "cannot flood, minimal interval for user must be >= 2 ms, use -i 0.002 (or higher)";
        return Err(Stop::new(bu_diag::TROUBLE, reason));
    }
    let mut run = Run {
        name,
        o,
        socket,
        target,
        identifier: wanted.unwrap_or(std::process::id() as u16),
        schedule,
        progress: Progress::default(),
        requests: Vec::new(),
        buffer: vec![0; 65535 + 48],
        names: names.then(HashMap::new),
        route: Vec::new(),
        out,
        err,
    };
    run.run()?;
    run.summary()?;
    Ok(run.exit())
}

/// Run the command. The family is the one that its name asks for.
pub fn main(name: &str, version: &str, family: Family, args: &[OsString]) -> ExitCode {
    let diagnostics = bu_diag::Diagnostics(name);
    let root = bu_sys::user_ids().0 == 0;
    let mut out = bu_sys::stdout();
    let mut err = io::LineWriter::new(bu_sys::messages().lock());
    let help = |out: &mut dyn Write| write!(out, "Usage: {name} [options] HOST\n{}", options::HELP);
    let stop = match options::parse(args, family, root) {
        Ok(Parsed::Help) => return diagnostics.finish(help(&mut out), bu_diag::SUCCESS),
        // As seen of the reference.
        Ok(Parsed::Usage) => return diagnostics.finish(help(&mut err), bu_diag::TROUBLE),
        Ok(Parsed::Version) => {
            let result = writeln!(out, "{}", bu_diag::version_line(name, version));
            return diagnostics.finish(result, bu_diag::SUCCESS);
        }
        Ok(Parsed::Run(o)) => match start(name, &o, root, &mut out, &mut err) {
            Ok(status) => return status,
            Err(stop) => stop,
        },
        Err(stop) => stop,
    };
    let _ = out.flush();
    let mut line = OsString::from(format!("{name}: "));
    line.push(&stop.reason);
    line.push("\n");
    if stop.usage {
        line.push(format!("Try '{name} --help' for more information.\n"));
    }
    let _ = err
        .write_all(line.as_encoded_bytes())
        .and_then(|()| err.flush());
    ExitCode::from(stop.status)
}
