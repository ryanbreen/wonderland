//! The options of an address. Each has one spelling that the code uses, its
//! other names, the kind of value, and the groups of socat(1): an address
//! takes the options of its own groups and refuses the others.
use super::log::{fail, show, Result};
use std::time::Duration;

pub(super) const FD: u32 = 1;
pub(super) const NAMED: u32 = 1 << 1;
pub(super) const OPEN: u32 = 1 << 2;
pub(super) const REG: u32 = 1 << 3;
pub(super) const SOCKET: u32 = 1 << 4;
pub(super) const LISTEN: u32 = 1 << 5;
pub(super) const CHILD: u32 = 1 << 6;
pub(super) const RETRY: u32 = 1 << 7;
pub(super) const RANGE: u32 = 1 << 8;
pub(super) const IP4: u32 = 1 << 9;
pub(super) const IP6: u32 = 1 << 10;
pub(super) const TCP: u32 = 1 << 11;
pub(super) const UDP: u32 = 1 << 12;
pub(super) const FORK: u32 = 1 << 13;
pub(super) const EXEC: u32 = 1 << 14;
pub(super) const SHELL: u32 = 1 << 15;
pub(super) const TERMIOS: u32 = 1 << 16;
pub(super) const PTY: u32 = 1 << 17;
pub(super) const SOCKS: u32 = 1 << 18;
pub(super) const HTTP: u32 = 1 << 19;
pub(super) const OPENSSL: u32 = 1 << 20;
pub(super) const SCTP: u32 = 1 << 21;
pub(super) const DCCP: u32 = 1 << 22;
pub(super) const UDPLITE: u32 = 1 << 23;
pub(super) const INTERFACE: u32 = 1 << 24;
pub(super) const QUEUE: u32 = 1 << 25;
pub(super) const READLINE: u32 = 1 << 26;
/// The protocols that have ports.
const PORTS: u32 = TCP | UDP | SCTP | DCCP | UDPLITE;
const ALL: u32 = u32::MAX;
const IP: u32 = IP4 | IP6;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// No value.
    Alone,
    /// 0 or 1, and 1 without a value.
    Switch,
    /// A number, and 1 without a value.
    Number,
    /// A number that has to be there.
    Count,
    Octal,
    Seconds,
    Text,
}
use Kind::*;

