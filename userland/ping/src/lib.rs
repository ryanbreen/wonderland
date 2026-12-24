//! IPv4 echo requests with separate send and final-reply deadlines, and the
//! IPv6 form of ping -6 and ping6.
#![forbid(unsafe_code)]
use bu_inet::echo::{destination, Probe};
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
    net::{Ipv4Addr, SocketAddrV4},
    os::fd::AsFd,
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};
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
  -s, --size=N          data bytes per request (default 56)
  -T, --tos=N           set the type of service
      --ttl=N           set the time to live
  -w, --timeout=SEC     stop after this long
  -W, --linger=SEC      wait this long after the last send (default 10)
A host with an IPv6 address and no IPv4 address gets the IPv6 form.
Interrupt to print the totals and stop.";

const MISSING: &str =
    "missing host operand\nTry 'ping --help' or 'ping --usage' for more information.";

const UNKNOWN: &str = "unknown host";
/// How long to wait for the name of a router.
const NAME_WAIT: Duration = Duration::from_secs(2);

struct Options<'a> {
    ipv4: bool,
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
            ],
            args,
        )?;
        if parsed.operands.is_empty() {
            return Err(MISSING.into());
        }
        let paced = parsed.options.iter().any(|opt| opt.name == "interval");
        let mut o = Self {
            ipv4: false,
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
                _ => unreachable!(),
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
    fn prepare(&self, probe: &Probe) -> io::Result<()> {
        for (setting, value) in [
            (Setting::Debug, self.debug.then_some(1)),
            (Setting::SkipRouting, self.attached.then_some(1)),
            (Setting::TypeOfService, self.service.map(i32::from)),
            (Setting::TimeToLive, self.ttl.map(i32::from)),
        ] {
            if let Some(value) = value {
                socket::set(probe.socket().as_fd(), setting, value)?;
            }
        }
        Ok(())
    }
    fn deadline(&self, at: Instant, sent: u64) -> Instant {
        at + if self.count == Some(sent) {
            self.linger
        } else {
            self.interval
        }
    }
}

// Keep the last 4096 sends, even for an indefinite run. Removing a slot
// on the first valid reply prevents duplicates from inflating delivery.
const WINDOW: usize = 4096;
struct Pending<T>(Vec<Option<(u16, T)>>);
impl<T: Copy> Default for Pending<T> {
    fn default() -> Self {
        Self(vec![None; WINDOW])
    }
}
impl<T> Pending<T> {
    fn insert(&mut self, seq: u16, value: T) {
        self.0[seq as usize % WINDOW] = Some((seq, value))
    }
    fn take(&mut self, seq: u16) -> Option<T> {
        let slot = &mut self.0[seq as usize % WINDOW];
        if slot.as_ref()?.0 != seq {
            return None;
        }
        slot.take().map(|(_, t)| t)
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
        (12, _) => "Parameter problem",
        _ => return format!("ICMP type {kind} code {code}"),
    };
    text.to_owned()
}

