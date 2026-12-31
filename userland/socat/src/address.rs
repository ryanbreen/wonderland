//! The address types of socat(1): what each takes, and how it opens.
use super::{
    any,
    channel::{Datagram, End, Filter, Peer, Reader, Shut, Way, Writer},
    lex::word,
    log::*,
    options::*,
    program, queue, readline, socket, terminal, waited, Context, Family,
};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Seek, SeekFrom},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{fchown, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::UnixStream,
        },
    },
    path::{Path, PathBuf},
    rc::Rc,
};

pub(super) fn path(bytes: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(bytes))
}

/// What socat removes when it ends.
pub(super) enum Cleanup {
    /// An entry of the file system that it made. It never removes one that something else has put
    /// there.
    Entry(PathBuf, u64, u64),
    /// A message queue.
    Queue(Vec<u8>),
}
impl Cleanup {
    pub fn new(path: &Path) -> io::Result<Self> {
        let m = path.symlink_metadata()?;
        // The process may change its directory before it removes the entry.
        let path = std::path::absolute(path)?;
        Ok(Self::Entry(path, m.dev(), m.ino()))
    }
    pub fn remove(&self) {
        match self {
            Self::Entry(path, device, inode) => {
                let same = |m: std::fs::Metadata| (m.dev(), m.ino()) == (*device, *inode);
                if path.symlink_metadata().is_ok_and(same) {
                    let _ = std::fs::remove_file(path);
                }
            }
            Self::Queue(name) => queue::remove(name),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Stdio,
    Readline,
    Stdin,
    Stdout,
    Stderr,
    Fd,
    Open,
    Create,
    Gopen,
    Pipe,
    Pair,
    Connect,
    Listen,
    UdpConnect,
    UdpListen,
    Send,
    Exchange,
    Receive,
    ReceiveFrom,
    UnixConnect,
    UnixListen,
    UnixClient,
    UnixSend,
    UnixReceive,
    UnixReceiveFrom,
    Exec,
    System,
    Shell,
    Pty,
    Socks4,
    Socks4a,
    Socks5,
    /// The proxy listens.
    Socks5Listen,
    Proxy,
    Secure,
    SecureListen,
    /// The same two over UDP.
    Datagram,
    DatagramListen,
    AcceptFd,
    AnyConnect,
    AnyListen,
    AnySend,
    AnyExchange,
    AnyReceive,
    AnyReceiveFrom,
    VsockConnect,
    VsockListen,
    Interface,
    Tunnel,
    /// A message queue, both ways, or one way.
    Queue,
    QueueRead,
    /// One message.
    QueueReceive,
    QueueSend,
}
/// What socket(2) makes for an address of IP.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Transport {
    /// TCP for a stream, and UDP for datagrams.
    Usual,
    Sctp,
    Dccp,
    UdpLite,
    /// Packets of a protocol that the last word names by its number.
    Raw,
}

pub(super) struct Address {
    /// The type as the original writes it in messages.
    pub name: String,
    pub kind: Kind,
    pub family: Option<Family>,
    pub transport: Transport,
    /// A UNIX name that has no entry in the file system.
    pub hidden: bool,
    pub words: Vec<Vec<u8>>,
    pub options: Options,
}

const NETWORK: u32 = FD | SOCKET | IP4 | IP6;
const ANY_IP: u32 = IP4 | IP6 | UDP | TCP | SCTP | DCCP | UDPLITE;
const ANY_FILE: u32 = FD | REG | SOCKET | TERMIOS | ANY_IP;
const PROGRAM: u32 = FD | SOCKET | EXEC | FORK | TERMIOS | PTY;

/// The address types for -h, with what each takes.
pub(super) const TYPES: &[&str] = &[
    "ABSTRACT-CLIENT:<name>, and -CONNECT, -LISTEN, -RECV, -RECVFROM, and -SENDTO",
    "ACCEPT-FD:<fdnum>",
    "CREATE:<filename>",
    "DCCP-CONNECT:<host>:<port> and DCCP-LISTEN:<port>, and DCCP4 and DCCP6",
    "EXEC:<command-line>",
    "FD:<fdnum>",
    "GOPEN:<filename>",
    "INTERFACE:<interface>",
    "IP-DATAGRAM:<host>:<protocol>, and IP4 and IP6 for each IP type",
    "IP-RECV:<protocol>",
    "IP-RECVFROM:<protocol>",
    "IP-SENDTO:<host>:<protocol>",
    "OPEN:<filename>",
    "OPENSSL:<host>:<port>",
    "OPENSSL-DTLS-CLIENT:<host>:<port>, and DTLS",
    "OPENSSL-DTLS-SERVER:<port>, and DTLS-LISTEN",
    "OPENSSL-LISTEN:<port>",
    "PIPE[:<filename>]",
    "POSIXMQ:<mqname>, and -READ, -RECV, and -SEND",
    "PROXY:<proxy-server>:<host>:<port>",
    "PTY",
    "READLINE",
    "SCTP-CONNECT:<host>:<port> and SCTP-LISTEN:<port>, and SCTP4 and SCTP6",
    "SHELL:<shell-command>",
    "SOCKET-CONNECT:<domain>:<protocol>:<remote-address>",
    "SOCKET-DATAGRAM:<domain>:<type>:<protocol>:<remote-address>, and SOCKET-SENDTO",
    "SOCKET-LISTEN:<domain>:<protocol>:<local-address>",
    "SOCKET-RECV:<domain>:<type>:<protocol>:<local-address>, and SOCKET-RECVFROM",
    "SOCKETPAIR",
    "SOCKS4:<socks-server>:<host>:<port>, and SOCKS4A",
    "SOCKS5-CONNECT:<socks-server>[:<socks-port>]:<target-host>:<target-port>",
    "SOCKS5-LISTEN:<socks-server>[:<socks-port>]:<listen-host>:<listen-port>",
    "STDIN, STDOUT, STDERR, and STDIO (-)",
    "SYSTEM:<shell-command>",
    "TCP-CONNECT:<host>:<port>, and TCP4 and TCP6",
    "TCP-LISTEN:<port>, and TCP4 and TCP6",
    "TUN[:<ip-addr>/<bits>]",
    "UDP-CONNECT:<host>:<port>, and UDP4 and UDP6 for each UDP type",
    "UDP-DATAGRAM:<host>:<port>",
    "UDP-LISTEN:<port>",
    "UDP-RECV:<port>",
    "UDP-RECVFROM:<port>",
    "UDP-SENDTO:<host>:<port>",
    "UDPLITE-CONNECT:<host>:<port>, and the other types of UDP",
    "UNIX-CLIENT:<filename>, and -CONNECT, -LISTEN, -RECV, -RECVFROM, and -SENDTO",
    "VSOCK-CONNECT:<cid>:<port>",
    "VSOCK-LISTEN:<port>",
];

struct Type {
    name: String,
    kind: Kind,
    family: Option<Family>,
    transport: Transport,
    hidden: bool,
    takes: &'static str,
    least: usize,
    most: usize,
    groups: u32,
}

fn named(word: &[u8]) -> Option<Type> {
    let upper = word.to_ascii_uppercase();
    let text = std::str::from_utf8(&upper).ok()?;
    let plain = |name: &str, kind, takes: &'static str, groups| {
        let count = usize::from(!takes.is_empty());
        Type {
            name: name.to_owned(),
            kind,
            family: None,
            transport: Transport::Usual,
            hidden: false,
            takes,
            least: count,
            most: count,
            groups,
        }
    };
    let far = |name: &str, kind, takes, groups, least, most| Type {
        least,
        most,
        ..plain(name, kind, takes, groups | NETWORK | TCP | CHILD | RETRY)
    };
    let any = |name: &str, kind, takes: &'static str, groups| {
        let count = takes.split(':').count();
        Type {
            least: count,
            most: count,
            ..plain(name, kind, takes, groups | FD | SOCKET)
        }
    };
    const REMOTE: &str = "<domain>:<type>:<protocol>:<remote-address>";
    const LOCAL: &str = "<domain>:<type>:<protocol>:<local-address>";
    Some(match text {
        "-" | "STDIO" => plain("STDIO", Kind::Stdio, "", ANY_FILE),
        "READLINE" => plain("READLINE", Kind::Readline, "", FD | READLINE),
        "STDIN" => plain("STDIN", Kind::Stdin, "", ANY_FILE),
        "STDOUT" => plain("STDOUT", Kind::Stdout, "", ANY_FILE),
        "STDERR" => plain("STDERR", Kind::Stderr, "", ANY_FILE),
        "FD" => plain("FD", Kind::Fd, "<fdnum>", ANY_FILE),
        "OPEN" | "FILE" => plain(
            "OPEN",
            Kind::Open,
            "<filename>",
            FD | REG | NAMED | OPEN | TERMIOS,
        ),
        "CREATE" | "CREAT" => plain("CREATE", Kind::Create, "<filename>", FD | REG | NAMED),
        "GOPEN" => {
            let groups = FD | REG | SOCKET | NAMED | OPEN | TERMIOS;
            plain("GOPEN", Kind::Gopen, "<filename>", groups)
        }
        "PIPE" | "ECHO" | "FIFO" => Type {
            least: 0,
            ..plain("PIPE", Kind::Pipe, "<filename>", FD | NAMED | OPEN)
        },
        "SOCKETPAIR" => plain("SOCKETPAIR", Kind::Pair, "", FD | SOCKET),
        "EXEC" => plain("EXEC", Kind::Exec, "<command-line>", PROGRAM),
        "SYSTEM" => plain("SYSTEM", Kind::System, "<shell-command>", PROGRAM),
        "SHELL" => plain("SHELL", Kind::Shell, "<shell-command>", PROGRAM | SHELL),
        "PTY" => plain("PTY", Kind::Pty, "", FD | NAMED | TERMIOS | PTY),
        "ACCEPT-FD" | "ACCEPT" => any(
            "ACCEPT-FD",
            Kind::AcceptFd,
            "<fdnum>",
            CHILD | RETRY | RANGE | ANY_IP,
        ),
        "INTERFACE" | "IF" => any("INTERFACE", Kind::Interface, "<interface>", INTERFACE),
        "TUN" => Type {
            least: 0,
            ..plain("TUN", Kind::Tunnel, "<ip-addr>/<bits>", FD | OPEN | INTERFACE)
        },
        "POSIXMQ" | "POSIXMQ-BIDIRECTIONAL" => {
            plain("POSIXMQ", Kind::Queue, "<mqname>", FD | NAMED | RETRY | QUEUE)
        }
        "POSIXMQ-READ" => {
            plain("POSIXMQ-READ", Kind::QueueRead, "<mqname>", FD | NAMED | RETRY | QUEUE)
        }
        "POSIXMQ-RECV" | "POSIXMQ-RECEIVE" => plain(
            "POSIXMQ-RECEIVE",
            Kind::QueueReceive,
            "<mqname>",
            FD | NAMED | CHILD | RETRY | QUEUE,
        ),
        "POSIXMQ-SEND" | "POSIXMQ-WRITE" => plain(
            "POSIXMQ-SEND",
            Kind::QueueSend,
            "<mqname>",
            FD | NAMED | CHILD | RETRY | QUEUE,
        ),
        "SOCKET-CONNECT" => any(
            "SOCKET-CONNECT",
            Kind::AnyConnect,
            "<domain>:<protocol>:<remote-address>",
            CHILD | RETRY,
        ),
        "SOCKET-LISTEN" => any(
            "SOCKET-LISTEN",
            Kind::AnyListen,
            "<domain>:<protocol>:<local-address>",
            LISTEN | CHILD | RETRY | RANGE,
        ),
        "SOCKET-SENDTO" => any("SOCKET-SENDTO", Kind::AnySend, REMOTE, 0),
        "SOCKET-DATAGRAM" => any("SOCKET-DATAGRAM", Kind::AnyExchange, REMOTE, RANGE),
        "SOCKET-RECV" => any("SOCKET-RECV", Kind::AnyReceive, LOCAL, RANGE),
        "SOCKET-RECVFROM" => {
            any("SOCKET-RECVFROM", Kind::AnyReceiveFrom, LOCAL, CHILD | RANGE)
        }
        "VSOCK" | "VSOCK-CONNECT" => {
            any("VSOCK-CONNECT", Kind::VsockConnect, "<cid>:<port>", CHILD | RETRY)
        }
        "VSOCK-LISTEN" | "VSOCK-L" => {
            any("VSOCK-LISTEN", Kind::VsockListen, "<port>", LISTEN | CHILD | RETRY)
        }
        "SOCKS" | "SOCKS4" => far(
            "SOCKS4",
            Kind::Socks4,
            "<socks-server>:<host>:<port>",
            SOCKS,
            3,
            3,
        ),
        "SOCKS4A" => far(
            "SOCKS4A",
            Kind::Socks4a,
            "<socks-server>:<host>:<port>",
            SOCKS,
            3,
            3,
        ),
        "SOCKS5" | "SOCKS5-CONNECT" => far(
            "SOCKS5-CONNECT",
            Kind::Socks5,
            "<socks-server>[:<socks-port>]:<target-host>:<target-port>",
            SOCKS,
            3,
            4,
        ),
        "SOCKS5-LISTEN" | "SOCKS5-BIND" => far(
            "SOCKS5-LISTEN",
            Kind::Socks5Listen,
            "<socks-server>[:<socks-port>]:<listen-host>:<listen-port>",
            SOCKS,
            3,
            4,
        ),
        "OPENSSL" | "OPENSSL-CONNECT" | "SSL" => {
            far("OPENSSL", Kind::Secure, "<host>:<port>", OPENSSL, 2, 2)
        }
        "OPENSSL-LISTEN" | "SSL-LISTEN" | "SSL-L" | "OPENSSL-L" => {
            let groups = OPENSSL | LISTEN | RANGE;
            far("OPENSSL-LISTEN", Kind::SecureListen, "<port>", groups, 1, 1)
        }
        "OPENSSL-DTLS-CLIENT"
        | "OPENSSL-DTLS-CONNECT"
        | "DTLS"
        | "DTLS-C"
        | "DTLS-CLIENT"
        | "DTLS-CONNECT" => Type {
            least: 2,
            most: 2,
            ..plain(
                "OPENSSL-DTLS-CLIENT",
                Kind::Datagram,
                "<host>:<port>",
                NETWORK | UDP | CHILD | RETRY | OPENSSL,
            )
        },
        "OPENSSL-DTLS-SERVER"
        | "OPENSSL-DTLS-LISTEN"
        | "DTLS-L"
        | "DTLS-LISTEN"
        | "DTLS-SERVER" => plain(
            "OPENSSL-DTLS-SERVER",
            Kind::DatagramListen,
            "<port>",
            NETWORK | UDP | LISTEN | CHILD | RETRY | RANGE | OPENSSL,
        ),
        "PROXY" | "PROXY-CONNECT" => far(
            "PROXY",
            Kind::Proxy,
            "<proxy-server>:<host>:<port>",
            HTTP,
            3,
            3,
        ),
        _ => {
            let (hidden, tail) = match text.strip_prefix("ABSTRACT") {
                Some(tail) => (true, Some(tail)),
                None if text == "LOCAL" => (false, Some("-CONNECT")),
                None => (false, text.strip_prefix("UNIX")),
            };
            if let Some(tail) = tail {
                let base = FD | SOCKET | NAMED | RETRY;
                let (tail, kind, groups) = match tail {
                    "" | "-CLIENT" => ("CLIENT", Kind::UnixClient, base),
                    "-CONNECT" => ("CONNECT", Kind::UnixConnect, base),
                    "-LISTEN" | "-L" => ("LISTEN", Kind::UnixListen, base | LISTEN | CHILD),
                    "-SENDTO" | "-SEND" => ("SENDTO", Kind::UnixSend, base),
                    "-RECV" => ("RECV", Kind::UnixReceive, base),
                    "-RECVFROM" => ("RECVFROM", Kind::UnixReceiveFrom, base | CHILD),
                    _ => return None,
                };
                let name = format!("{}-{tail}", if hidden { "ABSTRACT" } else { "UNIX" });
                return Some(Type {
                    hidden,
                    ..plain(&name, kind, "<filename>", groups)
                });
            }
            let (label, transport, tail) = [
                ("UDPLITE", "UDPLITE", Transport::UdpLite),
                ("UDP", "UDP", Transport::Usual),
                ("TCP", "TCP", Transport::Usual),
                ("INET", "TCP", Transport::Usual),
                ("SCTP", "SCTP", Transport::Sctp),
                ("DCCP", "DCCP", Transport::Dccp),
                ("IP", "IP", Transport::Raw),
            ]
            .into_iter()
            .find_map(|(prefix, label, transport)| {
                Some((label, transport, text.strip_prefix(prefix)?))
            })?;
            let udp = matches!(label, "UDP" | "UDPLITE" | "IP");
            let (family, digit, tail) = if let Some(tail) = tail.strip_prefix('4') {
                (Some(Family::V4), "4", tail)
            } else if let Some(tail) = tail.strip_prefix('6') {
                (Some(Family::V6), "6", tail)
            } else {
                (None, "", tail)
            };
            let base = FD
                | SOCKET
                | match family {
                    Some(Family::V4) => IP4,
                    Some(_) => IP6,
                    None => IP4 | IP6,
                }
                | match (transport, udp) {
                    (Transport::Usual, true) => UDP,
                    (Transport::Usual, false) => TCP,
                    (Transport::UdpLite, _) => UDP | UDPLITE,
                    (Transport::Sctp, _) => SCTP,
                    (Transport::Dccp, _) => DCCP,
                    (Transport::Raw, _) => 0,
                };
            let raw = transport == Transport::Raw;
            let (tail, kind, groups) = match (tail, udp) {
                ("" | "-SENDTO" | "-SEND", _) if raw => ("-SENDTO", Kind::Send, base),
                ("-CONNECT" | "-LISTEN" | "-L", _) if raw => return None,
                ("" | "-CONNECT", false) => ("-CONNECT", Kind::Connect, base | CHILD | RETRY),
                ("-LISTEN" | "-L", false) => {
                    let groups = base | LISTEN | CHILD | RETRY | RANGE;
                    ("-LISTEN", Kind::Listen, groups)
                }
                ("" | "-CONNECT", true) => ("-CONNECT", Kind::UdpConnect, base),
                ("-LISTEN" | "-L", true) => {
                    ("-LISTEN", Kind::UdpListen, base | LISTEN | CHILD | RANGE)
                }
                ("-SENDTO" | "-SEND", true) => ("-SENDTO", Kind::Send, base),
                ("-DATAGRAM" | "-DGRAM", true) => ("-DATAGRAM", Kind::Exchange, base | RANGE),
                ("-RECV", true) => ("-RECV", Kind::Receive, base | RANGE),
                ("-RECVFROM", true) => ("-RECVFROM", Kind::ReceiveFrom, base | CHILD | RANGE),
                _ => return None,
            };
            let two = matches!(
                kind,
                Kind::Connect | Kind::UdpConnect | Kind::Send | Kind::Exchange
            );
            let least = if two { 2 } else { 1 };
            // The original's messages call a connection by the protocol.
            let shown = if tail == "-CONNECT" { "" } else { tail };
            let takes = match (two, raw) {
                (true, false) => "<host>:<port>",
                (true, true) => "<host>:<protocol>",
                (false, false) => "<port>",
                (false, true) => "<protocol>",
            };
            Type {
                family,
                transport,
                least,
                most: least,
                ..plain(&format!("{label}{digit}{shown}"), kind, takes, groups)
            }
        }
    })
}

