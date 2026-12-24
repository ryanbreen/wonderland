//! sshd(8)'s command line, and the settings that it and sshd_config(5) make.
//! Diagnostics follow the reference's wording where a case pins it; keywords
//! and values are bytes and stay bytes.
use crate::{
    file::{Config, Connection},
    keywords::port_number,
    log, report, Exit,
};
use std::{
    ffi::OsString,
    fs, io,
    net::{Ipv4Addr, SocketAddrV4},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    sync::atomic::Ordering,
};

pub const DEFAULT_CONFIG: &str = "/etc/ssh/sshd_config";

const USAGE: &[u8] = b"\
usage: sshd [-4DeGqTtV] [-C connection_spec] [-f config_file]
            [-g login_grace_time] [-h host_key_file] [-o option] [-p port]";

/// OpenSSH's sshd(8) options that this server does not implement.
const UNSUPPORTED: &[u8] = b"cdEiu";

/// MaxStartups: how many connections may wait without a login.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Startups {
    pub start: u32,
    pub rate: u32,
    pub full: u32,
}
impl Startups {
    pub const DEFAULT: Self = Self {
        start: 10,
        rate: 30,
        full: 100,
    };
    /// START, or START:RATE:FULL. As in the reference, what follows the last
    /// number does not matter.
    pub fn parse(value: &[u8]) -> Option<Self> {
        let text = String::from_utf8_lossy(value);
        let parts: Vec<&str> = text.split(':').collect();
        let number = |part: &str| {
            let end = part.find(|c: char| !c.is_ascii_digit());
            part[..end.unwrap_or(part.len())].parse::<u32>().ok()
        };
        let whole = |part: &str| part.parse::<u32>().ok();
        let new = match parts[..] {
            [start] => Self {
                full: number(start)?,
                start: number(start)?,
                ..Self::DEFAULT
            },
            [start, rate, full, ..] => Self {
                start: whole(start)?,
                rate: whole(rate)?,
                full: number(full)?,
            },
            _ => return None,
        };
        let fits = (1..=100).contains(&new.rate) && (1..=new.full).contains(&new.start);
        fits.then_some(new)
    }
    /// Whether to turn a connection away when `waiting` others have not logged
    /// in. Between the start and the full number, more and more of them are,
    /// by `chance`, a random number below 100.
    #[cfg(any(target_os = "breenix", test))]
    pub fn refuse(self, waiting: usize, chance: u32) -> bool {
        let waiting = u32::try_from(waiting).unwrap_or(u32::MAX);
        if waiting < self.start {
            return false;
        }
        if waiting >= self.full {
            return true;
        }
        let part = u64::from(waiting - self.start) * u64::from(100 - self.rate);
        let more = part / u64::from(self.full - self.start);
        u64::from(chance) < u64::from(self.rate) + more
    }
}
/// A time as sshd_config(5) writes it: numbers, each with s, m, h, d, or w,
/// or none for seconds.
pub fn seconds(value: &[u8]) -> Option<u32> {
    let mut total = 0u32;
    let mut rest = value;
    while !rest.is_empty() {
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let number: u32 = std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()?;
        let unit = match rest.get(digits).map(u8::to_ascii_lowercase) {
            None | Some(b's') => 1,
            Some(b'm') => 60,
            Some(b'h') => 3600,
            Some(b'd') => 86400,
            Some(b'w') => 604_800,
            Some(_) => return None,
        };
        total = total.checked_add(number.checked_mul(unit)?)?;
        rest = rest.get(digits + 1..).unwrap_or_default();
    }
    (!value.is_empty() && total <= i32::MAX as u32).then_some(total)
}

/// `--allow-peer ADDR [--lease-done PATH]`, for tests on Breenix: serve one
/// peer, for 45 seconds or until PATH exists.
#[cfg(target_os = "breenix")]
pub struct Lease {
    pub peer: Ipv4Addr,
    pub done: Option<PathBuf>,
}

/// What a run is for.
#[derive(Clone, Copy, PartialEq)]
pub enum Task {
    Serve,
    /// -t: check the configuration and the host keys.
    Check,
    /// -T: check them, and print the configuration.
    Show,
    /// -G: print the configuration without the host keys.
    ShowAlone,
}

pub struct Settings {
    pub foreground: bool,
    pub task: Task,
    /// The -f file. Without it, the default file is read when it exists.
    file: Option<PathBuf>,
    /// -h files, which replace the HostKey lines.
    command_keys: Vec<PathBuf>,
    /// -p ports, which replace the Port lines.
    command_ports: Vec<u16>,
    /// -o lines, which count before those of the file, and -g's before them.
    options: Vec<Vec<u8>>,
    /// -C: the connection to print the configuration for.
    pub connection: Option<Connection>,
    pub config: Config,
    #[cfg(target_os = "breenix")]
    pub lease: Option<Lease>,
}

