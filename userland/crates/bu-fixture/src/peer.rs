//! The scripted peers of the network client suites, one per case. The parent
//! binds before launching the client. Replies stay on loopback. The ports lie below
//! those that Linux and macOS take for outgoing connections.
mod advisory;
mod broker;
mod clients;
mod directory;
mod download;
mod early;
mod mail;
mod mailbox;
mod media;
mod modules;
pub mod names;
#[path = "../../../ntpd/suite/peer.rs"]
mod ntp;
mod quic;
mod share;
mod site;
mod ssh;
#[path = "../../../rdate/suite/peer.rs"]
mod clock;
mod socket;
mod submission;
mod web;
use crate::acme::Authority;
use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener, TcpStream, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
const TIME: Duration = Duration::from_secs(4);
/// A port with no listener, for refused-connection cases.
const CLOSED: u16 = 29380;
/// The FTP server of the cases of curl, wget, and ftp, with its data port after it.
const FILES: u16 = 29435;
/// The same over IPv6.
const SIX: u16 = 29493;
/// The same with TLS once a client asks for it, and with TLS from the start.
const COVERED: u16 = 29437;
const SECURE: u16 = 29445;
/// The DNS server of most of dig's, host's, and nslookup's cases.
const NAMES: u16 = 29461;
/// The UDP time server of rdate's cases.
const CLOCK: u16 = 29491;
/// The server with HTTP/3 of curl's cases, which has no TCP.
const DATAGRAMS: u16 = 29482;
/// curl's cases of SFTP and scp.
const SESSIONS: u16 = 29487;
/// The authority of waxseal's cases, and the port where it looks for the answers.
const AUTHORITY: u16 = 29494;
const ANSWERS: u16 = 29495;
/// Where it looks for the records of names.
const RECORDS: u16 = 29496;
fn check(ok: bool) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other("loopback exchange mismatch"))
    }
}
pub fn port(program: &str, id: &str) -> Option<u16> {
    Some(match (program, id) {
        ("dig", "mx") => 29351,
        ("dig", "reverse") => 29352,
        ("dig", "trace") => 29385,
        ("dig", "server-name") => return None,
        ("dig", _) => NAMES,
        ("host", "mail") => 29353,
        ("nslookup", "mail") => 29354,
        ("host", "bad-type" | "plus-name" | "bad-class" | "two-families" | "no-name")
        | ("host", "bad-name" | "late-option" | "ipv6-only")
        | ("nslookup", "server-name" | "bad-name" | "not-commands" | "empty") => return None,
        ("host" | "nslookup", id) if id.starts_with("closed") => CLOSED,
        ("host" | "nslookup", _) => NAMES,
        ("nc", "stream") => 29355,
        ("nc", "datagram") => 29356,
        ("rdate", "clock" | "silent") => 29357,
        ("rdate", id) if id.starts_with("datagram") || id.starts_with("sntp") => CLOCK,
        ("tftp", "download") => 29358,
        ("tftp", "upload") => 29359,
        ("telnet", "escape" | "startup" | "prompt-connected") => 29360,
        ("telnet", "options") => 29488,
        ("ss", "bound" | "all" | "state") => 29361,
        // A bound socket gives fuser and lsof a holder in each of the three runners:
        // the peer driver in the reference container, breplay, and Breenix's btest.
        ("fuser", "closed-stdout") => 29431,
        ("lsof", "bound") => 29432,
        ("ftp", "files") => 29363,
        ("ftp", "verbose") => 29364,
        ("ftp", "prompt") => 29365,
        ("ftp", "remove" | "remove-verbose") => 29451,
        ("ftp", id) if id.starts_with("six") => SIX,
        ("ftp", "bad-option" | "alone") => return None,
        ("ftp", _) => FILES,
        ("tftp", "missing") => 29452,
        ("telnet", "end-of-input") => 29453,
        ("telnet", "hangup") => 29454,
        ("sendmail", "headers") => 29366,
        ("sendmail", "keep" | "envelope") => 29367,
        ("sendmail", "stop") => 29368,
        ("sendmail", "cron" | "cron-quiet") => 29455,
        ("ntpd", "clock" | "panic" | "ignored" | "minsane" | "foreground" | "options") => 29369,
        ("wget", "chunk") => 29401,
        ("wget", "spider") => 29402,
        ("wget", "resume") => 29403,
        ("wget", "mirror") => 29404,
        ("wget", "secure") => 29405,
        ("wget", "fresh") => 29406,
        ("wget", "binary") => 29407,
        // 29408 carries the data of the FTP download.
        ("wget", "digest") => 29409,
        ("wget", "retry") => 29410,
        ("wget", "cve-2010-2252-redirect-name") => 29421,
        ("wget", "cve-2004-1487-redirect-parent") => 29422,
        ("wget", "cve-2017-13089-redirect-chunk") => 29423,
        ("wget", "cve-2017-13090-negative-chunk") => 29424,
        ("wget", "cve-2021-31879-redirect-login") => 29425,
        ("wget", "cve-2016-4971-redirect-ftp") => 29426,
        ("wget", "cve-2004-1488-header-escape") => 29427,
        ("wget", "cve-2025-60876-target-bytes") => 29428,
        ("wget", "cve-2024-38428-login-semicolon") => 29429,
        ("wget", "cve-2024-10524-short-form") => 29430,
        ("curl", "chunk") => 29401,
        ("curl", "head") => 29402,
        ("curl", "secure") => 29405,
        ("curl", "digest") => 29409,
        ("curl", "post") => 29411,
        ("curl", "redirect" | "netrc") => 29412,
        ("whois", "lookup") => 29413,
        ("whois", "local") => 29415,
        ("whois", "words" | "long" | "notice" | "verbose" | "letters") => 29456,
        ("curl", "fail" | "fail-shown") => 29414,
        ("curl", "found") => 29401,
        ("curl", "authority") => 29405,
        ("curl", "names") => 29418,
        ("wget", "authority") => 29405,
        ("wget", "recursive") => 29404,
        ("wget", "spider-found") => 29386,
        ("nc", "zero") => 29387,
        // The option cases of curl and wget share one small site each.
        (
            "curl",
            "form" | "query" | "data" | "json" | "upload" | "logins" | "limits" | "any-login"
            | "bearer" | "error-body" | "headers" | "part" | "rest" | "config" | "startup" | "jar"
            | "jar-sent" | "proxy" | "connect-to" | "trusted" | "since" | "retry" | "into"
            | "literal",
        ) => 29416,
        (
            "wget",
            "http-login" | "early-login" | "post-data" | "post-file" | "put-file" | "patch-data"
            | "quota" | "level" | "accept" | "reject" | "include" | "span" | "offline"
            | "offline-site" | "keep" | "given-name" | "last-name" | "log" | "retry-busy" | "slow"
            | "cookies" | "cookies-sent" | "packed" | "cut-rest" | "cut-whole",
        ) => 29417,
        // These name how a request reached the server. The second port has no
        // TLS after 1.2.
        (
            "curl",
            "kept" | "kept-redirect" | "kept-lost" | "kept-lost-post" | "kept-last" | "kept-extra"
            | "kept-extra-tls" | "http2-lost" | "http2-refused" | "http2-cut" | "resolve-any"
            | "http2" | "http2-post" | "http2-kept" | "http2-head" | "http2-prior"
            | "http2-upgrade" | "http1" | "no-alpn" | "alpn" | "tls-new" | "tls-most"
            | "certificate" | "certificate-key" | "certificate-der" | "certificate-absent"
            | "socks4" | "socks4a" | "socks5" | "socks5-name" | "socks5-login" | "socks5-basic"
            | "socks-scheme" | "socks-tls" | "preproxy" | "tunnel" | "tunnel-tls" | "addresses"
            | "field-order",
        ) => 29433,
        ("curl", "tls-older" | "tls-least" | "certificate-older" | "tls-too-old" | "tls-login") => {
            29434
        }
        (
            "wget",
            "kept" | "kept-redirect" | "kept-lost" | "kept-lost-once" | "kept-lost-tries"
            | "kept-extra" | "kept-extra-tls" | "not-kept" | "kept-post" | "tls-new"
            | "certificate" | "certificate-key" | "certificate-der" | "family" | "family-other",
        ) => 29433,
        ("wget", "tls-older" | "certificate-older" | "tls-too-old") => 29434,
        // This one lets clients take up their sessions, and send ahead of the
        // handshake.
        ("curl", "web-status-again") => 29439,
        ("curl", id) if id.starts_with("web-ahead") => 29439,
        // Here they can send more than one record ahead.
        ("curl", id) if id.starts_with("web-room") => 29440,
        // The first word of these names the server.
        ("curl", id) if id.starts_with("site-") => 29416,
        ("wget", id) if id.starts_with("site-") => 29417,
        // This one has TLS 1.2 without the extensions that make it safer.
        ("wget", id) if id.starts_with("web-bare") => 29441,
        // These have nothing newer than TLS 1.1 and 1.0.
        ("curl" | "wget", id) if id.starts_with("web-weak-later") => 29442,
        ("curl" | "wget", id) if id.starts_with("web-weak-") => 29443,
        ("curl" | "wget", id) if id.starts_with("web-") => 29433,
        ("curl" | "wget", id) if id.starts_with("ftp-over-") => COVERED,
        ("curl" | "wget", id) if id.starts_with("ftp-implicit-") => SECURE,
        ("curl" | "wget", id) if id.starts_with("ftp-") => FILES,
        ("curl", "authorities" | "authority-variable" | "authority-second" | "authority-wins")
        | ("wget", "authorities") => 29405,
        // start() binds no socket for CLOSED, so these cases see a refusal.
        ("curl", id) if id.starts_with("smtp-") => 29470,
        ("curl", id) if id.starts_with("smtps-") => 29471,
        ("curl", id) if id.starts_with("imap-") => 29472,
        ("curl", id) if id.starts_with("imaps-") => 29473,
        ("curl", id) if id.starts_with("pop3-") => 29474,
        ("curl", id) if id.starts_with("pop3s-") => 29475,
        ("curl", id) if id.starts_with("ws-") => 29476,
        ("curl", id) if id.starts_with("wss-") => 29477,
        ("curl", id) if id.starts_with("dict-") => 29478,
        ("curl", id) if id.starts_with("gopher-") => 29479,
        ("curl", id) if id.starts_with("gophers-") => 29480,
        ("curl", id) if id.starts_with("telnet-") => 29481,
        ("curl", id) if id.starts_with("mqtt-") => 29483,
        ("curl", id) if id.starts_with("rtsp-") => 29484,
        ("curl", id) if id.starts_with("ldap-") => 29485,
        ("curl", id) if id.starts_with("ldaps-") => 29486,
        ("curl", id) if id.starts_with("rtmp-") => 29492,
        ("curl", id) if id.starts_with("smb-") => 29489,
        ("curl", id) if id.starts_with("smbs-") => 29490,
        ("curl", id) if id.starts_with("h3-") => DATAGRAMS,
        ("curl", id) if id.starts_with("sftp-") || id.starts_with("scp-") => SESSIONS,
        ("curl" | "wget", id) if id.starts_with("refused-") => CLOSED,
        ("waxseal", id) if id.starts_with("acme-") => AUTHORITY,
        ("waxseal", "refused-server") => CLOSED,
        ("whois" | "telnet" | "rdate", "refused") => CLOSED,
        ("rdate", id) if id.starts_with("refused-") => CLOSED,
        ("rsync", "daemon-socket" | "daemon-sockopts") => modules::DAEMON,
        ("rsync", "daemon-socket-six") => modules::SIX,
        ("rsync", "daemon-proxy") => modules::PROXY,
        ("rsync", "daemon-proxy-login") => modules::LOGIN,
        ("rsync", "daemon-proxy-refused") => modules::REFUSES,
        _ => return None,
    })
}
pub struct Peer {
    worker: Option<JoinHandle<io::Result<()>>>,
    /// The realm beside a web server.
    realm: Option<JoinHandle<io::Result<()>>>,
    listener: Option<TcpListener>,
    bound: Option<UdpSocket>,
    /// Tells a worker without a listener that the case is over.
    over: Arc<AtomicBool>,
}
impl Peer {
    pub fn start(program: &str, id: &str) -> io::Result<Self> {
        let mut p = Self {
            worker: None,
            realm: None,
            listener: None,
            bound: None,
            over: Arc::default(),
        };
        let Some(port) = port(program, id).filter(|&p| p != CLOSED) else {
            return Ok(p);
        };
        let addr = (Ipv4Addr::LOCALHOST, port);
        let id = id.to_string();
        if program == "rsync" {
            let host = if port == modules::SIX { IpAddr::V6(Ipv6Addr::LOCALHOST) } else { addr.0.into() };
            let listener = TcpListener::bind((host, port))?;
            p.listener = Some(listener.try_clone()?);
            p.worker = Some(thread::spawn(move || {
                let stream = listener.accept()?.0;
                stream.set_read_timeout(Some(TIME))?;
                stream.set_write_timeout(Some(TIME))?;
                modules::serve(&stream, port)
            }));
            return Ok(p);
        }
        if program == "ftp" && matches!(port, FILES | SIX) {
            let host = match port {
                SIX => IpAddr::V6(Ipv6Addr::LOCALHOST),
                _ => Ipv4Addr::LOCALHOST.into(),
            };
            let listener = TcpListener::bind((host, port))?;
            let data = TcpListener::bind((host, port + 1))?;
            p.listener = Some(listener.try_clone()?);
            let over = p.over.clone();
            // One client can have two sessions at a time.
            p.worker = Some(thread::spawn(move || {
                let shared = crate::ftp::Shared::covered(data, crate::ftp::Cover::Never);
                thread::scope(|scope| loop {
                    let stream = listener.accept()?.0;
                    if over.load(Relaxed) {
                        return Ok(());
                    }
                    let shared = &shared;
                    scope.spawn(move || crate::ftp::session(stream, shared));
                })
            }));
            return Ok(p);
        }
        if matches!(port, FILES | COVERED | SECURE) {
            let cover = match port {
                COVERED => crate::ftp::Cover::Asked,
                SECURE => crate::ftp::Cover::Always,
                _ => crate::ftp::Cover::Never,
            };
            let listener = TcpListener::bind(addr)?;
            let data = TcpListener::bind((Ipv4Addr::LOCALHOST, port + 1))?;
            p.listener = Some(listener.try_clone()?);
            p.worker = Some(thread::spawn(move || {
                let mut shared = crate::ftp::Shared::covered(data, cover);
                if id.starts_with("ftp-way-") {
                    shared.front = listener.try_clone().ok();
                }
                use io::ErrorKind::{BrokenPipe, ConnectionReset, NotConnected, UnexpectedEof};
                let left = [BrokenPipe, ConnectionReset, NotConnected, UnexpectedEof];
                loop {
                    match crate::ftp::session(listener.accept()?.0, &shared) {
                        Ok(true) => {}
                        Ok(false) => return Ok(()),
                        // A client that has what it needs can leave at any time.
                        Err(e) if left.contains(&e.kind()) => {}
                        // A client that trusts no one says so.
                        Err(e) if bu_tls::Fault::of(&e).is_some() => {}
                        Err(e) => return Err(e),
                    }
                }
            }));
            return Ok(p);
        }
        if port == SESSIONS {
            let listener = TcpListener::bind(addr)?;
            p.listener = Some(listener.try_clone()?);
            p.worker = Some(thread::spawn(move || ssh::sessions(&listener, &id)));
            return Ok(p);
        }
        if port == AUTHORITY {
            let listener = TcpListener::bind(addr)?;
            p.listener = Some(listener.try_clone()?);
            let over = p.over.clone();
            p.worker = Some(thread::spawn(move || {
                let authority = Authority::new(port, Box::new(answer), Box::new(records));
                thread::scope(|scope| loop {
                    let stream = listener.accept()?.0;
                    if over.load(Relaxed) {
                        return Ok(());
                    }
                    let authority = &authority;
                    // A client can leave at any time.
                    scope.spawn(move || authority.serve(stream));
                })
            }));
            return Ok(p);
        }
        if port == DATAGRAMS {
            let socket = UdpSocket::bind(addr)?;
            let over = p.over.clone();
            p.worker = Some(thread::spawn(move || quic::serve(socket, &id, over)));
            return Ok(p);
        }
        if port == NAMES {
            let listener = TcpListener::bind(addr)?;
            p.listener = Some(listener.try_clone()?);
            let mut sockets = vec![UdpSocket::bind(addr)?];
            sockets.extend(UdpSocket::bind((Ipv6Addr::LOCALHOST, port)));
            p.worker = Some(thread::spawn(move || names::serve(listener, sockets)));
            return Ok(p);
        }
        if matches!(port, 29355 | 29357 | 29360 | 29363..=29368 | 29386 | 29387 | 29401..=29407 | 29409..=29418 | 29421..=29430 | 29433 | 29434 | 29439..=29443 | 29451 | 29453..=29456 | 29470..=29481 | 29483..=29486 | 29488..=29490 | 29492)
        {
            let listener = TcpListener::bind(addr)?;
            p.listener = Some(listener.try_clone()?);
            if id.contains("-kerberos") {
                // It has the port of the web servers, which is in the file of those cases.
                let addr = (Ipv4Addr::LOCALHOST, 29433);
                let (socket, over) = (UdpSocket::bind(addr)?, p.over.clone());
                let silent = id.ends_with("-silent");
                p.realm = Some(thread::spawn(move || web::realm(&socket, &over, silent)));
            }
            p.worker = Some(thread::spawn(move || {
                let (mut stream, source) = listener.accept()?;
                stream.set_read_timeout(Some(TIME))?;
                stream.set_write_timeout(Some(TIME))?;
                match port {
                    29415 => {
                        let mut query = [0; 11];
                        stream.read_exact(&mut query)?;
                        check(&query == b"-r object\r\n")?;
                        stream.write_all(b"key: local\r\n")
                    }
                    // It repeats the question, between lines with either end.
                    29456 => {
                        let mut query = Vec::new();
                        let mut reader = io::BufReader::new(&stream).take(200);
                        io::BufRead::read_until(&mut reader, b'\n', &mut query)?;
                        check(query.ends_with(b"\r\n"))?;
                        stream.write_all(b"asked: ")?;
                        stream.write_all(&query)?;
                        stream.write_all(
                            b"\nAccess to CCTLD WHOIS information is provided to assist persons in\r\n\
                            finding this.\r\n\r\nend",
                        )
                    }
                    29413 => {
                        let mut query = [0; 8];
                        stream.read_exact(&mut query)?;
                        check(&query == b"object\r\n")?;
                        stream.write_all(b"key: one\r\nkey: two\r\n")
                    }
                    29401..=29404 | 29406..=29407 | 29409 | 29411..=29412 | 29414 | 29418 => {
                        download::serve(stream, listener, port)
                    }
                    29421..=29430 => advisory::serve(stream, listener, port),
                    29416 | 29417 => site::serve(stream, listener, port),
                    29433 | 29434 | 29439..=29443 => web::serve(stream, listener, port),
                    29386 => clients::spider(stream, listener),
                    29387 => clients::probe(stream),
                    29405 => bu_tls::fixture::serve(stream),
                    29410 => bu_tls::fixture::serve_retry(stream, 32).map(drop),
                    29363..=29365 => submission::ftp(stream, port),
                    29451 => submission::ftp_remove(stream),
                    29470..=29481 | 29483..=29486 | 29489 | 29490 | 29492 => {
                        mail::serve(stream, &listener, &id)
                    }
                    29453 => clients::telnet_silent(stream),
                    29454 => clients::telnet_hangup(stream),
                    29488 => clients::telnet_options(stream),
                    29366..=29368 => submission::smtp(stream, port),
                    29455 => submission::smtp_refusal(stream, id == "cron"),
                    29355 => {
                        check(source.port() == 29362)?;
                        let mut bytes = [0; 3];
                        stream.read_exact(&mut bytes)?;
                        check(bytes == *b"hi\xff")?;
                        stream.write_all(b"ok\xff")
                    }
                    29357 => stream.write_all(&2208988800u32.to_be_bytes()),
                    _ => {
                        stream.write_all(b"\xff\xfb\x01welcome\r\n")?;
                        let mut data = Vec::new();
                        stream.take(1024).read_to_end(&mut data)?;
                        check(data.windows(3).any(|b| b == [255, 253, 1]))
                    }
                }
            }));
        } else {
            let socket = UdpSocket::bind(addr)?;
            if matches!(port, 29361 | 29431 | 29432) {
                p.bound = Some(socket)
            } else if port == 29385 {
                p.worker = Some(thread::spawn(move || clients::trace(socket)));
            } else {
                socket.set_read_timeout(Some(TIME))?;
                p.worker = Some(thread::spawn(move || datagram(socket, port, &id)));
            }
        }
        Ok(p)
    }
    /// The socket of a peer that only holds its port, for a runner that has to
    /// give it to another process.
    pub fn held(&self) -> Option<&UdpSocket> {
        self.bound.as_ref()
    }
    pub fn finish(mut self) -> io::Result<()> {
        self.join()
    }
    fn join(&mut self) -> io::Result<()> {
        self.over.store(true, Relaxed);
        if let Some(worker) = self.worker.take() {
            if let Some(listener) = self.listener.take() {
                // Wake accept if a client failed before connecting.
                if !worker.is_finished() {
                    let _ = std::net::TcpStream::connect(listener.local_addr()?);
                }
            }
            worker
                .join()
                .map_err(|_| io::Error::other("fixture panicked"))??;
        }
        if let Some(realm) = self.realm.take() {
            realm
                .join()
                .map_err(|_| io::Error::other("fixture panicked"))??;
        }
        Ok(())
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.join();
    }
}
/// What the program itself serves for a host while it proves that the host is its own.
fn answer(host: &str, path: &str) -> io::Result<Vec<u8>> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, ANSWERS))?;
    stream.set_read_timeout(Some(TIME))?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")?;
    let mut all = Vec::new();
    stream.read_to_end(&mut all)?;
    let end = all.windows(4).position(|part| part == b"\r\n\r\n");
    let end = end.ok_or(io::ErrorKind::InvalidData)?;
    check(all.split(|&b| b == b' ').nth(1) == Some(b"200"))?;
    Ok(all.split_off(end + 4))
}
/// The texts that the name server of the client has for a name.
fn records(name: &str) -> io::Result<Vec<String>> {
    const TXT: u16 = 16;
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    socket.set_read_timeout(Some(TIME))?;
    let query = bu_dns::query(1, name.as_bytes(), TXT, false, true).map_err(io::Error::other)?;
    socket.send_to(&query, (Ipv4Addr::LOCALHOST, RECORDS))?;
    let mut packet = [0; 4096];
    let size = socket.recv(&mut packet)?;
    let reply = bu_dns::wire::Message::read(&packet[..size]);
    // An answer, from the server of the name, without an error.
    check(reply.broken.is_none() && reply.flags & 0xfc0f == 0x8400)?;
    let texts = reply.sections[0].iter().filter(|own| own.ty == TXT);
    Ok(texts
        .map(|own| String::from_utf8_lossy(own.data.get(1..).unwrap_or_default()).into_owned())
        .collect())
}
fn datagram(s: UdpSocket, port: u16, id: &str) -> io::Result<()> {
    let mut packet = [0; 4096];
    let (n, client) = s.recv_from(&mut packet)?;
    let q = &packet[..n];
    if port == 29369 {
        return ntp::respond(&s, q, client);
    }
    if port == CLOCK {
        return clock::respond(&s, q, client, id);
    }
    if port == 29452 {
        return clients::tftp_missing(q, client);
    }
    if port == 29356 {
        check(q == b"hi\xff")?;
        s.send_to(b"ok\xff", client)?;
    } else if matches!(port, 29358 | 29359) {
        let put = port == 29359;
        check(
            q == if put {
                b"\0\x02data\0octet\0"
            } else {
                b"\0\x01data\0octet\0"
            },
        )?;
        let tid = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        tid.set_read_timeout(Some(TIME))?;
        let (reply, expected): (&[u8], &[u8]) = if put {
            (b"\0\x04\0\0", b"\0\x03\0\x01line\n")
        } else {
            (b"\0\x03\0\x01a\r\n\xff", b"\0\x04\0\x01")
        };
        tid.send_to(reply, client)?;
        let (n, from) = tid.recv_from(&mut packet)?;
        check(from == client && &packet[..n] == expected)?;
        if put {
            tid.send_to(b"\0\x04\0\x01", client)?;
        }
    } else {
        let mut end = 12;
        while let Some(&len) = q.get(end) {
            end += 1;
            if len == 0 {
                break;
            }
            end += len as usize
        }
        let ty = if port == 29352 { 12 } else { 15 };
        check(q.get(end..end + 4) == Some(&[0, ty, 0, 1]))?;
        let mut answer = q[..end + 4].to_vec();
        answer[2..12].copy_from_slice(&[0x85, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]);
        answer.extend([192, 12, 0, ty, 0, 1, 0, 0, 0, 60, 0]);
        if ty == 15 {
            answer.extend([3, 0, 5, 0])
        } else {
            answer.extend([1, 0])
        }
        s.send_to(&answer, client)?;
    }
    Ok(())
}