/// Read one address, up to a doubled `!` or the end.
fn parse(input: &[u8]) -> Result<(Address, &[u8])> {
    let (first, mut rest) = word(input, b":,");
    let mut words = Vec::new();
    let kind = if !first.is_empty() && first.iter().all(u8::is_ascii_digit) {
        words.push(first.clone());
        named(b"FD")
    } else if first.contains(&b'/') {
        words.push(first.clone());
        named(b"GOPEN")
    } else {
        named(&first)
    }
    .ok_or_else(|| fail(format!("unknown device/address \"{}\"", show(&first))))?;
    while let Some(tail) = rest.strip_prefix(b":") {
        let (next, tail) = word(tail, b":,");
        words.push(next);
        rest = tail;
    }
    // A bare EXEC: names no command.
    if words.len() == 1 && words[0].is_empty() && kind.takes.is_empty() {
        words.clear();
    }
    if !(kind.least..=kind.most).contains(&words.len()) {
        let wanted = if kind.least == kind.most {
            kind.least.to_string()
        } else {
            format!("{} or {}", kind.least, kind.most)
        };
        let takes = if kind.takes.is_empty() { "" } else { ":" };
        return Err(fail(format!(
            "{}: wrong number of parameters ({} instead of {wanted}): usage: {}{takes}{}",
            kind.name,
            words.len(),
            kind.name,
            kind.takes
        )));
    }
    let mut options = Options::default();

    while let Some(tail) = rest.strip_prefix(b",") {
        let (name, tail) = word(tail, b"=,");
        rest = tail;
        let value = rest.strip_prefix(b"=").map(|tail| {
            let (value, tail) = word(tail, b",");
            rest = tail;
            value
        });
        if !name.is_empty() {
            options.add(&name, value, kind.groups)?;
        }
    }
    if !rest.is_empty() && !rest.starts_with(b"!!") {
        return Err(fail(format!(
            "unexpected end of address \"{}\"",
            show(input)
        )));
    }
    if options.number("max-children").is_some() && !options.on("fork") {
        return Err(fail("option max-children not allowed without option fork"));
    }
    let address = Address {
        name: kind.name,
        kind: kind.kind,
        family: kind.family,
        transport: kind.transport,
        hidden: kind.hidden,
        words,
        options,
    };
    Ok((address, rest))
}