const TABLE: &[(&str, Kind, u32)] = &[
    ("cr", Alone, ALL),
    ("crnl crlf", Alone, ALL),
    ("ignoreeof ignoreof", Switch, ALL),
    ("escape", Count, ALL),
    ("readbytes bytes", Count, ALL),
    ("lockfile", Text, ALL),
    ("waitlock", Text, ALL),
    ("umask", Octal, ALL),
    ("chdir cd", Text, ALL),
    ("su substuser", Text, ALL),
    ("setuid", Text, ALL),
    ("setgid", Text, ALL),
    ("chroot", Text, ALL),
    ("setsid sid", Switch, ALL),
    ("shut-none", Alone, FD),
    ("shut-down", Alone, FD),
    ("shut-close", Alone, FD),
    ("shut-null", Alone, FD),
    ("append o-append", Switch, FD | OPEN),
    ("mode perm", Octal, FD | NAMED),
    ("user owner uid", Text, FD | NAMED),
    ("group gid", Text, FD | NAMED),
    ("unlink delete remove", Switch, NAMED),
    ("unlink-early new", Switch, NAMED),
    ("unlink-close", Switch, NAMED),
    (
        "creat create o-creat o-create o_creat o_create",
        Switch,
        OPEN | QUEUE,
    ),
    ("excl o-excl o_excl", Switch, OPEN | QUEUE),
    ("trunc o-trunc", Switch, OPEN),
    ("rdonly o-rdonly o_rdonly", Switch, OPEN),
    ("wronly o-wronly o_wronly", Switch, OPEN),
    ("rdwr o-rdwr o_rdwr", Switch, OPEN),
    ("ftruncate truncate ftruncate32 ftruncate64", Count, REG),
    (
        "seek seek-set lseek lseek32 lseek64 lseek32-set lseek64-set",
        Count,
        REG,
    ),
    ("seek-cur lseek32-cur lseek64-cur", Count, REG),
    ("seek-end lseek32-end lseek64-end", Count, REG),
    ("bind", Text, SOCKET),
    ("pf protocol-family", Text, SOCKET),
    ("connect-timeout", Seconds, SOCKET),
    ("null-eof", Switch, SOCKET),
    ("reuseaddr so-reuseaddr", Number, SOCKET),
    ("reuseport so-reuseport", Number, SOCKET),
    ("keepalive so-keepalive", Number, SOCKET),
    ("broadcast so-broadcast", Number, SOCKET),
    ("sndbuf so-sndbuf", Count, SOCKET),
    ("rcvbuf so-rcvbuf", Count, SOCKET),
    ("rcvtimeo so-rcvtimeo", Seconds, SOCKET),
    ("sndtimeo so-sndtimeo", Seconds, SOCKET),
    ("bindtodevice if interface so-bindtodevice", Text, SOCKET),
    ("type socktype so-type", Count, SOCKET),
    ("protocol prototype so-protocol so-prototype", Count, SOCKET),
    ("setsockopt sockopt", Text, SOCKET),
    ("setsockopt-bin sockopt-bin", Text, SOCKET),
    ("setsockopt-int sockopt-int", Text, SOCKET),
    ("setsockopt-string sockopt-string", Text, SOCKET),
    ("setsockopt-socket sockopt-sock", Text, SOCKET),
    ("setsockopt-listen sockopt-listen", Text, SOCKET),
    ("setsockopt-connected sockopt-conn", Text, SOCKET),
    ("backlog", Count, LISTEN),
    ("accept-timeout listen-timeout", Seconds, LISTEN),
    ("fork", Switch, CHILD),
    ("max-children maxchildren", Count, CHILD),
    ("retry", Number, RETRY),
    ("forever", Switch, RETRY),
    ("interval intervall", Seconds, RETRY),
    ("range", Text, RANGE),
    ("ttl ip-ttl ipttl", Count, IP),
    ("tos ip-tos iptos", Count, IP),
    ("ipv6only ipv6-v6only v6only", Number, IP6),
    ("unicast-hops ipv6-unicast-hops", Count, IP6),
    (
        "membership ip-add-membership ip-membership add-membership",
        Text,
        IP,
    ),
    ("join-group ipv6-join-group ipv6-add-membership", Text, IP6),
    (
        "multicast-ttl ip-multicast-ttl ipmulticastttl multicastttl",
        Count,
        IP,
    ),
    (
        "multicast-loop ip-multicast-loop ipmulticastloop multicastloop",
        Number,
        IP,
    ),
    ("sourceport sp", Text, PORTS),
    ("lowport", Switch, PORTS),
    ("nodelay tcp-nodelay", Number, TCP),
    ("mss maxseg tcp-maxseg", Count, TCP),
    ("keepidle tcp-keepidle", Count, TCP),
    ("keepintvl tcp-keepintvl", Count, TCP),
    ("keepcnt tcp-keepcnt", Count, TCP),
    ("sctp-nodelay", Number, SCTP),
    ("sctp-maxseg", Count, SCTP),
    ("dccp-set-ccid ccid", Count, DCCP),
    ("udplite-send-cscov", Count, UDPLITE),
    ("udplite-recv-cscov", Count, UDPLITE),
    ("retrieve-vlan", Switch, INTERFACE),
    ("tun-device", Text, INTERFACE),
    ("tun-name", Text, INTERFACE),
    ("tun-type", Text, INTERFACE),
    ("iff-no-pi no-pi tun-no-pi", Switch, INTERFACE),
    ("iff-up up", Switch, INTERFACE),
    ("iff-broadcast", Switch, INTERFACE),
    ("iff-debug", Switch, INTERFACE),
    ("iff-loopback loopback", Switch, INTERFACE),
    ("iff-pointopoint pointopoint", Switch, INTERFACE),
    ("iff-notrailers notrailers", Switch, INTERFACE),
    ("iff-running running", Switch, INTERFACE),
    ("iff-noarp noarp", Switch, INTERFACE),
    ("iff-promisc promisc", Switch, INTERFACE),
    ("iff-allmulti allmulti", Switch, INTERFACE),
    ("iff-master master", Switch, INTERFACE),
    ("iff-slave slave", Switch, INTERFACE),
    ("iff-multicast multicast", Switch, INTERFACE),
    ("iff-portsel portsel", Switch, INTERFACE),
    ("iff-automedia automedia", Switch, INTERFACE),
    ("nonblock o-nonblock", Switch, QUEUE),
    ("posixmq-priority mq-prio", Count, QUEUE),
    ("posixmq-flush mq-flush", Switch, QUEUE),
    ("posixmq-maxmsg mq-maxmsg", Count, QUEUE),
    ("posixmq-msgsize mq-msgsize", Count, QUEUE),
    ("history", Text, READLINE),
    ("noprompt", Switch, READLINE),
    ("noecho", Text, READLINE),
    ("prompt", Text, READLINE),
    ("path", Text, EXEC),
    ("login dash", Switch, EXEC),
    ("shell", Text, SHELL),
    ("nofork", Switch, FORK),
    ("pipes", Switch, FORK),
    ("pty", Switch, FORK),
    ("stderr", Switch, FORK),
    ("fdin", Count, FORK),
    ("fdout", Count, FORK),
    ("setpgid pgid", Number, FORK),
    ("ctty tiocsctty", Switch, TERMIOS),
    ("raw", Alone, TERMIOS),
    ("rawer termios-rawer", Alone, TERMIOS),
    ("cfmakeraw termios-cfmakeraw", Alone, TERMIOS),
    ("echo", Switch, TERMIOS),
    ("icanon", Switch, TERMIOS),
    ("isig", Switch, TERMIOS),
    ("opost", Switch, TERMIOS),
    ("onlcr", Switch, TERMIOS),
    ("icrnl", Switch, TERMIOS),
    ("inlcr", Switch, TERMIOS),
    ("igncr", Switch, TERMIOS),
    ("istrip", Switch, TERMIOS),
    ("ixon", Switch, TERMIOS),
    ("ispeed", Count, TERMIOS),
    ("ospeed", Count, TERMIOS),
    ("link symbolic-link", Text, PTY),
    ("wait-slave pty-wait-slave waitslave", Switch, PTY),
    ("pty-interval pty-intervall", Seconds, PTY),
    ("socksport", Text, SOCKS),
    ("socksuser", Text, SOCKS),
    ("socks5username", Text, SOCKS),
    ("socks5password", Text, SOCKS),
    ("proxyport", Text, HTTP),
    ("proxy-auth proxy-authorization proxyauth", Text, HTTP),
    ("resolve proxy-resolve resolv", Switch, HTTP),
    ("http-version", Text, HTTP),
    ("openssl-cafile cafile", Text, OPENSSL),
    ("openssl-capath capath", Text, OPENSSL),
    ("openssl-certificate cert certificate", Text, OPENSSL),
    ("openssl-key key", Text, OPENSSL),
    (
        "openssl-cipherlist cipher cipherlist ciphers",
        Text,
        OPENSSL,
    ),
    ("openssl-commonname cn commonname", Text, OPENSSL),
    ("openssl-verify verify", Switch, OPENSSL),
    ("openssl-no-sni no-sni nosni", Switch, OPENSSL),
    ("openssl-snihost snihost", Text, OPENSSL),
    ("openssl-min-proto-version min-version", Text, OPENSSL),
    ("openssl-max-proto-version max-version", Text, OPENSSL),
    ("openssl-maxfraglen maxfraglen", Count, OPENSSL),
    ("openssl-maxsendfrag maxsendfrag", Count, OPENSSL),
    (
        "openssl-dhparam dh dhparam dhparams openssl-dhparams",
        Text,
        OPENSSL,
    ),
    ("openssl-compress compress", Text, OPENSSL),
    // The system itself has good random numbers for every program.
    ("openssl-egd egd", Text, OPENSSL),
    ("openssl-pseudo pseudo", Switch, OPENSSL),
];

