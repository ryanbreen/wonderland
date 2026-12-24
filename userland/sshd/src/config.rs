//! sshd(8)'s command line and the sshd_config(5) keywords this server
//! supports. Diagnostics follow the reference's wording where a case pins
//! it; keywords and values are bytes and stay bytes.
use crate::{log, report, Exit};
#[cfg(any(target_os = "breenix", test))]
use std::net::SocketAddrV4;
use std::{
    ffi::OsString,
    fs, io,
    net::Ipv4Addr,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

pub const DEFAULT_CONFIG: &str = "/etc/ssh/sshd_config";
#[cfg(any(target_os = "breenix", test))]
const DEFAULT_PORT: u16 = 22;
/// The seconds that a login may take, and 0 for no limit.
#[cfg(target_os = "breenix")]
pub const GRACE: u32 = 120;

const USAGE: &[u8] = b"usage: sshd [-DetV] [-f config_file] [-h host_key_file] [-p port]";

/// OpenSSH's sshd(8) options that this server does not implement.
const UNSUPPORTED_FLAGS: &[u8] = b"46dGiqrT";
const UNSUPPORTED_VALUES: &[u8] = b"CcEgkou";

/// The sshd_config(5) keywords this server does not implement. A file that
/// uses one is refused rather than served with the setting ignored.
const UNSUPPORTED_KEYWORDS: &[&str] = &[
    "acceptenv",
    "addressfamily",
    "allowagentforwarding",
    "allowgroups",
    "allowstreamlocalforwarding",
    "allowtcpforwarding",
    "allowusers",
    "authenticationmethods",
    "authorizedkeyscommand",
    "authorizedkeyscommanduser",
    "authorizedkeysfile",
    "authorizedprincipalscommand",
    "authorizedprincipalscommanduser",
    "authorizedprincipalsfile",
    "banner",
    "casignaturealgorithms",
    "channeltimeout",
    "chrootdirectory",
    "ciphers",
    "clientalivecountmax",
    "clientaliveinterval",
    "compression",
    "denygroups",
    "denyusers",
    "disableforwarding",
    "exposeauthinfo",
    "fingerprinthash",
    "forcecommand",
    "gatewayports",
    "gssapiauthentication",
    "gssapicleanupcredentials",
    "gssapistrictacceptorcheck",
    "hostbasedacceptedalgorithms",
    "hostbasedauthentication",
    "hostbasedusesnamefrompacketonly",
    "hostcertificate",
    "hostkeyagent",
    "hostkeyalgorithms",
    "ignorerhosts",
    "ignoreuserknownhosts",
    "include",
    "ipqos",
    "kerberosauthentication",
    "kerberosgetafstoken",
    "kerberosorlocalpasswd",
    "kerberosticketcleanup",
    "kexalgorithms",
    "loglevel",
    "logverbose",
    "macs",
    "match",
    "maxauthtries",
    "maxsessions",
    "modulifile",
    "permitemptypasswords",
    "permitlisten",
    "permitopen",
    "permittty",
    "permittunnel",
    "permituserenvironment",
    "permituserrc",
    "perpenaltysource",
    "persourcemaxstartups",
    "persourcenetblocksize",
    "persourcepenalties",
    "persourcepenaltyexemptlist",
    "pidfile",
    "printlastlog",
    "printmotd",
    "pubkeyacceptedalgorithms",
    "pubkeyauthoptions",
    "refuseconnection",
    "rekeylimit",
    "requiredrsasize",
    "revokedkeys",
    "rdomain",
    "securitykeyprovider",
    "setenv",
    "streamlocalbindmask",
    "streamlocalbindunlink",
    "strictmodes",
    "syslogfacility",
    "tcpkeepalive",
    "trustedusercakeys",
    "unusedconnectiontimeout",
    "usedns",
    "usepam",
    "versionaddendum",
    "x11displayoffset",
    "x11forwarding",
    "x11uselocalhost",
    "xauthlocation",
];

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
    fn parse(value: &[u8]) -> Option<Self> {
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
fn seconds(value: &[u8]) -> Option<u32> {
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

pub struct Settings {
    pub foreground: bool,
    pub test: bool,
    /// The -f file. Without it, the default file is read when it exists.
    pub file: Option<PathBuf>,
    /// -h files, which replace the HostKey lines.
    pub command_keys: Vec<PathBuf>,
    /// -p ports, which replace the Port lines.
    pub command_ports: Vec<u16>,
    pub ports: Vec<u16>,
    pub addresses: Vec<(Ipv4Addr, Option<u16>)>,
    pub host_keys: Vec<PathBuf>,
    /// Of these the first line counts, and of MaxStartups the last.
    pub pubkey: Option<bool>,
    pub grace: Option<u32>,
    pub startups: Startups,
    #[cfg(target_os = "breenix")]
    pub lease: Option<Lease>,
}

impl Settings {
    /// Where to listen: at each address, on its own port or on every port.
    #[cfg(any(target_os = "breenix", test))]
    pub fn listen(&self) -> Vec<SocketAddrV4> {
        let ports = match (&self.command_ports[..], &self.ports[..]) {
            ([], []) => &[DEFAULT_PORT],
            ([], ports) | (ports, _) => ports,
        };
        let addresses = match &self.addresses[..] {
            [] => &[(Ipv4Addr::UNSPECIFIED, None)],
            addresses => addresses,
        };
        let mut found = Vec::new();
        for (address, own) in addresses {
            let ports = own.as_ref().map_or(ports, std::slice::from_ref);
            found.extend(ports.iter().map(|port| SocketAddrV4::new(*address, *port)));
        }
        found
    }

    /// The host key files: -h, else HostKey, else an empty list (the
    /// default key).
    pub fn key_files(&self) -> &[PathBuf] {
        if self.command_keys.is_empty() {
            &self.host_keys
        } else {
            &self.command_keys
        }
    }
}

pub enum Request {
    Serve(Settings),
    Help,
    Version,
    Sftp { target_first: bool },
}

fn usage(first: &[u8]) -> Exit {
    log(&[first], 1);
    report(&[USAGE], 1)
}

fn port_number(value: &[u8]) -> Option<u16> {
    let text = std::str::from_utf8(value).ok()?;
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse::<u16>().ok().filter(|&port| port != 0)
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
        _ => {}
    }
    let mut settings = Settings {
        foreground: false,
        test: false,
        file: None,
        command_keys: Vec::new(),
        command_ports: Vec::new(),
        ports: Vec::new(),
        addresses: Vec::new(),
        host_keys: Vec::new(),
        pubkey: None,
        grace: None,
        startups: Startups::DEFAULT,
        #[cfg(target_os = "breenix")]
        lease: None,
    };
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
                b'D' => settings.foreground = true,
                b'e' => {}
                b't' => settings.test = true,
                b'V' => return Ok(Request::Version),
                b'f' | b'h' | b'p' => {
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
                    match flag {
                        b'f' => settings.file = Some(PathBuf::from(OsString::from_vec(value))),
                        b'h' => settings
                            .command_keys
                            .push(PathBuf::from(OsString::from_vec(value))),
                        _ => match port_number(&value) {
                            Some(port) => settings.command_ports.push(port),
                            None => return Err(report(&[b"Bad port number."], 1)),
                        },
                    }
                }
                _ if UNSUPPORTED_FLAGS.contains(&flag) || UNSUPPORTED_VALUES.contains(&flag) => {
                    return Err(usage(
                        &[b"sshd: unsupported option -- ", &[flag][..]].concat(),
                    ));
                }
                _ => return Err(usage(&[b"unknown option -- ", &[flag][..]].concat())),
            }
        }
    }
    Ok(Request::Serve(settings))
}