/// Which way the data of one address goes.
#[derive(Clone, Copy)]
pub(super) struct Use {
    pub reading: bool,
    pub writing: bool,
}

/// The program of ADDRESS if it takes the place of socat, which only the
/// second address can ask for.
pub(super) fn replacement(input: &[u8]) -> Result<Option<Address>> {
    let (address, _) = parse(input)?;
    Ok(Some(address).filter(|a| a.options.on("nofork")))
}

/// Open an address, or the two of a dual address, the first of which is read
/// and the second written.
pub(super) fn open(ctx: &mut Context, input: &[u8], way: Use) -> Result<End> {
    let (first, rest) = parse(input)?;
    let Some(rest) = rest.strip_prefix(b"!!") else {
        return one(ctx, &first, way);
    };
    let (second, rest) = parse(rest)?;
    if !rest.is_empty() {
        return Err(fail(format!(
            "unexpected end of address \"{}\"",
            show(input)
        )));
    }
    if !(way.reading && way.writing) {
        ctx.log.say(Warning, "unidirectional open of dual address");
    }
    let mut end = End::default();
    if way.reading {
        let only = Use {
            reading: true,
            writing: false,
        };
        end = one(ctx, &first, only)?;
    }
    if way.writing {
        let only = Use {
            reading: false,
            writing: true,
        };
        end.join(one(ctx, &second, only)?);
    }
    Ok(end)
}

