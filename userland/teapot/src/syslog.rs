//! Logs that go to syslog, here or on another machine: the form of RFC 3164.
use crate::{conf::Level, listen::Address, log::cause, proxy::Url};
use bu_syslog::Message;
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    os::unix::net::UnixDatagram,
};

/// Where a log goes, and as what.
pub struct Remote {
    to: Address,
    facility: u8,
    severity: u8,
    tag: Vec<u8>,
    /// The name of this machine, or nothing where the log is to go without it.
    host: Vec<u8>,
    socket: Option<Socket>,
    /// Whether the last line was lost, and the log of errors has it.
    is_lost: bool,
}
enum Socket {
    Net(UdpSocket),
    Local(UnixDatagram),
}

const FACILITIES: [&str; 24] = [
    "kern", "user", "mail", "daemon", "auth", "intern", "lpr", "news", "uucp", "clock", "authpriv",
    "ftp", "ntp", "audit", "alert", "cron", "local0", "local1", "local2", "local3", "local4",
    "local5", "local6", "local7",
];
const SEVERITIES: [&str; 8] = [
    "emerg", "alert", "crit", "error", "warn", "notice", "info", "debug",
];
const PORT: u16 = 514;

impl Remote {
    /// Read what stands behind `syslog:`. HOST is the name of this machine.
    pub fn parse(word: &[u8], host: &[u8]) -> Result<Self, String> {
        let (mut to, mut facility, mut severity, mut tag) = (None, None, None, None);
        let mut has_host = true;
        for part in word.split(|byte| *byte == b',') {
            let shown = String::from_utf8_lossy(part);
            let once = |is_new: bool, name: &str| match is_new {
                true => Ok(()),
                false => Err(format!("duplicate syslog \"{name}\"")),
            };
            let place = |list: &[&str], what: &str, name: &[u8]| {
                let place = list.iter().position(|known| known.as_bytes() == name);
                let name = String::from_utf8_lossy(name);
                let place = place.ok_or_else(|| format!("unknown syslog {what} \"{name}\""));
                place.map(|place| place as u8)
            };
            if let Some(server) = part.strip_prefix(b"server=") {
                once(to.is_none(), "server")?;
                to = Some(address(server)?);
            } else if let Some(name) = part.strip_prefix(b"facility=") {
                once(facility.is_none(), "facility")?;
                facility = Some(place(&FACILITIES, "facility", name)?);
            } else if let Some(name) = part.strip_prefix(b"severity=") {
                once(severity.is_none(), "severity")?;
                severity = Some(place(&SEVERITIES, "severity", name)?);
            } else if let Some(name) = part.strip_prefix(b"tag=") {
                once(tag.is_none(), "tag")?;
                if name.len() > 32 {
                    return Err("syslog tag length exceeds 32".into());
                }
                if !name
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                {
                    let text = "syslog \"tag\" only allows alphanumeric characters and underscore";
                    return Err(text.into());
                }
                tag = Some(name.to_vec());
            } else if part == b"nohostname" {
                has_host = false;
            } else {
                return Err(format!("unknown syslog parameter \"{shown}\""));
            }
        }
        Ok(Self {
            to: to.ok_or("no syslog server specified")?,
            facility: facility.unwrap_or(23),
            severity: severity.unwrap_or(6),
            tag: tag.unwrap_or_else(|| crate::called().into()),
            host: if has_host { host.to_vec() } else { Vec::new() },
            socket: None,
            is_lost: false,
        })
    }
    /// Send a line. An error log has a level, which counts in place of the severity. The error is
    /// a message for the log of errors, which gets one for each time that the way is lost.
    pub fn send(
        &mut self,
        level: Option<Level>,
        stamp: &str,
        line: &[u8],
    ) -> Result<(), (Level, String)> {
        let severity = level.map_or(self.severity, |level| level as u8);
        let message = Message {
            pri: self.facility * 8 + severity,
            host: &self.host,
            stamp: stamp.as_bytes(),
            tag: &self.tag,
            pid: b"",
            modern: false,
        };
        let message = message.encode(line.strip_suffix(b"\n").unwrap_or(line));
        let mut result = self.pass(&message);
        // A daemon that began anew has another socket at the same place.
        if matches!(self.to, Address::Local(_)) && matches!(&result, Err(("send()", _, _))) {
            result = self.pass(&message);
        }
        let Err((call, level, error)) = result else {
            self.is_lost = false;
            return Ok(());
        };
        match std::mem::replace(&mut self.is_lost, true) {
            true => Ok(()),
            false => {
                let (cause, to) = (cause(&error), &self.to);
                let text = "while logging to syslog, server:";
                Err((level, format!("{call} failed ({cause}) {text} {to}")))
            }
        }
    }
    fn pass(&mut self, message: &[u8]) -> Result<(), (&'static str, Level, io::Error)> {
        let socket = match self.socket.take() {
            Some(socket) => socket,
            None => connect(&self.to).map_err(|error| ("connect()", Level::Alert, error))?,
        };
        let sent = match &socket {
            Socket::Net(socket) => socket.send(message),
            Socket::Local(socket) => socket.send(message),
        };
        match sent {
            Ok(_) => (),
            // Nobody waits for a log that takes no more now.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
            Err(error) => return Err(("send()", Level::Error, error)),
        }
        self.socket = Some(socket);
        Ok(())
    }
}
fn connect(to: &Address) -> io::Result<Socket> {
    Ok(match to {
        Address::Net(to) => {
            let any: SocketAddr = match to.is_ipv6() {
                true => (Ipv6Addr::UNSPECIFIED, 0).into(),
                false => (Ipv4Addr::UNSPECIFIED, 0).into(),
            };
            let socket = UdpSocket::bind(any)?;
            socket.set_nonblocking(true)?;
            socket.connect(to)?;
            Socket::Net(socket)
        }
        Address::Local(path) => {
            let socket = UnixDatagram::unbound()?;
            socket.set_nonblocking(true)?;
            socket.connect(path)?;
            Socket::Local(socket)
        }
    })
}
fn address(word: &[u8]) -> Result<Address, String> {
    let shown = String::from_utf8_lossy(word);
    let fail = |what: &str| format!("{what} in syslog server \"{shown}\"");
    if word.is_empty() {
        return Err(fail("no host"));
    }
    let url = Url::of_program(word);
    let mut url = url.map_err(|text| text.replace(" in upstream ", " in syslog server "))?;
    if url.uri.is_some() {
        return Err(fail("invalid host"));
    }
    url.port = url.port.or(Some(PORT));
    let first = url.addresses(true).and_then(|all| all.into_iter().next());
    first.ok_or_else(|| fail("host not found"))
}