/// Bytes as sshd's log shows them: printable ASCII as it is, a backslash
/// doubled, and any other byte as a backslash and three octal digits.
pub fn visible(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        match byte {
            b'\\' => out.extend_from_slice(b"\\\\"),
            0x20..=0x7e => out.push(byte),
            _ => out.extend_from_slice(format!("\\{byte:03o}").as_bytes()),
        }
    }
    out
}

fn yes_no(value: &[u8]) -> Option<bool> {
    match &value.to_ascii_lowercase()[..] {
        b"yes" => Some(true),
        b"no" => Some(false),
        _ => None,
    }
}

fn address(value: &[u8]) -> Result<(Ipv4Addr, Option<u16>), Vec<u8>> {
    let (host, port) = match value.iter().position(|b| *b == b':') {
        Some(at) => (&value[..at], Some(&value[at + 1..])),
        None => (value, None),
    };
    let text = std::str::from_utf8(host).unwrap_or_default();
    // An IPv6 address has more colons.
    let Ok(ip) = text.parse() else {
        return Err([b"invalid IPv4 address \"", &visible(value)[..], b"\"."].concat());
    };
    match port.map(port_number) {
        Some(None) => Err(b"bad port number".to_vec()),
        port => Ok((ip, port.flatten())),
    }
}