fn one(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    if o.on("nofork") {
        return Err(fail("option nofork is not allowed here"));
    }
    for (name, wait) in [("lockfile", false), ("waitlock", true)] {
        if let Some(file) = o.text(name) {
            ctx.lock(path(file), wait)?;
        }
    }
    // Both hold only while this address opens.
    let mask = o.number("umask").map(|n| bu_sys::replace_umask(n as u32));
    let home = match o.text("chdir") {
        Some(dir) => {
            let old = std::env::current_dir()?;
            change_directory(dir)?;
            Some(old)
        }
        None => None,
    };
    let result = opened(ctx, a, way);
    if let Some(mask) = mask {
        bu_sys::replace_umask(mask);
    }
    if let Some(old) = home {
        std::env::set_current_dir(old)?;
    }
    let mut end = result?;
    if !matches!(a.kind, Kind::Exec | Kind::System | Kind::Shell) {
        program::take_identity(o)?;
        if o.on("setsid") {
            bu_sys::process::setsid()?;
        }
    }
    end.apply(o)?;
    Ok(end)
}

pub(super) fn change_directory(dir: &[u8]) -> Result<()> {
    std::env::set_current_dir(path(dir))
        .map_err(|e| fail(format!("chdir(\"{}\"): {}", show(dir), bu_inet::reason(&e))))
}

