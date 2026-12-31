//! The command line.
use super::{fail, Failure, USAGE};
use std::{ffi::OsString, time::Duration};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Proxy {
    Four,
    #[default]
    Five,
    Connect,
}

#[derive(Default)]
pub struct Options {
    pub listen: bool,
    pub keep: bool,
    pub udp: bool,
    pub unix: bool,
    pub verbose: bool,
    pub zero: bool,
    pub numeric: bool,
    pub shutdown: bool,
    pub detached: bool,
    pub crlf: bool,
    pub telnet: bool,
    pub shuffle: bool,
    pub broadcast: bool,
    pub debug: bool,
    pub four: bool,
    pub six: bool,
    pub port: Option<Vec<u8>>,
    pub source: Option<Vec<u8>>,
    pub timeout: Option<Duration>,
    pub interval: Option<Duration>,
    /// How long to stay after the end of the input. None is until the peer ends.
    pub quit: Option<Duration>,
    pub packets: Option<u64>,
    pub receive: Option<i32>,
    pub send: Option<i32>,
    pub ttl: Option<i32>,
    pub least_ttl: Option<i32>,
    pub service: Option<i32>,
    pub proxy: Option<Vec<u8>>,
    /// Who asks an HTTP proxy that wants to know.
    pub user: Option<Vec<u8>>,
    /// Hand the socket on to the reader of standard output.
    pub hand_on: bool,
    pub dccp: bool,
    /// Sign what goes over TCP, with the key below, which the terminal gives.
    pub signed: bool,
    pub key: Option<bu_sys::accounts::session::Secret>,
    pub protocol: Proxy,
    pub operands: Vec<Vec<u8>>,
}

impl Options {
    /// The protocol, as a services file and the lines of -v name it.
    pub fn transport(&self) -> &'static str {
        match (self.dccp, self.udp) {
            (true, _) => "dccp",
            (_, true) => "udp",
            _ => "tcp",
        }
    }
}

/// What the command line asks for.
pub enum Request {
    Run(Box<Options>),
    Help,
    Version,
}

/// A usage error: the text after it says how to do better.
pub fn usage(text: &str) -> Failure {
    if text.is_empty() {
        fail(USAGE)
    } else {
        fail(format!("nc: {text}\n{USAGE}"))
    }
}
fn complain(text: impl std::fmt::Display) -> Failure {
    fail(format!("nc: {text}"))
}

/// A whole number from LOW to HIGH, or what is wrong with it.
pub fn limited(text: &[u8], low: i64, high: i64) -> Result<i64, &'static str> {
    let digits = text.strip_prefix(b"-").unwrap_or(text);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err("invalid");
    }
    // Only a number beyond i64 fails here, and its sign tells on which side.
    let value = std::str::from_utf8(text)
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(if text[0] == b'-' { i64::MIN } else { i64::MAX });
    if value < low {
        Err("too small")
    } else if value > high {
        Err("too large")
    } else {
        Ok(value)
    }
}
fn number(name: &str, text: &[u8], low: i64, high: i64) -> Result<i64, Failure> {
    limited(text, low, high).map_err(|problem| {
        complain(format!(
            "{name} {problem}: {}",
            String::from_utf8_lossy(text)
        ))
    })
}
fn hops(name: &str, text: &[u8]) -> Result<i32, Failure> {
    match limited(text, 0, 255) {
        Ok(n) => Ok(n as i32),
        Err(problem) => Err(complain(format!("{name} is {problem}"))),
    }
}

/// The value of -T: a name of RFC 1349, RFC 791, or RFC 2474, or a number.
fn service(text: &[u8]) -> Option<i32> {
    let lower = String::from_utf8(text.to_ascii_lowercase()).ok()?;
    let named = match &lower[..] {
        "lowcost" => 0x02,
        "reliability" => 0x04,
        "throughput" => 0x08,
        "lowdelay" => 0x10,
        "critical" => 0xa0,
        "inetcontrol" => 0xc0,
        "netcontrol" => 0xe0,
        "ef" => 0xb8,
        _ => {
            if let Some(class) = lower.strip_prefix("cs") {
                let n: i32 = class.parse().ok()?;
                return (0..8).contains(&n).then_some(n << 5);
            }
            if let [b'a', b'f', class @ b'1'..=b'4', drop @ b'1'..=b'3'] = lower.as_bytes() {
                return Some((i32::from(class - b'0') * 8 + i32::from(drop - b'0') * 2) << 2);
            }
            let n = match lower.strip_prefix("0x") {
                Some(hex) => i32::from_str_radix(hex, 16),
                None => lower.parse(),
            };
            n.ok().filter(|n| (0..256).contains(n))?
        }
    };
    Some(named)
}