fn run(o: &Options, host: &OsStr, ip: Ipv4Addr) -> io::Result<bool> {
    let mut probe = Probe::new(SocketAddrV4::new(ip, 0), o.size)?;
    probe.fill(&o.pattern);
    o.prepare(&probe)?;
    let mut names = std::collections::HashMap::new();
    let mut out = io::stdout().lock();
    let start = caught(SIGINT);
    sigaction(SIGINT, Some(&Sigaction::counted()), None)?;
    write!(out, "PING ")?;
    out.write_all(host.as_encoded_bytes())?;
    writeln!(out, " ({ip}): {} data bytes", o.size)?;
    let mut pending = Pending::default();
    let mut stats = Stats::default();
    let mut sent = 0;
    let mut deadline = Instant::now();
    let end = o.timeout.map(|limit| deadline + limit);
    let timed = o.size >= 16;
    let dots = o.flood && !o.quiet;
    while caught(SIGINT) == start {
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
                let stamp = probe.send(seq, None).map_err(|e| {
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
        let answer = match probe.receive(until) {
            Ok(Some(a)) => a,
            Ok(None) => continue,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let Some(stamp) = pending.take(answer.seq) else {
            continue;
        };
        // An answer lets the next request go at once.
        if o.flood && o.count.is_none_or(|count| sent < count) {
            deadline = Instant::now();
        }
        if let Some((kind, code)) = answer.error {
            let from = answer.from;
            let name = names.entry(from).or_insert_with(|| {
                let name = (!o.numeric).then(|| bu_dns::name_of(from.into(), NAME_WAIT));
                name.flatten()
            });
            write!(out, "{} bytes from ", answer.size)?;
            match name {
                Some(name) => {
                    out.write_all(name)?;
                    write!(out, " ({from})")?;
                }
                None => write!(out, "{from}")?,
            }
            writeln!(out, ": {}", reason(kind, code))?;
            continue;
        }
        let ms = stamp.elapsed(answer.time).as_secs_f64() * 1000.;
        stats.add(ms);
        if dots {
            write!(out, "\x08")?;
        } else if !o.quiet {
            write!(
                out,
                "{} bytes from {ip}: icmp_seq={}",
                o.size + 8,
                answer.seq
            )?;
            if let Some(ttl) = answer.ttl {
                write!(out, " ttl={ttl}")?
            }
            if timed {
                write!(out, " time={ms:.3} ms")?
            }
            writeln!(out)?;
        }
        if o.count == Some(stats.n) {
            break;
        }
    }
    write!(out, "--- ")?;
    out.write_all(host.as_encoded_bytes())?;
    writeln!(out, " ping statistics ---")?;
    let loss = (u128::from(sent - stats.n) * 100) / u128::from(sent.max(1));
    writeln!(
        out,
        "{sent} packets transmitted, {} packets received, {loss}% packet loss",
        stats.n
    )?;
    if timed && stats.n > 0 {
        writeln!(
            out,
            "round-trip min/avg/max/stddev = {:.3}/{:.3}/{:.3}/{:.3} ms",
            stats.min,
            stats.mean,
            stats.max,
            (stats.m2 / stats.n as f64).sqrt()
        )?
    }
    Ok(stats.n > 0)
}

/// Each host in turn. The first one's address is known already.
fn all(o: &Options, first: Ipv4Addr) -> Result<ExitCode, OsString> {
    let start = caught(SIGINT);
    let mut good = true;
    for (index, host) in o.hosts.iter().enumerate() {
        let ip = match index {
            0 => first,
            _ => destination(host).map_err(|_| UNKNOWN)?,
        };
        good &= run(o, host, ip).map_err(|e| bu_inet::reason(&e))?;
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

/// The form of a command line that does not ask for IPv6.
enum Form<'a> {
    Four(Options<'a>, Ipv4Addr),
    Six,
}
impl<'a> Form<'a> {
    /// A destination with only an IPv6 address takes the options of that form,
    /// so arguments that are wrong for IPv4 are an error only for another one.
    fn choose(args: &'a [OsString]) -> Result<Self, OsString> {
        let o = match Options::parse(args) {
            Ok(o) => o,
            Err(e) => {
                let only_six = |host: &&OsStr| destination(host).is_err() && six::has_address(host);
                return six::operand(args).filter(only_six).map(|_| Self::Six).ok_or(e);
            }
        };
        match destination(o.hosts[0]) {
            Ok(ip) => Ok(Self::Four(o, ip)),
            Err(_) if !o.ipv4 && six::has_address(o.hosts[0]) => Ok(Self::Six),
            Err(_) => Err(UNKNOWN.into()),
        }
    }
}

/// A lone --help or -? prints the help text.
fn help(args: &[OsString]) -> bool {
    matches!(args, [arg] if arg == "--help" || arg == "-?")
}

/// ping6, which is ping with IPv6 as its default.
pub fn main6(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    six::main("ping6", version, &argv.skip(1).collect::<Vec<_>>())
}

pub fn main(mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let program = argv.next().unwrap_or_default();
    let args: Vec<_> = argv.collect();
    let version = env!("CARGO_PKG_VERSION");
    if Path::new(&program).file_name().is_some_and(|name| name == "ping6") {
        return six::main("ping6", version, &args);
    }
    if six::selected(&args) {
        return six::main("ping", version, &args);
    }
    if matches!(args.as_slice(), [arg] if arg == "--version") {
        return bu_sys::finish(
            "ping",
            writeln!(
                io::stdout(),
                "{}",
                bu_diag::version_line("ping", version)
            ),
        );
    }
    if help(&args) {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let result = Form::choose(&args).and_then(|form| match form {
        Form::Four(o, ip) => all(&o, ip),
        Form::Six => Ok(six::main("ping", version, &args)),
    });
    match result {
        Ok(status) => status,
        Err(e) => {
            let mut err = io::stderr().lock();
            let _ = err.write_all(b"ping: ");
            let _ = err.write_all(e.as_encoded_bytes());
            let _ = writeln!(err);
            // A missing operand is a usage error.
            if e == MISSING {
                ExitCode::from(64)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