fn opened(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    match a.kind {
        Kind::Stdio | Kind::Stdin | Kind::Stdout | Kind::Stderr | Kind::Fd => standard(ctx, a, way),
        Kind::Readline => readline::open(ctx, o, way),
        Kind::Open | Kind::Create | Kind::Gopen => named_file(ctx, a, way),
        Kind::Pipe => pipe(ctx, a, way),
        Kind::Pair => {
            ctx.log
                .say(Notice, "writing to and reading from unnamed socketpair");
            let (one, two) = UnixStream::pair()?;
            itself(one.into(), two.into(), Shut::Down, way)
        }
        Kind::Pty => terminal::open(ctx, o, way),
        Kind::Exec | Kind::System | Kind::Shell => program::open(ctx, a, way),
        Kind::Connect
        | Kind::Listen
        | Kind::Socks4
        | Kind::Socks4a
        | Kind::Socks5
        | Kind::Socks5Listen
        | Kind::Proxy
        | Kind::Secure
        | Kind::SecureListen
        | Kind::Datagram => socket::stream(ctx, a, way),
        Kind::DatagramListen
        | Kind::UdpConnect
        | Kind::UdpListen
        | Kind::Send
        | Kind::Exchange
        | Kind::Receive
        | Kind::ReceiveFrom => socket::datagram(ctx, a, way),
        Kind::AcceptFd
        | Kind::AnyConnect
        | Kind::AnyListen
        | Kind::VsockConnect
        | Kind::VsockListen => any::stream(ctx, a, way),
        Kind::AnySend | Kind::AnyExchange | Kind::AnyReceive | Kind::AnyReceiveFrom => {
            any::datagram(ctx, a, way)
        }
        Kind::Interface => any::interface(ctx, a, way),
        Kind::Tunnel => any::tunnel(ctx, a, way),
        Kind::Queue | Kind::QueueRead | Kind::QueueReceive | Kind::QueueSend => {
            queue::open(ctx, a, way)
        }
        Kind::UnixConnect
        | Kind::UnixListen
        | Kind::UnixClient
        | Kind::UnixSend
        | Kind::UnixReceive
        | Kind::UnixReceiveFrom => socket::local(ctx, a, way),
    }
}