impl Settings {
    pub fn ports(&self) -> Vec<u16> {
        if !self.command_ports.is_empty() {
            return self.command_ports.clone();
        }
        let lines = self.config.every("port", None);
        let named: Vec<u16> = lines.iter().filter_map(|v| port_number(&v[0])).collect();
        if named.is_empty() {
            vec![22]
        } else {
            named
        }
    }

    /// Where to listen: at each address, on its own port or on every port.
    pub fn listen(&self) -> Vec<SocketAddrV4> {
        let ports = self.ports();
        let mut addresses = self.config.addresses();
        if addresses.is_empty() {
            addresses.push((Ipv4Addr::UNSPECIFIED, None));
        }
        let mut found = Vec::new();
        for (address, own) in addresses {
            let ports = own.as_ref().map_or(&ports[..], std::slice::from_ref);
            found.extend(ports.iter().map(|port| SocketAddrV4::new(address, *port)));
        }
        found
    }

    /// The host key files, of -h or else of the HostKey lines. None when
    /// nothing names one, for the default key.
    pub fn key_files(&self) -> Option<Vec<PathBuf>> {
        if !self.command_keys.is_empty() {
            return Some(self.command_keys.clone());
        }
        let lines = self.config.every("hostkey", None);
        if lines.is_empty() {
            return None;
        }
        let named = lines.iter().map(|v| &v[0]).filter(|name| *name != b"none");
        let path = |name: &Vec<u8>| PathBuf::from(OsString::from_vec(name.clone()));
        Some(named.map(path).collect())
    }
}

pub enum Request {
    Serve(Box<Settings>),
    Help,
    Version,
    Sftp {
        target_first: bool,
    },
    #[cfg(target_os = "breenix")]
    ConfinedSftp(Vec<Vec<u8>>),
}

fn usage(first: &[u8]) -> Exit {
    log(&[first], 1);
    report(&[USAGE], 1)
}

/// The parts of a connection that one -C gives.
fn connection(to: &mut Connection, spec: &[u8]) -> Result<(), Exit> {
    for part in spec.split(|b| *b == b',').filter(|part| !part.is_empty()) {
        let bad = |what: &str| {
            let line = format!("Invalid {what}test mode specification {}", shown(part));
            Err(report(&[line.as_bytes()], 1))
        };
        if part == b"invalid-user" {
            to.invalid = true;
            continue;
        }
        let Some(at) = part.iter().position(|b| *b == b'=') else {
            return bad("");
        };
        let value = part[at + 1..].to_vec();
        let address = || std::str::from_utf8(&value).ok()?.parse().ok();
        match &part[..at] {
            b"addr" => to.address = address(),
            b"laddr" => to.local = address(),
            b"user" => to.user = Some(value),
            b"host" => to.host = Some(value),
            b"lport" => match port_number(&value) {
                Some(port) => to.port = Some(port),
                None => return bad(&format!("port '{}' in ", shown(&value))),
            },
            // No Match line can ask for one.
            b"rdomain" => {}
            _ => return bad(""),
        }
    }
    Ok(())
}

