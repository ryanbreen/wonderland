//! IPv4 echo requests with separate send and final-reply deadlines, and the
//! IPv6 form of ping -6 and ping6.
#![forbid(unsafe_code)]
use bu_inet::echo::{named, Kind, Message, Sent, Session, What};
use bu_opt::{
    Arg::{Flag, Required},
    Spec,
};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGINT},
    socket::{self, Setting},
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    net::Ipv4Addr,
    os::fd::AsFd,
    path::Path,
    process::ExitCode,
    time::{Duration, Instant, SystemTime},
};
mod show;
mod six;
#[cfg(test)]
mod tests;

const HELP: &str = "Usage: ping [OPTION]... HOST...
Measure IPv4 echo delivery and round-trip times.
  -4                    use IPv4 only
  -6                    use IPv6 only, with the options of 'ping -6 --help'
  -c, --count=N         send N requests
  -d, --debug           turn on debugging of the socket
  -f, --flood           send as fast as replies come, or 100 times a second
  -i, --interval=SEC    seconds between requests (default 1)
  -l, --preload=N       send N requests at once first
  -n, --numeric         show no host names
  -p, --pattern=HEX     fill the data with these bytes
  -q, --quiet           omit individual replies
  -r, --ignore-routing  send only to a host on a directly attached network
  -R, --route           ask each router to record its address
  -s, --size=N          data bytes per request (default 56)
  -t, --type=TYPE       send requests of this type: echo, timestamp, address,
                          or mask; also --echo, --timestamp, --address, and
                          --mask
  -T, --tos=N           set the type of service
      --ttl=N           set the time to live
      --ip-timestamp=F  ask each router for its time alone (tsonly) or with its
                          address (tsaddr)
  -v, --verbose         show the identifier and the request that an error quotes
  -V, --version         show the version
  -w, --timeout=SEC     stop after this long
  -W, --linger=SEC      wait this long after the last send (default 10)
A host with an IPv6 address and no IPv4 address gets the IPv6 form.
Interrupt to print the totals and stop.";

const MISSING: &str = "missing host operand";
const TRY: &str = "\nTry 'ping --help' or 'ping --usage' for more information.";

const UNKNOWN: &str = "unknown host";

/// What the routers on the way add to the packets.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Record {
    Nothing,
    Route,
    Times,
    AddressesAndTimes,
}
impl Record {
    /// An option of RFC 791 with as many free places as a header has room for.
    fn option(self) -> Vec<u8> {
        let (start, size): (&[u8], _) = match self {
            Record::Nothing => return Vec::new(),
            Record::Route => (&[7, 39, 4], 40),
            Record::Times => (&[68, 40, 5, 0], 40),
            Record::AddressesAndTimes => (&[68, 36, 5, 1], 36),
        };
        let mut option = start.to_vec();
        option.resize(size, 0);
        option
    }
}

struct Options<'a> {
    ipv4: bool,
    version: bool,
    kind: Kind,
    record: Record,
    verbose: bool,
    /// One or more.
    hosts: Vec<&'a OsStr>,
    count: Option<u64>,
    interval: Duration,
    linger: Duration,
    size: usize,
    quiet: bool,
    flood: bool,
    numeric: bool,
    debug: bool,
    attached: bool,
    preload: u64,
    pattern: Vec<u8>,
    service: Option<u8>,
    ttl: Option<u8>,
    timeout: Option<Duration>,
}

/// A whole number as C reads it, in decimal, octal, or hexadecimal.
fn number(text: &str, low: u64, high: u64) -> Result<u64, OsString> {
    let digits = |text: &str, base| {
        let whole = !text.is_empty() && text.chars().all(|c| c.is_digit(base));
        whole.then(|| u64::from_str_radix(text, base).unwrap_or(u64::MAX))
    };
    let value = match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        Some(hex) => digits(hex, 16),
        None if text.len() > 1 && text.starts_with('0') => digits(text, 8),
        None => digits(text, 10),
    };
    match value {
        None => Err(format!("invalid value (`{text}' near `{text}')").into()),
        Some(n) if n < low => Err(format!("option value too small: {text}").into()),
        Some(n) if n > high => Err(format!("option value too big: {text}").into()),
        Some(n) => Ok(n),
    }
}
/// The bytes of -p: two digits each, but one for the last of an odd number,
/// and no more than 16.
fn pattern(text: &str) -> Result<Vec<u8>, OsString> {
    let digits: Option<Vec<u8>> = text
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect();
    let Some(digits) = digits else {
        return Err(format!("error in pattern near {text}").into());
    };
    let bytes = digits.chunks(2).take(16);
    Ok(bytes
        .map(|pair| pair.iter().fold(0, |byte, digit| byte << 4 | digit))
        .collect())
}