fn standard(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let (input, output) = match a.kind {
        Kind::Stdio => (0, 1),
        Kind::Stdin => (0, 0),
        Kind::Stdout => (1, 1),
        Kind::Stderr => (2, 2),
        _ => {
            let n = integer(&a.words[0]).and_then(|n| i32::try_from(n).ok());
            let n = n.ok_or_else(|| {
                fail(format!("invalid file descriptor \"{}\"", show(&a.words[0])))
            })?;
            (n, n)
        }
    };
    ctx.log.say(
        Notice,
        match (a.kind, way.reading, way.writing) {
            (Kind::Stdio, true, true) => "reading from and writing to stdio".to_owned(),
            (_, true, true) => format!("using file descriptor {input} for reading and writing"),
            (Kind::Stdio | Kind::Stdin, true, _) => "using stdin for reading".to_owned(),
            (Kind::Stdio | Kind::Stdout, _, true) => "using stdout for writing".to_owned(),
            (_, true, _) => format!("using file descriptor {input} for reading"),
            _ => format!("using file descriptor {output} for writing"),
        },
    );
    let only = match a.kind {
        Kind::Stdin if way.writing => Some("read-only"),
        Kind::Stdout | Kind::Stderr if way.reading => Some("write-only"),
        _ => None,
    };
    if let Some(only) = only {
        ctx.log.say(
            Warning,
            format!("address is opened in read-write mode but only supports {only}"),
        );
    }
    let get = |n: i32| {
        bu_sys::shell::duplicate_number(n)
            .map(File::from)
            .map_err(|e| fail(format!("file descriptor {n}: {}", bu_inet::reason(&e))))
    };
    let socket = |f: &File| f.metadata().is_ok_and(|m| m.file_type().is_socket());
    let mut end = End::default();
    if way.reading {
        end.reader = Some(Reader::new(Way::Stream(get(input)?)));
    }
    if way.writing {
        let file = get(output)?;
        let shut = if socket(&file) {
            Shut::Down
        } else if way.reading && input == output {
            Shut::Nothing
        } else {
            Shut::Close(Some(output))
        };
        end.writer = Some(Writer::new(Way::Stream(file), shut));
    }
    Ok(end)
}