pub fn command_line(args: impl Iterator<Item = OsString>) -> Result<Request, Exit> {
    let args: Vec<Vec<u8>> = args.map(OsStringExt::into_vec).collect();
    match args.first().map(Vec::as_slice) {
        Some(b"--help") if args.len() == 1 => return Ok(Request::Help),
        Some(b"--version") if args.len() == 1 => return Ok(Request::Version),
        Some(b"--sftp-server") if args.len() == 1 => {
            return Ok(Request::Sftp {
                target_first: false,
            })
        }
        Some(b"--sftp-server-openssh") if args.len() == 1 => {
            return Ok(Request::Sftp { target_first: true })
        }
        #[cfg(target_os = "breenix")]
        Some(b"--confined-sftp-server") => return Ok(Request::ConfinedSftp(args)),
        _ => {}
    }
    let mut settings = Settings {
        foreground: false,
        task: Task::Serve,
        file: None,
        command_keys: Vec::new(),
        command_ports: Vec::new(),
        options: Vec::new(),
        connection: None,
        config: Config::default(),
        #[cfg(target_os = "breenix")]
        lease: None,
    };
    let mut grace = None;
    let mut shows = false;
    let mut words = args.into_iter();
    while let Some(word) = words.next() {
        #[cfg(target_os = "breenix")]
        if word == b"--allow-peer" {
            let peer = words.next().unwrap_or_default();
            let peer = std::str::from_utf8(&peer)
                .ok()
                .and_then(|text| text.parse::<Ipv4Addr>().ok())
                .filter(|a| !a.is_unspecified() && !a.is_broadcast() && !a.is_multicast());
            let Some(peer) = peer else {
                return Err(report(
                    &[b"sshd: --allow-peer needs one unicast IPv4 address"],
                    1,
                ));
            };
            settings.lease = Some(Lease { peer, done: None });
            continue;
        }
        #[cfg(target_os = "breenix")]
        if word == b"--lease-done" {
            let path = words.next().map(|p| PathBuf::from(OsString::from_vec(p)));
            match (&mut settings.lease, path) {
                (Some(lease), Some(path)) if path.is_absolute() => lease.done = Some(path),
                _ => {
                    return Err(report(
                        &[b"sshd: --lease-done needs --allow-peer and an absolute path"],
                        1,
                    ))
                }
            }
            continue;
        }
        if word == b"--" {
            if let Some(extra) = words.next() {
                return Err(report(
                    &[&[b"Extra argument ", &extra[..], b"."].concat()],
                    1,
                ));
            }
            break;
        }
        if word.len() < 2 || word[0] != b'-' || word.starts_with(b"--") {
            if word.starts_with(b"--") {
                return Err(usage(b"unknown option -- -"));
            }
            return Err(report(
                &[&[b"Extra argument ", &word[..], b"."].concat()],
                1,
            ));
        }
        let mut index = 1;
        while index < word.len() {
            let flag = word[index];
            index += 1;
            match flag {
                // The server listens on IPv4 addresses, and on no others.
                b'4' => {}
                b'6' => {
                    let line = b"sshd: -6: this server listens on IPv4 addresses only";
                    return Err(report(&[line], 1));
                }
                b'D' => settings.foreground = true,
                b'e' => {}
                b'q' => crate::QUIET.store(true, Ordering::Relaxed),
                b'G' => settings.task = Task::ShowAlone,
                b'T' => {
                    shows = true;
                    if settings.task != Task::ShowAlone {
                        settings.task = Task::Show;
                    }
                }
                b't' if settings.task == Task::Serve => settings.task = Task::Check,
                b't' => {}
                b'V' => return Ok(Request::Version),
                b'C' | b'f' | b'g' | b'h' | b'o' | b'p' => {
                    let value = if index < word.len() {
                        word[index..].to_vec()
                    } else if let Some(next) = words.next() {
                        next
                    } else {
                        return Err(usage(
                            &[b"option requires an argument -- ", &[flag][..]].concat(),
                        ));
                    };
                    index = word.len();
                    let path = |value| PathBuf::from(OsString::from_vec(value));
                    match flag {
                        b'C' => connection(settings.connection.get_or_insert_default(), &value)?,
                        b'f' => settings.file = Some(path(value)),
                        b'g' => match seconds(&value) {
                            Some(time) => grace = Some(format!("LoginGraceTime {time}")),
                            None => return Err(report(&[b"Invalid login grace time."], 1)),
                        },
                        b'h' => settings.command_keys.push(path(value)),
                        b'o' => settings.options.push(value),
                        _ => match port_number(&value) {
                            Some(port) => settings.command_ports.push(port),
                            None => return Err(report(&[b"Bad port number."], 1)),
                        },
                    }
                }
                _ if UNSUPPORTED.contains(&flag) => {
                    return Err(usage(
                        &[b"sshd: unsupported option -- ", &[flag][..]].concat(),
                    ));
                }
                _ => return Err(usage(&[b"unknown option -- ", &[flag][..]].concat())),
            }
        }
    }
    if settings.connection.is_some() && !shows {
        let line = b"Config test connection parameter (-C) provided without test mode (-T)";
        return Err(log(&[line], 255));
    }
    settings.options.splice(..0, grace.map(String::into_bytes));
    Ok(Request::Serve(Box::new(settings)))
}

/// Bytes as sshd's log shows them: printable ASCII as it is, a backslash
/// doubled, and any other byte as a backslash and three octal digits.
pub fn shown(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        match byte {
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(byte.into()),
            _ => out.push_str(&format!("\\{byte:03o}")),
        }
    }
    out
}