fn seconds(name: &str, text: &[u8]) -> Result<Duration, Failure> {
    let n = number(name, text, 0, i64::from(i32::MAX) / 1000)?;
    Ok(Duration::from_secs(n as u64))
}

pub fn parse(argv: impl Iterator<Item = OsString>) -> Result<Request, Failure> {
    let mut args = argv.map(OsString::into_encoded_bytes);
    let mut o = Options::default();
    while let Some(arg) = args.next() {
        match &arg[..] {
            b"--version" => return Ok(Request::Version),
            b"--help" => return Ok(Request::Help),
            b"--" => {
                o.operands.extend(args);
                break;
            }
            _ => {}
        }
        let Some(flags) = arg.strip_prefix(b"-").filter(|f| !f.is_empty()) else {
            o.operands.push(arg);
            continue;
        };
        for (i, &c) in flags.iter().enumerate() {
            match c {
                b'4' => (o.four, o.six) = (true, false),
                b'6' => (o.four, o.six) = (false, true),
                b'b' => o.broadcast = true,
                b'C' => o.crlf = true,
                b'D' => o.debug = true,
                b'd' => o.detached = true,
                b'h' => return Ok(Request::Help),
                b'k' => o.keep = true,
                b'l' => o.listen = true,
                b'N' => o.shutdown = true,
                b'n' => o.numeric = true,
                b'r' => o.shuffle = true,
                b't' => o.telnet = true,
                b'U' => o.unix = true,
                b'u' => o.udp = true,
                b'v' => o.verbose = true,
                b'z' => o.zero = true,
                b'V' => return Err(complain("no alternate routing table support available")),
                b'F' => o.hand_on = true,
                b'Z' => o.dccp = true,
                b'S' => o.signed = true,
                b'I' | b'i' | b'M' | b'm' | b'O' | b'P' | b'p' | b'q' | b's' | b'T' | b'W' | b'w'
                | b'X' | b'x' => {
                    let tail = &flags[i + 1..];
                    let value = if tail.is_empty() {
                        args.next().ok_or_else(|| {
                            usage(&format!("option requires an argument -- '{}'", c as char))
                        })?
                    } else {
                        tail.to_vec()
                    };
                    set(&mut o, c, value)?;
                    break;
                }
                _ => {
                    return Err(usage(&format!(
                        "invalid option -- '{}'",
                        char::from(c).escape_default()
                    )))
                }
            }
        }
    }
    check(&o)?;
    Ok(Request::Run(Box::new(o)))
}

fn set(o: &mut Options, flag: u8, value: Vec<u8>) -> Result<(), Failure> {
    const WINDOW: i64 = 65536 << 14;
    match flag {
        b'I' => o.receive = Some(number("TCP receive window", &value, 1, WINDOW)? as i32),
        b'O' => o.send = Some(number("TCP send window", &value, 1, WINDOW)? as i32),
        b'i' => o.interval = Some(seconds("interval", &value)?).filter(|t| !t.is_zero()),
        b'w' => o.timeout = Some(seconds("timeout", &value)?).filter(|t| !t.is_zero()),
        b'q' => {
            let n = number("quit timer", &value, i32::MIN.into(), i32::MAX.into())?;
            o.quit = u64::try_from(n).ok().map(Duration::from_secs);
            o.shutdown |= n >= 0;
        }
        b'W' => o.packets = Some(number("receive limit", &value, 1, i32::MAX.into())? as u64),
        b'M' => o.ttl = Some(hops("ttl", &value)?),
        b'm' => o.least_ttl = Some(hops("minttl", &value)?),
        b'T' => {
            o.service = Some(service(&value).ok_or_else(|| {
                complain(format!(
                    "illegal tos value {}",
                    String::from_utf8_lossy(&value)
                ))
            })?)
        }
        b'X' => {
            o.protocol = match &value[..] {
                b"4" => Proxy::Four,
                b"5" => Proxy::Five,
                b"connect" => Proxy::Connect,
                _ => return Err(complain("unsupported proxy protocol")),
            }
        }
        b'P' => o.user = Some(value),
        b'p' => o.port = Some(value),
        b's' => o.source = Some(value),
        _ => o.proxy = Some(value),
    }
    Ok(())
}

