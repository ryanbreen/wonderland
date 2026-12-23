//! dnsd: answer DNS questions about the hosts in a small file. The messages
//! follow RFC 1035, and the options and texts follow the help and the output
//! of the capture image's BusyBox, run as a black box.
#![forbid(unsafe_code)]
use bu_diag::{file_error, Diagnostics};
use bu_opt::{Arg, Parsed, Spec};
use bu_service::server;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    net::{Ipv4Addr, UdpSocket},
    process::ExitCode,
};

const HELP: &str = "Usage: dnsd [-dvs] [-c FILE] [-t SECONDS] [-p PORT] [-i ADDRESS]
Answer DNS questions about the addresses and names of the hosts in FILE.
  -c FILE     lines of NAME ADDRESS (/etc/dnsd.conf); a NAME that starts with
              an asterisk answers for every name
  -t SECONDS  how long clients may keep an answer (120)
  -p PORT     take questions on PORT (53); 0 lets the system choose
  -i ADDRESS  take questions on this local address only
  -d          run in the background
  -s          send answers only, never errors
  -v          describe each question on standard error
";
const TABLE: &[Spec] = &[
    Spec::short_value("config", 'c'),
    Spec::short_value("ttl", 't'),
    Spec::short_value("port", 'p'),
    Spec::short_value("interface", 'i'),
    Spec::short_only("detach", 'd'),
    Spec::short_only("success-only", 's'),
    Spec::short_only("verbose", 'v'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
const CONFIG: &str = "/etc/dnsd.conf";
const HEADER: usize = 12;
const A: u16 = 1;
const PTR: u16 = 12;
const INTERNET: u16 = 1;
/// The longest name on the wire (RFC 1035, section 2.3.4).
const NAME: usize = 255;

#[derive(Clone, Copy)]
enum Code {
    Format = 1,
    NoName = 3,
    NotImplemented = 4,
}

struct Host {
    name: Vec<u8>,
    ip: Ipv4Addr,
}

/// Split a name into labels that fit on the wire.
fn labels(name: &[u8]) -> Option<Vec<u8>> {
    let mut wire = Vec::new();
    for label in name
        .strip_suffix(b".")
        .unwrap_or(name)
        .split(|&b| b == b'.')
    {
        let length = u8::try_from(label.len())
            .ok()
            .filter(|n| (1..64).contains(n))?;
        wire.push(length);
        wire.extend_from_slice(label);
    }
    wire.push(0);
    (wire.len() <= NAME).then_some(wire)
}

/// Read the file's lines, and pass on what is wrong with the others.
fn hosts(text: &[u8], mut say: impl FnMut(String)) -> Vec<Host> {
    let mut hosts = Vec::new();
    for (at, line) in text.split(|&b| b == b'\n').enumerate() {
        let line = line.split(|&b| b == b'#').next().unwrap_or_default();
        let words: Vec<_> = line
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty())
            .collect();
        let number = at + 1;
        match words.as_slice() {
            [] => (),
            [_] => say(format!("bad line {number}: 1 tokens found, 2 needed")),
            [name, ip] => {
                let ip = std::str::from_utf8(ip).ok().and_then(|ip| ip.parse().ok());
                match ip.filter(|_| labels(name).is_some()) {
                    Some(ip) => hosts.push(Host {
                        name: name.to_vec(),
                        ip,
                    }),
                    None => say(format!("error at line {number}, skipping")),
                }
            }
            _ => say(format!("error at line {number}, skipping")),
        }
    }
    hosts
}

struct Question<'a> {
    /// The name with dots between its labels.
    name: Vec<u8>,
    kind: u16,
    class: u16,
    /// All of the question, for the reply to repeat.
    wire: &'a [u8],
}

fn question(packet: &[u8]) -> Option<Question<'_>> {
    let word = |at: usize| Some(u16::from_be_bytes([*packet.get(at)?, *packet.get(at + 1)?]));
    // One question, whose name is the first and so has nothing to point to.
    if word(4)? != 1 {
        return None;
    }
    let mut name = Vec::new();
    let mut at = HEADER;
    loop {
        let length = usize::from(*packet.get(at)?);
        at += 1;
        if length == 0 {
            break;
        }
        if length > 63 || at + length - HEADER >= NAME {
            return None;
        }
        if !name.is_empty() {
            name.push(b'.');
        }
        name.extend_from_slice(packet.get(at..at + length)?);
        at += length;
    }
    Some(Question {
        name,
        kind: word(at)?,
        class: word(at + 2)?,
        wire: &packet[HEADER..at + 4],
    })
}

/// The address in a reverse name, such as 1.0.0.127.in-addr.arpa.
fn reversed(name: &[u8]) -> Option<Ipv4Addr> {
    let at = name.len().checked_sub(13)?;
    let (digits, zone) = name.split_at(at);
    if !zone.eq_ignore_ascii_case(b".in-addr.arpa") {
        return None;
    }
    let ip: Ipv4Addr = std::str::from_utf8(digits).ok()?.parse().ok()?;
    let [a, b, c, d] = ip.octets();
    Some([d, c, b, a].into())
}

/// The answer's data, from the first host that matches.
fn find(hosts: &[Host], question: &Question) -> Option<Vec<u8>> {
    if question.kind == A {
        let matches = |host: &&Host| {
            let name = host.name.strip_suffix(b".").unwrap_or(&host.name);
            name.starts_with(b"*") || name.eq_ignore_ascii_case(&question.name)
        };
        return hosts.iter().find(matches).map(|h| h.ip.octets().to_vec());
    }
    let ip = reversed(&question.name)?;
    labels(&hosts.iter().find(|host| host.ip == ip)?.name)
}