#[test]
fn a_daemon_that_began_anew_gets_the_next_line() {
    let place = std::env::temp_dir().join(format!("teapot-log-{}", std::process::id()));
    let word = format!(
        "server=unix:{},severity=notice,tag=web,nohostname",
        place.display()
    );
    let mut remote = Remote::parse(word.as_bytes(), b"here").unwrap();
    let mut room = [0; 100];
    let mut hears = |remote: &mut Remote, level, line: &[u8]| {
        let _ = std::fs::remove_file(&place);
        let socket = UnixDatagram::bind(&place).unwrap();
        assert!(remote.send(level, "Dec  1 02:03:04", line).is_ok());
        let count = socket.recv(&mut room).unwrap();
        String::from_utf8_lossy(&room[..count]).into_owned()
    };
    let (first, second) = (
        hears(&mut remote, None, b"one\n"),
        hears(&mut remote, Some(Level::Error), b"two\n"),
    );
    assert_eq!(first, "<189>Dec  1 02:03:04 web: one");
    assert_eq!(second, "<187>Dec  1 02:03:04 web: two");
    std::fs::remove_file(&place).unwrap();
    // One message for a way that is lost, however many lines are.
    let mut lost = || remote.send(None, "", b"").is_err();
    assert_eq!((lost(), lost()), (true, false));
}