/// Refuse what does not go together before any socket opens.
fn check(o: &Options) -> Result<(), Failure> {
    let problem = if o.keep && !o.listen {
        "must use -l with -k"
    } else if o.zero && o.listen {
        "cannot use -z and -l"
    } else if o.proxy.is_some() && o.listen {
        "no proxy support for listen"
    } else if o.proxy.is_some() && o.udp {
        "no proxy support for UDP mode"
    } else if o.proxy.is_some() && o.unix {
        "no proxy support for unix sockets"
    } else if o.proxy.is_some() && o.source.is_some() {
        "no proxy support for local source address"
    } else if o.unix && o.dccp {
        "cannot use -Z and -U"
    } else if o.udp && o.dccp {
        "cannot use -Z and -u"
    } else if o.unix && o.hand_on {
        "cannot use -F and -U"
    } else if o.unix && o.operands.len() > 1 {
        "cannot use port with -U"
    } else {
        ""
    };
    if !problem.is_empty() {
        return Err(complain(problem));
    }
    let count = o.operands.len();
    if o.unix {
        if count == 0 || o.port.is_some() {
            return Err(usage(""));
        }
        return Ok(());
    }
    if o.listen {
        // The address and port are operands, or the values of -s and -p.
        let fits = match (&o.source, &o.port) {
            (Some(_), port) => port.is_some() && count == 0,
            (None, Some(_)) => count < 2,
            (None, None) if count == 0 => return Err(usage("missing port number")),
            (None, None) => count < 3,
        };
        return if fits { Ok(()) } else { Err(usage("")) };
    }
    match count {
        0 => Err(usage("")),
        1 => Err(usage("missing port number")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(args: &[&str]) -> String {
        match parse(args.iter().map(OsString::from)) {
            Ok(_) => String::new(),
            Err(e) => {
                let text = String::from_utf8(e.text).unwrap();
                text.lines().next().unwrap().to_owned()
            }
        }
    }

    // The words and the limits of the reference.
    #[test]
    fn wrong_command_lines() {
        for (args, line) in [
            ("a", "nc: missing port number"),
            ("-l", "nc: missing port number"),
            ("-k a 1", "nc: must use -l with -k"),
            ("-zl 1", "nc: cannot use -z and -l"),
            ("-U a b", "nc: cannot use port with -U"),
            ("-x a -l 1", "nc: no proxy support for listen"),
            ("-w x a 1", "nc: timeout invalid: x"),
            ("-w -1 a 1", "nc: timeout too small: -1"),
            (
                "-i 9999999999999999999999 a 1",
                "nc: interval too large: 9999999999999999999999",
            ),
            ("-O 0 a 1", "nc: TCP send window too small: 0"),
            ("-M 300 a 1", "nc: ttl is too large"),
            ("-m x a 1", "nc: minttl is invalid"),
            ("-T af44 a 1", "nc: illegal tos value af44"),
            ("-X 6 a 1", "nc: unsupported proxy protocol"),
            ("-FU a", "nc: cannot use -F and -U"),
            ("-ZU a", "nc: cannot use -Z and -U"),
            ("-P me a 1", ""),
            ("-y", "nc: invalid option -- 'y'"),
            ("-w", "nc: option requires an argument -- 'w'"),
            ("-l -s a 1", USAGE.lines().next().unwrap()),
            ("-q -1 a 1", ""),
            ("-l -s a -p 1", ""),
        ] {
            let args: Vec<_> = args.split(' ').collect();
            assert_eq!(text(&args), line, "{args:?}");
        }
    }

    #[test]
    fn service_names() {
        for (name, value) in [
            ("ef", 0xb8),
            ("af11", 0x28),
            ("AF43", 0x98),
            ("cs7", 0xe0),
            ("0x10", 16),
        ] {
            assert_eq!(service(name.as_bytes()), Some(value), "{name}");
        }
        for name in ["af14", "af51", "cs8", "256", "-1", "", "0x"] {
            assert_eq!(service(name.as_bytes()), None, "{name}");
        }
    }
}