/// The words after a keyword, up to a comment. Quotes keep spaces, and a
/// backslash keeps a quote, a space, or another backslash. None when a quote
/// does not end.
fn words(line: &[u8]) -> Option<Vec<Vec<u8>>> {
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

/// Read the configuration file, -f's or the default one when it exists.
pub fn read_file(settings: &mut Settings) -> Result<(), Exit> {
    let (path, required) = match &settings.file {
        Some(path) => (path.clone(), true),
        None => (PathBuf::from(DEFAULT_CONFIG), false),
    };
    let text = match fs::read(&path) {
        Ok(text) => text,
        Err(error) if !required && error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            let name = path.as_os_str().as_bytes();
            let reason = bu_diag::file_error(&error);
            return Err(report(&[&[name, b": ", reason.as_bytes()].concat()], 1));
        }
    };
    parse(settings, &path, &text)
}

/// Apply the keyword lines of `text`, the file at `path`.
pub fn parse(settings: &mut Settings, path: &Path, text: &[u8]) -> Result<(), Exit> {
    let name = path.as_os_str().as_bytes();
    let at = |line: usize| [name, format!(" line {line}: ").as_bytes()].concat();
    let mut bad = 0usize;
    let mut problems: Vec<Vec<u8>> = Vec::new();
    for (index, raw) in text.split(|&b| b == b'\n').enumerate() {
        let number = index + 1;
        let line = raw.trim_ascii();
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let split = line
            .iter()
            .position(|&b| b == b'=' || b.is_ascii_whitespace())
            .unwrap_or(line.len());
        let keyword = &line[..split];
        let mut rest = line[split..].trim_ascii_start();
        if let Some(after) = rest.strip_prefix(b"=") {
            rest = after.trim_ascii_start();
        }
        let lower = keyword.to_ascii_lowercase();
        let known = matches!(
            lower.as_slice(),
            b"port"
                | b"listenaddress"
                | b"hostkey"
                | b"permitrootlogin"
                | b"passwordauthentication"
                | b"kbdinteractiveauthentication"
                | b"challengeresponseauthentication"
                | b"pubkeyauthentication"
                | b"subsystem"
                | b"logingracetime"
                | b"maxstartups"
        );
        if !known {
            let unsupported =
                std::str::from_utf8(&lower).is_ok_and(|word| UNSUPPORTED_KEYWORDS.contains(&word));
            let reason: &[u8] = if unsupported {
                b"Unsupported option "
            } else {
                b"Bad configuration option: "
            };
            problems.push(
                [
                    name,
                    format!(": line {number}: ").as_bytes(),
                    reason,
                    &visible(keyword),
                ]
                .concat(),
            );
            bad += 1;
            continue;
        }
        if rest.is_empty() {
            problems.push(
                [
                    &at(number)[..],
                    b"no argument after keyword \"",
                    &visible(keyword),
                    b"\"",
                ]
                .concat(),
            );
            bad += 1;
            continue;
        }
        let Some(values) = words(rest) else {
            problems.push([&at(number)[..], b"invalid quotes"].concat());
            bad += 1;
            continue;
        };
        let value = values.first().map_or(&b""[..], |word| word);
        let fatal = |message: &[u8]| {
            flush(&problems);
            Err(log(&[&[&at(number)[..], message].concat()], 255))
        };
        if value.is_empty() {
            return fatal(match lower.as_slice() {
                b"port" => b"missing port number.",
                b"listenaddress" => b"missing address",
                b"hostkey" => b"missing file name.",
                b"logingracetime" => b"missing time value.",
                b"maxstartups" => b"MaxStartups missing argument.",
                b"subsystem" => b"Subsystem missing argument.",
                _ => b"missing argument.",
            });
        }
        match lower.as_slice() {
            b"port" => match port_number(value) {
                Some(port) => settings.ports.push(port),
                None => return fatal(b"Badly formatted port number."),
            },
            b"listenaddress" => match address(value) {
                _ if values.len() > 1 => return fatal(b"bad ListenAddress syntax"),
                Ok(found) => settings.addresses.push(found),
                Err(why) => return fatal(&why),
            },
            b"logingracetime" => match seconds(value) {
                Some(grace) => {
                    settings.grace.get_or_insert(grace);
                }
                None => return fatal(b"invalid time value."),
            },
            b"maxstartups" => match Startups::parse(value) {
                Some(startups) => settings.startups = startups,
                None => return fatal(b"Invalid MaxStartups spec."),
            },
            b"hostkey" => settings
                .host_keys
                .push(PathBuf::from(OsString::from_vec(value.to_vec()))),
            // These settings cannot let root log in or offer a password
            // method, which the server lacks; each value is still checked.
            b"permitrootlogin" => {
                if !matches!(
                    &value.to_ascii_lowercase()[..],
                    b"yes"
                        | b"no"
                        | b"prohibit-password"
                        | b"without-password"
                        | b"forced-commands-only"
                ) {
                    return fatal(
                        &[b"unsupported option \"", &visible(value)[..], b"\"."].concat(),
                    );
                }
            }
            b"passwordauthentication"
            | b"kbdinteractiveauthentication"
            | b"challengeresponseauthentication" => {
                if yes_no(value).is_none() {
                    return fatal(
                        &[b"unsupported option \"", &visible(value)[..], b"\"."].concat(),
                    );
                }
            }
            b"pubkeyauthentication" => match yes_no(value) {
                Some(allowed) => {
                    settings.pubkey.get_or_insert(allowed);
                }
                None => {
                    return fatal(&[b"unsupported option \"", &visible(value)[..], b"\"."].concat())
                }
            },
            // The SFTP server is built in, whatever command the line names.
            // It takes no arguments, so one such as -R (read-only) is refused
            // rather than ignored.
            _ => {
                if !value.eq_ignore_ascii_case(b"sftp") {
                    return fatal(
                        &[b"unsupported subsystem \"", &visible(value)[..], b"\"."].concat(),
                    );
                }
                if let Some(argument) = values.get(2) {
                    return fatal(
                        &[b"unsupported option \"", &visible(argument)[..], b"\"."].concat(),
                    );
                }
                if values.len() < 2 {
                    return fatal(b"Missing subsystem command.");
                }
                continue;
            }
        }
        if values.len() > 1 {
            problems.push(
                [
                    &at(number)[..],
                    b"keyword ",
                    keyword,
                    b" extra arguments at end of line",
                ]
                .concat(),
            );
            bad += 1;
        }
    }
    flush(&problems);
    if bad > 0 {
        let line = [
            name,
            format!(": terminating, {bad} bad configuration options").as_bytes(),
        ]
        .concat();
        return Err(log(&[&line], 255));
    }
    Ok(())
}