/// The names for -hh.
pub(super) fn names() -> impl Iterator<Item = &'static str> {
    TABLE.iter().map(|(names, ..)| *names)
}

enum Value {
    Number(i64),
    Seconds(Duration),
    Text(Vec<u8>),
    /// An empty value, as in reuseaddr=, which leaves the system's own.
    Unset,
}

#[derive(Default)]
pub(super) struct Options(Vec<(&'static str, Value)>);
impl Options {
    /// Take one option. GROUPS are those of the address.
    pub fn add(&mut self, name: &[u8], value: Option<Vec<u8>>, groups: u32) -> Result<()> {
        let lower = name.to_ascii_lowercase();
        // A baud rate is its own name.
        if let Some(rate) = lower.strip_prefix(b"b").and_then(integer) {
            if groups & TERMIOS != 0 && rate > 0 {
                self.0.push(("speed", Value::Number(rate)));
                return Ok(());
            }
        }
        let Some((names, kind, wanted)) = TABLE
            .iter()
            .find(|(names, ..)| names.split(' ').any(|n| n.as_bytes() == lower))
        else {
            return Err(fail(format!(
                "parseopts_table(): unknown option \"{}\"",
                show(name)
            )));
        };
        if wanted & groups == 0 {
            return Err(fail(format!(
                "parseopts_table(): option \"{}\" not supported with this address type",
                show(name)
            )));
        }
        let text = [name, b"=", value.as_deref().unwrap_or_default()].concat();
        let missing = || {
            fail(format!(
                "parseopts(): missing numerical value of option \"{}\"",
                show(if value.is_some() { &text } else { name })
            ))
        };
        let garbage = || {
            fail(format!(
                "parseopts(): trailing garbage in numerical arg of option \"{}\"",
                show(name)
            ))
        };
        let first = names.split(' ').next().unwrap_or_default();
        // Only what counts bytes of a file or of the data can be longer than an integer of C.
        let long = first.starts_with("seek") || matches!(first, "ftruncate" | "readbytes");
        let number = |bytes: &[u8]| match integer(bytes) {
            Some(n) if !long && i32::try_from(n).is_err() => Err(fail(format!(
                "parseopts(): the value of option \"{}\" is too large",
                show(&text)
            ))),
            Some(n) => Ok(Value::Number(n)),
            None if bytes.first().is_some_and(u8::is_ascii_digit) => Err(garbage()),
            None => Err(missing()),
        };
        let parsed = match (kind, &value) {
            (Alone, None) | (Switch | Number, None) => Value::Number(1),
            (Alone, Some(_)) => {
                return Err(fail(format!(
                    "parseopts(): option \"{}\" does not take a value",
                    show(name)
                )))
            }
            (Switch | Number, Some(v)) if v.is_empty() => Value::Unset,
            (Switch | Number | Count, Some(v)) => number(v)?,
            (Octal, Some(v)) => {
                let digits = std::str::from_utf8(v).ok().filter(|v| !v.starts_with('+'));
                match digits.and_then(|v| u32::from_str_radix(v, 8).ok()) {
                    Some(n) => Value::Number(n.into()),
                    None => return Err(missing()),
                }
            }
            (Seconds, Some(v)) => Value::Seconds(seconds(v).ok_or_else(missing)?),
            (Text, Some(v)) => Value::Text(v.clone()),
            (Text, None) => {
                return Err(fail(format!(
                    "parseopts(): option \"{}\": value required",
                    show(name)
                )))
            }
            (Count | Octal | Seconds, None) => return Err(missing()),
        };
        self.0.push((first, parsed));
        Ok(())
    }
    fn last(&self, name: &str) -> Option<&Value> {
        self.0
            .iter()
            .rev()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v)
    }
    /// The names in the order given, for options whose order matters.
    pub fn order(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.0.iter().map(|(name, _)| *name)
    }
    pub fn number(&self, name: &str) -> Option<i64> {
        match self.last(name) {
            Some(Value::Number(n)) => Some(*n),
            _ => None,
        }
    }
    /// Whether a switch is on.
    pub fn on(&self, name: &str) -> bool {
        self.number(name).is_some_and(|n| n != 0)
    }
    /// Whether the option is there with an empty value.
    pub fn unset(&self, name: &str) -> bool {
        matches!(self.last(name), Some(Value::Unset))
    }
    pub fn text(&self, name: &str) -> Option<&[u8]> {
        match self.last(name) {
            Some(Value::Text(t)) => Some(t),
            _ => None,
        }
    }
    pub fn texts<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a [u8]> {
        self.0.iter().filter_map(move |(n, v)| match v {
            Value::Text(t) if *n == name => Some(&t[..]),
            _ => None,
        })
    }
    pub fn time(&self, name: &str) -> Option<Duration> {
        match self.last(name) {
            Some(Value::Seconds(t)) => Some(*t),
            _ => None,
        }
    }
}

/// A number in C's decimal, octal, or hexadecimal form.
pub(super) fn integer(bytes: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(bytes).ok()?;
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, text),
    };
    if digits.starts_with(['-', '+']) {
        return None;
    }
    let value = if let Some(hex) = digits.strip_prefix("0x").or(digits.strip_prefix("0X")) {
        i64::from_str_radix(hex, 16)
    } else if digits.len() > 1 && digits.starts_with('0') {
        i64::from_str_radix(digits, 8)
    } else {
        digits.parse()
    };
    value.ok().map(|n| sign * n)
}

