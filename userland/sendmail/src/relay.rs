//! The client's side of an SMTP session (RFC 5321, sections 3, 4.1, and 4.5).
use std::{
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    net::{Ipv4Addr, TcpStream},
    os::unix::ffi::OsStrExt,
    time::Duration,
};

/// What the relay said: the code, and the last line's text in printable ASCII.
#[derive(Clone)]
pub struct Reply {
    pub code: u16,
    pub text: String,
}
impl Reply {
    fn unexpected(&self) -> io::Error {
        let kind = if self.later() {
            io::ErrorKind::WouldBlock
        } else {
            io::ErrorKind::Other
        };
        io::Error::new(kind, format!("relay returned {self}"))
    }
    /// Whether the same mail may be taken later.
    pub fn later(&self) -> bool {
        (400..500).contains(&self.code)
    }
    /// The enhanced status code (RFC 3463) that the text starts with, or its class.
    pub fn status(&self) -> String {
        let first = self.text.split(' ').next().unwrap_or_default();
        let mut parts = first.split('.');
        let class = self.code / 100;
        let number = |p: Option<&str>| {
            p.is_some_and(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
        };
        if parts.next() == Some(class.to_string().as_str())
            && number(parts.next())
            && number(parts.next())
            && parts.next().is_none()
        {
            first.to_string()
        } else {
            format!("{class}.0.0")
        }
    }
}
impl std::fmt::Display for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.code)?;
        if self.text.is_empty() {
            return Ok(());
        }
        write!(f, " {}", self.text)
    }
}

pub struct Relay(BufReader<TcpStream>);
impl Relay {
    pub fn open() -> io::Result<Self> {
        let host =
            std::env::var_os("SMTPHOST").unwrap_or_else(|| Ipv4Addr::LOCALHOST.to_string().into());
        let port = std::env::var_os("SMTPPORT")
            .map_or(Ok(25), |s| bu_inet::service(s.as_bytes(), b"tcp"))?;
        let stream = bu_inet::try_addresses(&bu_inet::endpoints(host.as_bytes(), port)?, |a| {
            bu_inet::connect(a, Some(Duration::from_secs(300)))
        })?;
        let identity = match stream.local_addr()?.ip() {
            std::net::IpAddr::V4(ip) => format!("[{ip}]"),
            std::net::IpAddr::V6(ip) => format!("[IPv6:{ip}]"),
        };
        let mut relay = Relay(BufReader::new(stream));
        relay.expect(&[220])?;
        let hello = relay.ask(&[b"EHLO ", identity.as_bytes()])?;
        match hello.code {
            250 => {}
            500 | 502 | 504 => {
                relay.command(&[b"HELO ", identity.as_bytes()])?;
                relay.expect(&[250])?;
            }
            _ => return Err(hello.unexpected()),
        }
        Ok(relay)
    }
    fn reply(&mut self) -> io::Result<Reply> {
        let mut first = None;
        for _ in 0..128 {
            let mut line = Vec::new();
            self.0.by_ref().take(513).read_until(10, &mut line)?;
            if line.len() < 5
                || line.len() > 512
                || !line.ends_with(b"\r\n")
                || !line[..3].iter().all(u8::is_ascii_digit)
            {
                break;
            }
            let code = std::str::from_utf8(&line[..3])
                .unwrap()
                .parse::<u16>()
                .unwrap();
            if *first.get_or_insert(code) != code {
                break;
            }
            if line.len() == 5 || line[3] == b' ' {
                let text = line[3..].trim_ascii().iter();
                return Ok(Reply {
                    code,
                    text: text
                        .map(|&b| {
                            if matches!(b, b' '..=b'~') {
                                b.into()
                            } else {
                                '?'
                            }
                        })
                        .collect(),
                });
            }
            if line[3] != b'-' {
                break;
            }
        }
        Err(io::Error::other("invalid SMTP reply"))
    }
    fn expect(&mut self, allowed: &[u16]) -> io::Result<()> {
        let reply = self.reply()?;
        if allowed.contains(&reply.code) {
            Ok(())
        } else {
            Err(reply.unexpected())
        }
    }
    fn command(&mut self, parts: &[&[u8]]) -> io::Result<()> {
        self.0
            .get_mut()
            .write_all(&[&parts.concat()[..], b"\r\n"].concat())
    }
    fn ask(&mut self, parts: &[&[u8]]) -> io::Result<Reply> {
        self.command(parts)?;
        self.reply()
    }

    /// Submit one message, and return the recipients that do not get it, each with
    /// the relay's reply. The body is asked for only when a recipient was accepted.
    pub fn submit(
        &mut self,
        from: &[u8],
        to: &[Vec<u8>],
        body: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<Vec<(Vec<u8>, Reply)>> {
        let reply = self.ask(&[b"MAIL FROM:<", from, b">"])?;
        if reply.code != 250 {
            return Ok(refuse(to, &reply).collect());
        }
        let mut refused = Vec::new();
        let mut accepted = Vec::new();
        for address in to {
            let reply = self.ask(&[b"RCPT TO:<", address, b">"])?;
            match reply.code {
                250..=252 => accepted.push(address.clone()),
                _ => refused.push((address.clone(), reply)),
            }
        }
        if accepted.is_empty() {
            return Ok(refused);
        }
        let reply = self.ask(&[b"DATA"])?;
        if reply.code != 354 {
            refused.extend(refuse(&accepted, &reply));
            return Ok(refused);
        }
        let mut out = BufWriter::new(self.0.get_mut());
        body(&mut out)?;
        out.write_all(b".\r\n")?;
        out.flush()?;
        drop(out);
        let reply = self.reply()?;
        if reply.code != 250 {
            refused.extend(refuse(&accepted, &reply));
        }
        Ok(refused)
    }
    /// Drop what a refused message left behind, so that another can follow.
    pub fn reset(&mut self) -> io::Result<()> {
        self.command(&[b"RSET"])?;
        self.expect(&[250])
    }
    /// Acceptance is final. A failed QUIT must not induce duplicate delivery.
    pub fn quit(mut self) {
        if self.command(&[b"QUIT"]).is_ok() {
            let _ = self.expect(&[221]);
        }
    }
}

fn refuse<'a>(to: &'a [Vec<u8>], reply: &'a Reply) -> impl Iterator<Item = (Vec<u8>, Reply)> + 'a {
    to.iter().map(|a| (a.clone(), reply.clone()))
}

pub fn data_line(out: &mut dyn Write, line: &[u8]) -> io::Result<()> {
    if line.starts_with(b".") {
        out.write_all(b".")?
    }
    out.write_all(line)?;
    out.write_all(b"\r\n")
}