fn flush(problems: &[Vec<u8>]) {
    let lines: Vec<&[u8]> = problems.iter().map(Vec::as_slice).collect();
    log(&lines, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        match command_line(std::iter::empty()) {
            Ok(Request::Serve(settings)) => settings,
            _ => panic!("no settings"),
        }
    }

    #[test]
    fn keywords_set_the_listener_and_keys() {
        let mut s = settings();
        let text = b"# comment\n\nPORT 2222\nlistenaddress=127.0.0.1\nHostKey /k\nPubkeyAuthentication no\nSubsystem sftp internal-sftp\n";
        assert!(parse(&mut s, Path::new("c"), text).is_ok());
        assert_eq!(s.listen(), at(&["127.0.0.1:2222"]));
        assert_eq!(s.key_files(), [PathBuf::from("/k")]);
        assert_eq!(s.pubkey, Some(false));
    }

    fn at(addresses: &[&str]) -> Vec<SocketAddrV4> {
        addresses.iter().map(|a| a.parse().unwrap()).collect()
    }

    // The lists are what the reference shows for the same lines with -T.
    #[test]
    fn every_port_and_address_counts() {
        let text = b"Port 2201\nListenAddress 127.0.0.1\nListenAddress 127.0.0.2:99\nPort 2202\n";
        let Ok(Request::Serve(mut s)) =
            command_line(["-p", "77", "-p78"].map(OsString::from).into_iter())
        else {
            panic!("refused")
        };
        assert!(parse(&mut s, Path::new("c"), text).is_ok());
        assert_eq!(
            s.listen(),
            at(&["127.0.0.1:77", "127.0.0.1:78", "127.0.0.2:99"])
        );
        s.command_ports.clear();
        assert_eq!(
            s.listen(),
            at(&["127.0.0.1:2201", "127.0.0.1:2202", "127.0.0.2:99"])
        );
        s.addresses.clear();
        assert_eq!(s.listen(), at(&["0.0.0.0:2201", "0.0.0.0:2202"]));
        assert_eq!(settings().listen(), at(&["0.0.0.0:22"]));
    }

    #[test]
    fn the_first_line_counts_except_for_max_startups() {
        let text = b"LoginGraceTime 1h30m\nLoginGraceTime 6\nMaxStartups 5\nMaxStartups 6x\n\
            PubkeyAuthentication NO\nPubkeyAuthentication yes\nHostKey \"/a b\" # c\nHostKey /c\\ d\n";
        let mut s = settings();
        assert!(parse(&mut s, Path::new("c"), text).is_ok());
        assert_eq!((s.grace, s.pubkey), (Some(5400), Some(false)));
        let six = Startups {
            start: 6,
            rate: 30,
            full: 6,
        };
        assert_eq!(s.startups, six);
        assert_eq!(s.key_files(), ["/a b", "/c d"].map(PathBuf::from));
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
    fn command_line_port_and_keys_win() {
        let Ok(Request::Serve(mut s)) = command_line(
            ["-Dt", "-p2200", "-h", "/a"]
                .map(OsString::from)
                .into_iter(),
        ) else {
            panic!("refused")
        };
        assert!(parse(&mut s, Path::new("c"), b"Port 22\nHostKey /b\n").is_ok());
        assert!(s.foreground && s.test);
        assert_eq!(s.listen(), at(&["0.0.0.0:2200"]));
        assert_eq!(s.key_files(), [PathBuf::from("/a")]);
    }

    #[test]
    fn bad_and_unsupported_keywords_are_refused() {
        for text in [
            &b"Bogus yes\n"[..],
            b"X11Forwarding yes\n",
            b"Port\n",
            b"Port 0\n",
            b"Port 22 23\n",
            b"ListenAddress 127.0.0.1 127.0.0.2\n",
            b"ListenAddress ::1\n",
            b"HostKey \"/a\n",
            b"LoginGraceTime -1\n",
            b"LoginGraceTime 5000000000\n",
            b"LoginGraceTime 30x\n",
            b"MaxStartups 0\n",
            b"MaxStartups 10:30\n",
            b"MaxStartups 10:30:9\n",
            b"MaxStartups 10:101:200\n",
            b"Subsystem sftp internal-sftp -R\n",
            b"Subsystem sftp /usr/lib/sftp-server -u 077\n",
        ] {
            let mut s = settings();
            assert!(matches!(
                parse(&mut s, Path::new("c"), text),
                Err(Exit(255))
            ));
        }
    }

    #[test]
    fn diagnostics_show_other_bytes_in_octal() {
        assert_eq!(visible(b"a\xffb\\\n"), b"a\\377b\\\\\\012");
    }
}