/// An error in the use of the options, which has its own status.
fn usage(error: &OsStr) -> OsString {
    let mut text = error.to_owned();
    text.push(TRY);
    text
}

/// The type of request with this name.
fn kind(name: &str) -> Option<Kind> {
    match name.to_ascii_lowercase().as_str() {
        "echo" => Some(Kind::Echo),
        "timestamp" => Some(Kind::Timestamp),
        "address" | "mask" => Some(Kind::Mask),
        _ => None,
    }
}

impl<'a> Options<'a> {
    fn parse(args: &'a [OsString]) -> Result<Self, OsString> {
        let parsed = bu_opt::getopt_native(
            &[
                Spec::short_only("ipv4", '4'),
                Spec::new("quiet", Some('q'), Flag),
                Spec::new("count", Some('c'), Required),
                Spec::new("interval", Some('i'), Required),
                Spec::new("linger", Some('W'), Required),
                Spec::new("size", Some('s'), Required),
                Spec::new("debug", Some('d'), Flag),
                Spec::new("flood", Some('f'), Flag),
                Spec::new("preload", Some('l'), Required),
                Spec::new("numeric", Some('n'), Flag),
                Spec::new("pattern", Some('p'), Required),
                Spec::new("ignore-routing", Some('r'), Flag),
                Spec::new("tos", Some('T'), Required),
                Spec::new("ttl", None, Required),
                Spec::new("timeout", Some('w'), Required),
                Spec::new("route", Some('R'), Flag),
                Spec::new("ip-timestamp", None, Required),
                Spec::new("type", Some('t'), Required),
                Spec::new("echo", None, Flag),
                Spec::new("timestamp", None, Flag),
                Spec::new("address", None, Flag),
                Spec::new("mask", None, Flag),
                Spec::new("verbose", Some('v'), Flag),
                Spec::new("version", Some('V'), Flag),
            ],
            args,
        )
        .map_err(|e| usage(&e))?;
        let version = parsed.options.iter().any(|opt| opt.name == "version");
        if parsed.operands.is_empty() && !version {
            return Err(usage(MISSING.as_ref()));
        }
        let paced = parsed.options.iter().any(|opt| opt.name == "interval");
        let mut o = Self {
            ipv4: false,
            version,
            kind: Kind::Echo,
            record: Record::Nothing,
            verbose: false,
            hosts: parsed.operands.clone(),
            flood: false,
            numeric: false,
            debug: false,
            attached: false,
            preload: 0,
            pattern: Vec::new(),
            service: None,
            ttl: None,
            timeout: None,
            count: None,
            interval: Duration::from_secs(1),
            linger: Duration::from_secs(10),
            size: 56,
            quiet: false,
        };
        for opt in parsed.options {
            let value = opt.value.unwrap_or_default();
            let invalid = || {
                let mut e = OsString::from(format!("invalid {}: ", opt.name));
                e.push(value);
                e
            };
            let v = value.to_str().ok_or_else(invalid)?;
            match opt.name {
                "quiet" => o.quiet = true,
                "ipv4" => o.ipv4 = true,
                "count" => o.count = Some(number(v, 0, u64::MAX)?).filter(|n| *n > 0),
                "interval" => {
                    let sec = v
                        .parse::<f64>()
                        .ok()
                        .filter(|n| (0.001..=f64::from(i32::MAX)).contains(n))
                        .ok_or_else(invalid)?;
                    o.interval = Duration::from_secs_f64(sec);
                }
                "linger" => o.linger = Duration::from_secs(number(v, 1, i32::MAX as u64)?),
                "size" => o.size = number(v, 0, 65507)? as usize,
                "debug" => o.debug = true,
                "flood" => o.flood = true,
                "numeric" => o.numeric = true,
                "ignore-routing" => o.attached = true,
                "preload" => {
                    let n = v.parse().ok().filter(|n| *n <= i32::MAX as u64);
                    o.preload = n.ok_or_else(|| format!("invalid preload value ({v})"))?;
                }
                "pattern" => o.pattern = pattern(v)?,
                "tos" => o.service = Some(number(v, 0, 255)? as u8),
                "ttl" => o.ttl = Some(number(v, 1, 255)? as u8),
                "timeout" => o.timeout = Some(Duration::from_secs(number(v, 1, i32::MAX as u64)?)),
                // A route wins over the times.
                "route" => o.record = Record::Route,
                "ip-timestamp" => {
                    let times = match v.to_ascii_lowercase().as_str() {
                        "tsonly" => Record::Times,
                        "tsaddr" => Record::AddressesAndTimes,
                        _ => return Err(format!("unsupported timestamp type: {v}").into()),
                    };
                    if o.record != Record::Route {
                        o.record = times;
                    }
                }
                "type" => {
                    let unknown = || format!("unsupported packet type: {v}");
                    o.kind = kind(v).ok_or_else(unknown)?;
                }
                "verbose" => o.verbose = true,
                "version" => {}
                name => o.kind = kind(name).ok_or_else(invalid)?,
            }
        }
        if o.flood && paced {
            return Err("-f and -i incompatible options".into());
        }
        if o.flood {
            o.interval = Duration::from_millis(10);
        }
        Ok(o)
    }
    /// Set what the command line asks for on the socket.
    fn prepare(&self, session: &Session) -> io::Result<()> {
        for (setting, value) in [
            (Setting::Debug, self.debug.then_some(1)),
            (Setting::SkipRouting, self.attached.then_some(1)),
            (Setting::TypeOfService, self.service.map(i32::from)),
            (Setting::TimeToLive, self.ttl.map(i32::from)),
        ] {
            if let Some(value) = value {
                socket::set(session.socket().as_fd(), setting, value)?;
            }
        }
        Ok(())
    }
    /// The data of a request.
    fn data(&self) -> Vec<u8> {
        match self.kind {
            Kind::Echo if self.pattern.is_empty() => (0..self.size).map(|i| i as u8).collect(),
            Kind::Echo => self.pattern.iter().copied().cycle().take(self.size).collect(),
            Kind::Timestamp => {
                let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
                let ms = now.unwrap_or_default().as_millis() % 86_400_000;
                let mut times = (ms as u32).to_be_bytes().to_vec();
                times.resize(12, 0);
                times
            }
            Kind::Mask => vec![0; 4],
        }
    }
    fn deadline(&self, at: Instant, sent: u64) -> Instant {
        at + if self.count == Some(sent) {
            self.linger
        } else {
            self.interval
        }
    }
}