/// The octal flags and mode that a failed open(2) shows, as Linux numbers
/// them.
fn open_error(name: &[u8], flags: u32, e: io::Error) -> Failure {
    fail(format!(
        "open(\"{}\", 0{flags:o}, 0666): {}",
        show(name),
        bu_inet::reason(&e)
    ))
}

/// Open a FIFO or a device, which can wait for its other end.
fn open_special(ctx: &mut Context, file: &Path, how: &OpenOptions) -> Result<io::Result<File>> {
    let (file, how) = (file.to_owned(), how.clone());
    let opened = waited(move || how.open(file));
    ctx.check()?;
    Ok(opened)
}

fn named_file(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    let name = &a.words[0];
    let file = path(name);
    let create = a.kind == Kind::Create;
    let (read, write) = if o.on("rdonly") {
        (true, false)
    } else if o.on("wronly") || create {
        (false, true)
    } else if o.on("rdwr") {
        (true, true)
    } else {
        (way.reading, way.writing)
    };
    if way.reading && !read {
        // The original empties the file and then finds out.
        return Err(fail(format!(
            "{}:{}: a file that is only written cannot be read",
            a.name,
            show(name)
        )));
    }
    if o.on("unlink") || o.on("unlink-early") {
        remove_early(file)?;
    }
    let kind = file.metadata().ok().map(|m| m.file_type());
    if a.kind == Kind::Gopen && kind.is_some_and(|k| k.is_socket()) {
        return socket::local_client(ctx, a, way);
    }
    // GOPEN adds to a file that is there and creates one that is not.
    let creat = o.on("creat") || create || a.kind == Kind::Gopen && write && !o.unset("creat");
    let append = match o.number("append") {
        Some(n) => n != 0,
        None => a.kind == Kind::Gopen && write && kind.is_some_and(|k| k.is_file()),
    };
    let truncate = o.on("trunc") || create;
    let mut how = OpenOptions::new();
    how.read(read).write(write);
    let mut flags = match (read, write) {
        (true, true) => 2,
        (_, true) => 1,
        _ => 0,
    };
    if write && creat {
        if o.on("excl") {
            how.create_new(true);
            flags |= 0o200;
        } else {
            how.create(true);
        }
        flags |= 0o100;
        // Never open to more people than the mode asks for.
        how.mode(o.number("mode").map_or(0o666, |m| m as u32 & 0o666));
    }
    if write && append {
        how.append(true);
        flags |= 0o2000;
    }
    if truncate {
        flags |= 0o1000;
    }
    how.custom_flags(bu_sys::terminal::O_NOCTTY as i32);
    let special = kind.is_some_and(|k| k.is_fifo() || k.is_char_device());
    let opened = if special {
        open_special(ctx, file, &how)?
    } else {
        how.open(file)
    }
    .map_err(|e| open_error(name, flags, e))?;
    let meta = opened.metadata()?;
    if truncate && write && meta.is_file() {
        opened.set_len(0)?;
    }
    let what = meta.file_type();
    let what = if what.is_char_device() {
        "character device"
    } else if what.is_block_device() {
        "block device"
    } else if what.is_fifo() {
        "FIFO"
    } else if what.is_dir() {
        "directory"
    } else {
        "regular file"
    };
    let uses = match (way.reading, way.writing) {
        (true, true) => "reading and writing",
        (true, false) => "reading",
        _ => "writing",
    };
    ctx.log.say(
        Notice,
        format!("opening {what} \"{}\" for {uses}", show(name)),
    );
    own(&opened, o)?;
    if o.on("unlink-close") {
        ctx.cleanups.push(Cleanup::new(file)?);
    }
    for option in o.order() {
        let mut handle = &opened;
        let to = o.number(option).unwrap_or(0);
        match option {
            "ftruncate" => opened.set_len(to as u64)?,
            "seek" => drop(handle.seek(SeekFrom::Start(to as u64))?),
            "seek-cur" => drop(handle.seek(SeekFrom::Current(to))?),
            "seek-end" => drop(handle.seek(SeekFrom::End(to))?),
            _ => {}
        }
    }
    terminal::modes(opened.as_fd(), o)?;
    let shut = if way.reading && way.writing {
        Shut::Nothing
    } else {
        Shut::Close(None)
    };
    let mut end = End::default();
    if way.writing {
        end.writer = Some(Writer::new(Way::Stream(opened.try_clone()?), shut));
    }
    if way.reading {
        end.reader = Some(Reader::new(Way::Stream(opened)));
    }
    Ok(end)
}