/// The reply to a packet, if it gets one.
fn reply(
    packet: &[u8],
    hosts: &[Host],
    ttl: u32,
    success_only: bool,
    mut log: impl FnMut(&str),
) -> Option<Vec<u8>> {
    if packet.len() < HEADER {
        log(&format!("packet size {}, ignored", packet.len()));
        return None;
    }
    log("got UDP packet");
    let (flags, opcode) = (packet[2], packet[2] >> 3 & 15);
    // Two servers that answered each other's answers would never stop.
    if flags & 0x80 != 0 {
        log("response packet, ignored");
        return None;
    }
    let question = question(packet);
    let result = match &question {
        _ if opcode != 0 => {
            log("opcode != 0, sending error reply");
            Err(Code::NotImplemented)
        }
        None => {
            log("packet too short");
            Err(Code::Format)
        }
        Some(q) if !matches!(q.kind, A | PTR) => {
            log("type is !REQ_A and !REQ_PTR, sending error reply");
            Err(Code::NotImplemented)
        }
        Some(q) if q.class != INTERNET => {
            log("class != 1, sending error reply");
            Err(Code::NotImplemented)
        }
        Some(q) => find(hosts, q).ok_or_else(|| {
            log("name is not found, sending error reply");
            Code::NoName
        }),
    };
    if success_only && result.is_err() {
        return None;
    }
    // This server is the authority for what it answers or denies.
    let authority = matches!(result, Ok(_) | Err(Code::NoName));
    let code = match &result {
        Ok(_) => 0,
        Err(code) => *code as u8,
    };
    let mut out = packet[..2].to_vec();
    // The opcode and the wish for recursion come back as they were sent.
    out.push(0x80 | flags & 0x79 | if authority { 4 } else { 0 });
    out.push(code);
    let count = |n: bool| [0, n.into()];
    out.extend(count(question.is_some()));
    out.extend(count(result.is_ok()));
    out.extend([0; 4]);
    if let Some(question) = &question {
        out.extend_from_slice(question.wire);
        if let Ok(data) = result {
            log("returning positive reply");
            // The name is the question's, 12 bytes into the message.
            out.extend([0xc0, HEADER as u8]);
            out.extend_from_slice(&question.wire[question.wire.len() - 4..]);
            out.extend(ttl.to_be_bytes());
            out.extend((data.len() as u16).to_be_bytes());
            out.extend(data);
        }
    }
    Some(out)
}

fn say(text: &str) {
    let _ = io::stderr().write_all(format!("dnsd: {text}\n").as_bytes());
}

fn run(parsed: &Parsed, args: &[OsString], detached: bool) -> Result<ExitCode, String> {
    let has = |key| parsed.options.iter().any(|o| o.name == key);
    let value = |key| {
        let last = parsed.options.iter().rev().find(|o| o.name == key);
        last.and_then(|o| o.value)
    };
    let ttl = match value("ttl") {
        Some(text) => server::number(text, 0..=0x7fff_ffff)? as u32,
        None => 120,
    };
    let port = match value("port") {
        Some(text) if text == "0" => 0,
        Some(text) => server::number(text, 1..=65535)? as u16,
        None => 53,
    };
    let verbose = has("verbose");
    if has("detach") && !detached {
        return server::detach("dnsd", args).map_err(|e| file_error(&e));
    }
    let path = value("config").unwrap_or(OsStr::new(CONFIG));
    let hosts = match std::fs::read(path) {
        Ok(text) => hosts(&text, |problem| say(&problem)),
        // Every question then gets an error, which -s keeps quiet.
        Err(e) => {
            say(&format!("{}: {}", path.display(), file_error(&e)));
            Vec::new()
        }
    };
    if verbose {
        for host in &hosts {
            let name = OsStr::display(bu_sys::os_str(&host.name));
            say(&format!("name:{name}, ip:{}", host.ip));
        }
    }
    let addr = server::address(value("interface").unwrap_or(OsStr::new("0")), port)?;
    let socket = UdpSocket::bind(addr).map_err(server::bound)?;
    let addr = socket.local_addr().map_err(server::bound)?;
    say(&format!("accepting UDP packets on {addr}"));
    if detached {
        server::ready().map_err(|e| file_error(&e))?;
    }
    let success_only = has("success-only");
    // Longer than any question, so nothing is cut short unseen.
    let mut packet = [0; 4096];
    loop {
        let (length, peer) = match socket.recv_from(&mut packet) {
            Ok(found) => found,
            // An ICMP error about an earlier reply, or a signal.
            Err(_) => continue,
        };
        let log = |text: &str| {
            if verbose {
                say(text);
            }
        };
        if let Some(out) = reply(&packet[..length], &hosts, ttl, success_only, log) {
            if let Err(e) = socket.send_to(&out, peer) {
                log(&format!("can't send a reply: {}", file_error(&e)));
            }
        }
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("dnsd");
    let args: Vec<_> = argv.skip(1).collect();
    let (detached, args) = server::arguments(&args);
    let parsed = match bu_opt::getopt_native(TABLE, args) {
        Ok(parsed) => parsed,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for option in &parsed.options {
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => (),
        }
    }
    if let Some(extra) = parsed.operands.first() {
        return diag.usage(format_args!("extra operand '{}'", extra.display()), 1);
    }
    match run(&parsed, args, detached) {
        Ok(status) => status,
        Err(message) => diag.error(message, 1),
    }
}

#[cfg(test)]
mod tests;