// Keep the last 4096 sends, even for an indefinite run, and whether each one
// has a reply, so that a duplicate does not inflate delivery.
const WINDOW: usize = 4096;
struct Pending<T>(Vec<Option<(u16, T, bool)>>);
impl<T: Copy> Default for Pending<T> {
    fn default() -> Self {
        Self(vec![None; WINDOW])
    }
}
impl<T: Copy> Pending<T> {
    fn insert(&mut self, seq: u16, value: T) {
        self.0[seq as usize % WINDOW] = Some((seq, value, false))
    }
    fn knows(&self, seq: u16) -> bool {
        matches!(self.0[seq as usize % WINDOW], Some((s, ..)) if s == seq)
    }
    /// The send that this reply answers, and whether it had one already.
    fn answer(&mut self, seq: u16) -> Option<(T, bool)> {
        let (_, value, answered) = self.0[seq as usize % WINDOW]
            .as_mut()
            .filter(|(s, ..)| *s == seq)?;
        Some((*value, std::mem::replace(answered, true)))
    }
}

#[derive(Default)]
struct Stats {
    n: u64,
    min: f64,
    mean: f64,
    max: f64,
    m2: f64,
}
impl Stats {
    fn add(&mut self, ms: f64) {
        if self.n == 0 {
            self.min = ms
        }
        self.n += 1;
        self.min = self.min.min(ms);
        self.max = self.max.max(ms);
        let delta = ms - self.mean;
        self.mean += delta / self.n as f64;
        self.m2 += delta * (ms - self.mean);
    }
}