/// An endpoint whose output comes back as its input. A half that is not used
/// stays open, for without it a write would fail and a read would end.
fn itself(input: OwnedFd, output: OwnedFd, shut: Shut, way: Use) -> Result<End> {
    let spare = match (way.reading, way.writing) {
        (true, false) => Some(output.try_clone()?),
        (false, true) => Some(input.try_clone()?),
        _ => None,
    };
    let mut end = End::halves(input, output, shut, way);
    end.keep.extend(spare.map(File::from));
    Ok(end)
}

fn pipe(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let Some(name) = a.words.first() else {
        ctx.log
            .say(Notice, "writing to and reading from unnamed pipe");
        let (reader, writer) = io::pipe()?;
        return itself(reader.into(), writer.into(), Shut::Close(None), way);
    };
    let o = &a.options;
    let file = path(name);
    if o.on("unlink") || o.on("unlink-early") {
        remove_early(file)?;
    }
    if file.symlink_metadata().is_err() {
        let mode = o.number("mode").map_or(0o666, |m| m as u32);
        bu_sys::make_node(file, bu_sys::S_IFIFO | mode, 0).map_err(|e| {
            fail(format!(
                "mkfifo(\"{}\", {mode:o}): {}",
                show(name),
                bu_inet::reason(&e)
            ))
        })?;
        if !o.unset("unlink-close") && o.number("unlink-close") != Some(0) {
            ctx.cleanups.push(Cleanup::new(file)?);
        }
        if o.number("mode").is_some() {
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode))?;
        }
        let path_owner = File::options().read(true).write(true).open(file)?;
        own(&path_owner, o)?;
    }
    ctx.log.say(
        Notice,
        format!("opening FIFO \"{}\" for reading and writing", show(name)),
    );
    let mut get = |read: bool, write: bool| {
        let mut how = OpenOptions::new();
        how.read(read)
            .write(write)
            .custom_flags(bu_sys::terminal::O_NOCTTY as i32);
        let opened = open_special(ctx, file, &how)?
            .map_err(|e| open_error(name, if read && write { 2 } else { u32::from(write) }, e))?;
        let kind = opened.metadata()?.file_type();
        if write && (kind.is_file() || kind.is_block_device()) {
            // The original writes over what is there.
            return Err(fail(format!("PIPE:{}: not a named pipe", show(name))));
        }
        Ok(opened)
    };
    let mut end = End::default();
    if way.reading && way.writing {
        let both = get(true, true)?;
        end.writer = Some(Writer::new(Way::Stream(both.try_clone()?), Shut::Nothing));
        end.reader = Some(Reader::new(Way::Stream(both)));
    } else if way.reading {
        end.reader = Some(Reader::new(Way::Stream(get(true, false)?)));
    } else {
        end.writer = Some(Writer::new(
            Way::Stream(get(false, true)?),
            Shut::Close(None),
        ));
    }
    Ok(end)
}

/// Remove what is at the place of a new entry, for unlink-early.
pub(super) fn remove_early(file: &Path) -> Result<()> {
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(fail(format!(
            "unlink(\"{}\"): {}",
            show(file.as_os_str().as_bytes()),
            bu_inet::reason(&e)
        ))),
        _ => Ok(()),
    }
}

/// The owner, the group, and the mode of an open file or an entry.
pub(super) fn own(file: &File, o: &Options) -> Result<()> {
    let (user, group) = owners(o)?;
    if user.is_some() || group.is_some() {
        fchown(file, user, group)?;
    }
    if let Some(mode) = o.number("mode") {
        file.set_permissions(std::fs::Permissions::from_mode(mode as u32))?;
    }
    Ok(())
}
pub(super) fn owners(o: &Options) -> Result<(Option<u32>, Option<u32>)> {
    let user = o.text("user").map(program::user_id).transpose()?;
    let group = o.text("group").map(program::group_id).transpose()?;
    Ok((user, group))
}

impl End {
    /// Set what an option changes about the data and the end of it.
    fn apply(&mut self, o: &Options) -> Result<()> {
        if let Some(r) = &mut self.reader {
            r.apply(o)?;
        }
        if let Some(w) = &mut self.writer {
            w.apply(o);
        }
        Ok(())
    }
}

/// A datagram socket as an endpoint.
pub(super) fn packets(
    socket: Datagram,
    to: Option<Peer>,
    from: Filter,
    first: Option<Vec<u8>>,
    way: Use,
) -> End {
    let once = first.is_some();
    let socket = Rc::new(socket);
    let mut end = End::default();
    if way.reading {
        let mut reader = Reader::new(Way::Packets {
            socket: socket.clone(),
            to: None,
            from,
        });
        reader.first = first;
        reader.once = once;
        end.reader = Some(reader);
    }
    if way.writing {
        end.writer = Some(Writer::new(
            Way::Packets {
                socket,
                to,
                from: Filter::Any,
            },
            Shut::Nothing,
        ));
    }
    end
}