pub(super) fn seconds(bytes: &[u8]) -> Option<Duration> {
    let text = std::str::from_utf8(bytes).ok()?;
    if !text.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    Duration::try_from_secs_f64(text.parse().ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::{integer, seconds, Options, IP4, NAMED, TABLE};
    use std::{collections::HashSet, time::Duration};

    #[test]
    fn values_and_groups_are_checked() {
        let message = |name: &str, value: Option<&str>, groups| {
            let e = Options::default()
                .add(name.as_bytes(), value.map(|v| v.into()), groups)
                .err()
                .unwrap();
            String::from_utf8(e.text).unwrap()
        };
        assert_eq!(
            message("ttl", Some("abc"), IP4),
            "parseopts(): missing numerical value of option \"ttl=abc\""
        );
        assert_eq!(
            message("link", Some("x"), IP4),
            "parseopts_table(): option \"link\" not supported with this address type"
        );
        assert_eq!(
            message("foo", None, IP4),
            "parseopts_table(): unknown option \"foo\""
        );
        let mut o = Options::default();
        o.add(b"PERM", Some(b"640".to_vec()), NAMED).unwrap();
        o.add(b"unlink-close", Some(b"0".to_vec()), NAMED).unwrap();
        assert_eq!(o.number("mode"), Some(0o640));
        assert!(!o.on("unlink-close"));
        assert_eq!((integer(b"0x1b"), integer(b"010")), (Some(27), Some(8)));
        assert_eq!(seconds(b".5"), Some(Duration::from_millis(500)));
    }

    #[test]
    fn no_name_is_there_twice() {
        let mut seen = HashSet::new();
        for name in TABLE.iter().flat_map(|(names, ..)| names.split(' ')) {
            assert!(seen.insert(name), "{name}");
        }
    }
}