/// What an ICMP error says (RFC 792 and RFC 1812).
fn reason(kind: u8, code: u8) -> String {
    let text = match (kind, code) {
        (3, 0) => "Destination Net Unreachable",
        (3, 1) => "Destination Host Unreachable",
        (3, 2) => "Destination Protocol Unreachable",
        (3, 3) => "Destination Port Unreachable",
        (3, 4) => "Fragmentation needed and DF set",
        (3, 5) => "Source Route Failed",
        (3, 6) => "Network Unknown",
        (3, 7) => "Host Unknown",
        (3, 8) => "Host Isolated",
        (3, 11) => "Destination Network Unreachable At This TOS",
        (3, 12) => "Destination Host Unreachable At This TOS",
        (3, 13) => "Packet Filtered",
        (3, 14) => "Precedence Violation",
        (3, 15) => "Precedence Cutoff",
        (3, _) => return format!("Dest Unreachable, Unknown Code: {code}"),
        (4, _) => "Source Quench",
        (5, 0) => "Redirect Network",
        (5, 1) => "Redirect Host",
        (5, 2) => "Redirect Type of Service and Network",
        (5, 3) => "Redirect Type of Service and Host",
        (5, _) => return format!("Redirect, Unknown Code: {code}"),
        (11, 0) => "Time to live exceeded",
        (11, 1) => "Frag reassembly time exceeded",
        (11, _) => return format!("Time exceeded, Unknown Code: {code}"),
        _ => return format!("ICMP type {kind} code {code}"),
    };
    text.to_owned()
}

/// One host's run.
struct Run<'a> {
    o: &'a Options<'a>,
    names: show::Names,
    /// The options of the last reply.
    route: Vec<u8>,
    stats: Stats,
    received: u64,
    duplicates: u64,
    errors: u64,
}

impl<'a> Run<'a> {
    fn new(o: &'a Options<'a>) -> Self {
        Self {
            o,
            names: show::Names::new(o.numeric),
            route: Vec::new(),
            stats: Stats::default(),
            received: 0,
            duplicates: 0,
            errors: 0,
        }
    }

    /// Whether a size leaves room for a time, as the original has it.
    fn timed(&self) -> bool {
        self.o.kind == Kind::Echo && self.o.size >= 16
    }
    /// Whether nothing more is to come: -c counts everything that arrives.
    fn complete(&self) -> bool {
        let answers = self.received + self.duplicates + self.errors;
        // One host's mask is enough.
        self.o.count.is_some_and(|count| answers >= count)
            || self.o.kind == Kind::Mask && answers > 0
    }

    /// Show a message about one of the requests.
    fn arrive(
        &mut self,
        out: &mut impl Write,
        m: &Message,
        pending: &mut Pending<Sent>,
    ) -> io::Result<()> {
        let (kind, code, word, quote) = match &m.what {
            What::Error { kind, code, word, quote } => (*kind, *code, word, quote),
            What::Reply(body) => {
                return match pending.answer(m.seq) {
                    Some(answer) => self.reply(out, m, body, answer),
                    None => Ok(()),
                };
            }
        };
        self.errors += 1;
        write!(out, "{} bytes from ", m.size)?;
        self.names.show(out, m.from)?;
        if kind == 12 {
            let place = Ipv4Addr::from(*word);
            writeln!(out, ": Parameter problem: IP address = {place}")?;
        } else {
            writeln!(out, ": {}", reason(kind, code))?;
        }
        match quote {
            Some(quote) if self.o.verbose || matches!(kind, 4 | 12) => {
                show::request(out, quote, self.o.verbose)
            }
            _ => Ok(()),
        }
    }

    fn reply(
        &mut self,
        out: &mut impl Write,
        m: &Message,
        body: &[u8],
        (sent, again): (Sent, bool),
    ) -> io::Result<()> {
        let o = self.o;
        if again {
            self.duplicates += 1;
        } else {
            self.received += 1;
        }
        let twice = if again { " (DUP!)" } else { "" };
        if !m.intact {
            out.flush()?;
            bu_sys::eprintln!("checksum mismatch from {}", m.from);
        }
        let number = |at: usize| {
            let bytes = body.get(at..at + 4).and_then(|b| b.try_into().ok());
            u32::from_be_bytes(bytes.unwrap_or_default())
        };
        if o.kind != Kind::Echo {
            // The size includes a header without options.
            let size = m.size + 20;
            writeln!(out, "{size} bytes from {}: icmp_seq={}{twice}", m.from, m.seq)?;
        }
        match o.kind {
            Kind::Mask => {
                return writeln!(out, "icmp_mask = {}", Ipv4Addr::from_bits(number(0)));
            }
            Kind::Timestamp => {
                for (at, name) in ["otime", "rtime", "ttime"].iter().enumerate() {
                    writeln!(out, "icmp_{name} = {}", number(at * 4))?;
                }
                if o.verbose {
                    let difference = i64::from(number(8)) - i64::from(number(0));
                    writeln!(out, "difference = {difference} ms")?;
                }
                return Ok(());
            }
            Kind::Echo => {}
        }
        let ms = sent.elapsed(m.time).as_secs_f64() * 1000.;
        self.stats.add(ms);
        if o.quiet {
            return Ok(());
        }
        if o.flood {
            return write!(out, "\x08");
        }
        write!(out, "{} bytes from {}: icmp_seq={}", m.size, m.from, m.seq)?;
        if let Some(ttl) = m.ttl {
            write!(out, " ttl={ttl}")?
        }
        if self.timed() {
            write!(out, " time={ms:.3} ms")?
        }
        write!(out, "{twice}")?;
        if m.options.first() == Some(&7) && m.options == self.route {
            return writeln!(out, "\t (same route)");
        }
        writeln!(out)?;
        self.route.clone_from(&m.options);
        // A host cannot make ping ask name servers with options of its own.
        let mut unasked = show::Names::new(true);
        let names = match o.record {
            Record::Nothing => &mut unasked,
            _ => &mut self.names,
        };
        show::options(out, names, &m.options, o.verbose)
    }