/// The words after a keyword, up to a comment. Quotes keep spaces, and a
/// backslash keeps a quote, a space, or another backslash. None when a quote
/// does not end.
pub fn words(line: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut words = Vec::new();
    let mut bytes = line.iter().copied().peekable();
    loop {
        while bytes.next_if(u8::is_ascii_whitespace).is_some() {}
        if matches!(bytes.peek(), None | Some(b'#')) {
            return Some(words);
        }
        let mut word = Vec::new();
        let mut quote = None;
        while let Some(byte) = bytes.next() {
            let next = bytes.peek().copied();
            match (byte, quote) {
                (b'\\', _)
                    if matches!(next, Some(b'"' | b'\'' | b'\\'))
                        || (next == Some(b' ') && quote.is_none()) =>
                {
                    word.extend(bytes.next());
                }
                (byte, Some(open)) if byte == open => quote = None,
                (b'"' | b'\'', None) => quote = Some(byte),
                (byte, None) if byte.is_ascii_whitespace() => break,
                _ => word.push(byte),
            }
        }
        if quote.is_some() {
            return None;
        }
        words.push(word);
    }
}

/// Read the settings of the command line, then the configuration file, -f's or
/// the default one when it exists.
pub fn read(settings: &mut Settings) -> Result<(), Exit> {
    let result = read_all(settings);
    let said: Vec<&[u8]> = settings.config.said.iter().map(Vec::as_slice).collect();
    log(&said, 0);
    result.map_err(Exit)
}
fn read_all(settings: &mut Settings) -> Result<(), u8> {
    let config = &mut settings.config;
    for option in &settings.options {
        config.option(option)?;
    }
    let (path, required) = match &settings.file {
        Some(path) => (path.clone(), true),
        None => (PathBuf::from(DEFAULT_CONFIG), false),
    };
    let name = path.as_os_str().as_bytes();
    match fs::read(&path) {
        Ok(text) => config.file(name, &text)?,
        Err(error) if !required && error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            let reason = bu_diag::file_error(&error);
            report(&[&[name, b": ", reason.as_bytes()].concat()], 1);
            return Err(1);
        }
    }
    config.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(args: &[&str], text: &str) -> Box<Settings> {
        let Ok(Request::Serve(mut settings)) =
            command_line(args.iter().map(|arg| OsString::from(*arg)))
        else {
            panic!("refused")
        };
        for option in &settings.options {
            settings.config.option(option).unwrap();
        }
        let done = settings.config.file(b"c", text.as_bytes());
        done.and_then(|()| settings.config.finish()).unwrap();
        settings
    }
    fn at(addresses: &[&str]) -> Vec<SocketAddrV4> {
        addresses.iter().map(|a| a.parse().unwrap()).collect()
    }

    // The lists are what the reference shows for the same lines with -T.
    #[test]
    fn every_port_and_address_counts() {
        let ports = "Port 2201\nPort 2202\n";
        let text = format!("{ports}ListenAddress 127.0.0.1\nListenAddress 127.0.0.2:99\n");
        assert_eq!(
            settings(&["-p", "77", "-p78"], &text).listen(),
            at(&["127.0.0.1:77", "127.0.0.1:78", "127.0.0.2:99"])
        );
        assert_eq!(
            settings(&[], &text).listen(),
            at(&["127.0.0.1:2201", "127.0.0.1:2202", "127.0.0.2:99"])
        );
        let both = settings(&["-oPort=7"], ports).listen();
        assert_eq!(both, at(&["0.0.0.0:7", "0.0.0.0:2201", "0.0.0.0:2202"]));
        assert_eq!(settings(&[], "").listen(), at(&["0.0.0.0:22"]));
    }

    #[test]
    fn host_keys_come_from_the_command_line_then_the_file() {
        let paths = |names: &[&str]| Some(names.iter().map(PathBuf::from).collect());
        let text = "HostKey \"/a b\" # c\nHostKey /c\\ d\n";
        assert_eq!(settings(&["-h", "/k"], text).key_files(), paths(&["/k"]));
        assert_eq!(settings(&[], text).key_files(), paths(&["/a b", "/c d"]));
        assert_eq!(settings(&[], "HostKey none\n").key_files(), paths(&[]));
        assert_eq!(settings(&[], "").key_files(), None);
    }

    #[test]
    fn more_waiting_connections_are_more_often_refused() {
        let limit = Startups::parse(b"10:30:60").unwrap();
        // 30 of 100 at the start, 65 halfway, and all when full.
        for (waiting, odds) in [(9, 0), (10, 30), (35, 65), (59, 98), (60, 100), (900, 100)] {
            let refused = (0..100).filter(|chance| limit.refuse(waiting, *chance));
            assert_eq!(refused.count(), odds, "{waiting}");
        }
    }

    #[test]
    fn diagnostics_show_other_bytes_in_octal() {
        assert_eq!(shown(b"a\xffb\\\n"), "a\\377b\\\\\\012");
    }
}