    fn totals(&self, out: &mut impl Write, name: &[u8], sent: u64) -> io::Result<()> {
        write!(out, "--- ")?;
        out.write_all(name)?;
        writeln!(out, " ping statistics ---")?;
        let received = self.received;
        write!(out, "{sent} packets transmitted, {received} packets received, ")?;
        if self.duplicates > 0 {
            write!(out, "+{} duplicates, ", self.duplicates)?;
        }
        let loss = (u128::from(sent - received) * 100) / u128::from(sent.max(1));
        writeln!(out, "{loss}% packet loss")?;
        let stats = &self.stats;
        if self.timed() && stats.n > 0 {
            writeln!(
                out,
                "round-trip min/avg/max/stddev = {:.3}/{:.3}/{:.3}/{:.3} ms",
                stats.min,
                stats.mean,
                stats.max,
                (stats.m2 / stats.n as f64).sqrt()
            )?
        }
        Ok(())
    }
}

/// Open the socket of a run.
fn open(o: &Options, number: usize) -> io::Result<Session> {
    let session = Session::new(o.kind, &o.record.option(), number).map_err(|e| {
        if o.kind == Kind::Echo || e.kind() != io::ErrorKind::PermissionDenied {
            return e;
        }
        io::Error::other("only a privileged user can send requests of this type")
    })?;
    o.prepare(&session)?;
    Ok(session)
}

/// Ping one host. NUMBER is its place among those on the command line.
fn run(o: &Options, (name, ip): (&[u8], Ipv4Addr), number: usize) -> io::Result<bool> {
    let mut session = open(o, number)?;
    let mut run = Run::new(o);
    let mut out = bu_sys::stdout();
    let start = caught(SIGINT);
    sigaction(SIGINT, Some(&Sigaction::counted()), None)?;
    write!(out, "PING ")?;
    out.write_all(name)?;
    write!(out, " ({ip}): ")?;
    match o.kind {
        Kind::Timestamp => writeln!(out, "sending timestamp requests")?,
        Kind::Mask => writeln!(out, "sending address mask request")?,
        Kind::Echo => {
            write!(out, "{} data bytes", o.size)?;
            if o.verbose {
                write!(out, ", id {0:#06x} = {0}", session.id())?;
            }
            writeln!(out)?;
        }
    }
    let mut pending = Pending::default();
    let mut sent = 0;
    let mut deadline = Instant::now();
    let end = o.timeout.map(|limit| deadline + limit);
    let dots = o.flood && !o.quiet;
    while caught(SIGINT) == start && !run.complete() {
        let now = Instant::now();
        if end.is_some_and(|end| now >= end) {
            break;
        }
        if now >= deadline {
            if o.count.is_some_and(|count| sent >= count) {
                break;
            }
            // The first turn also sends the preload.
            for _ in 0..if sent == 0 { o.preload + 1 } else { 1 } {
                let seq = sent as u16;
                let stamp = session.send(ip, seq, &o.data()).map_err(|e| {
                    io::Error::other(format!("sending packet: {}", bu_inet::reason(&e)))
                })?;
                pending.insert(seq, stamp);
                sent += 1;
            }
            if dots && sent > o.preload + 1 {
                write!(out, ".")?;
                out.flush()?;
            }
            deadline = o.deadline(now, sent);
        }
        let until = end.map_or(deadline, |end| end.min(deadline));
        let message = match session.receive(until) {
            Ok(Some(m)) if pending.knows(m.seq) => m,
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        // An answer lets the next request go at once.
        if o.flood && o.count.is_none_or(|count| sent < count) {
            deadline = Instant::now();
        }
        run.arrive(&mut out, &message, &mut pending)?;
    }
    // The status tells only whether an echo came back.
    if o.kind == Kind::Mask {
        return Ok(true);
    }
    run.totals(&mut out, name, sent)?;
    Ok(run.received > 0 || o.kind == Kind::Timestamp)
}

/// Each host in turn. The first one's name and address are known already.
fn all(o: &Options, first: (Vec<u8>, Ipv4Addr)) -> Result<ExitCode, OsString> {
    let start = caught(SIGINT);
    let mut good = true;
    for (index, host) in o.hosts.iter().enumerate() {
        let own;
        let (name, ip) = match index {
            0 => &first,
            _ => {
                own = named(host).map_err(|_| UNKNOWN)?;
                &own
            }
        };
        good &= run(o, (name, *ip), index).map_err(|e| bu_inet::reason(&e))?;
        if caught(SIGINT) != start {
            break;
        }
    }
    Ok(if good {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

enum Host {
    /// Its canonical name, and its first IPv4 address.
    Four(Vec<u8>, Ipv4Addr),
    /// Its addresses are all IPv6 ones.
    Six,
}
/// Look a host up, once when it is not there.
fn find(host: &OsStr) -> Option<Host> {
    match named(host) {
        Ok((name, ip)) => Some(Host::Four(name, ip)),
        // Another wait for servers that do not answer finds nothing.
        Err(e) if bu_inet::lookup_reason(&e) == bu_inet::NO_ANSWER => {
            let listed = bu_inet::listed(host.as_encoded_bytes(), 0, bu_inet::Family::V6);
            listed.map(|_| Host::Six)
        }
        Err(_) => six::has_address(host).then_some(Host::Six),
    }
}

/// The form of a command line that does not ask for IPv6.
enum Form<'a> {
    Version,
    Four(Options<'a>, (Vec<u8>, Ipv4Addr)),
    Six,
}
impl<'a> Form<'a> {
    /// A destination with only an IPv6 address takes the options of that form,
    /// so arguments that are wrong for IPv4 are an error only for another one.
    fn choose(args: &'a [OsString]) -> Result<Self, OsString> {
        let o = match Options::parse(args) {
            Ok(o) => o,
            Err(e) => {
                let only_six = |host: &&OsStr| matches!(find(host), Some(Host::Six));
                return six::operand(args).filter(only_six).map(|_| Self::Six).ok_or(e);
            }
        };
        if o.version {
            return Ok(Self::Version);
        }
        match find(o.hosts[0]) {
            Some(Host::Four(name, ip)) => Ok(Self::Four(o, (name, ip))),
            Some(Host::Six) if !o.ipv4 => Ok(Self::Six),
            _ => Err(UNKNOWN.into()),
        }
    }
}

/// A lone --help or -? prints the help text.
fn help(args: &[OsString]) -> bool {
    matches!(args, [arg] if arg == "--help" || arg == "-?")
}

/// ping6, which is ping with IPv6 as its default.
pub fn main6(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    bu_sys::quiet_sigpipe();
    six::main("ping6", version, &argv.skip(1).collect::<Vec<_>>())
}

pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let program = argv.next().unwrap_or_default();
    let args: Vec<_> = argv.collect();
    let version = env!("CARGO_PKG_VERSION");
    if Path::new(&program).file_name().is_some_and(|name| name == "ping6") {
        return six::main("ping6", version, &args);
    }
    if six::selected(&args) {
        return six::main("ping", version, &args);
    }
    if help(&args) {
        bu_sys::println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let result = Form::choose(&args).and_then(|form| match form {
        Form::Version => {
            let line = bu_diag::version_line("ping", version);
            Ok(bu_sys::finish("ping", writeln!(bu_sys::stdout(), "{line}")))
        }
        Form::Four(o, first) => all(&o, first),
        Form::Six => Ok(six::main("ping", version, &args)),
    });
    match result {
        Ok(status) => status,
        Err(e) => {
            let mut err = io::stderr().lock();
            let _ = err.write_all(b"ping: ");
            let _ = err.write_all(e.as_encoded_bytes());
            let _ = writeln!(err);
            if e.as_encoded_bytes().ends_with(TRY.as_bytes()) {
                ExitCode::from(64)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
