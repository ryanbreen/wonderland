//! The client's side of an SMTP session (RFC 5321, sections 3, 4.1, and 4.5).
use std::{
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    net::{Ipv4Addr, TcpStream},
    os::unix::ffi::OsStrExt,
    time::Duration,
};

/// Why a recipient gets no mail: what the relay said, which is the code and the last
/// line's text in printable ASCII, or what this command found itself. Its code is 0 for
/// trouble on the way, which has no code and may pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub code: u16,
    pub text: String,
    pub remote: bool,
}
impl Reply {
    pub fn ours(code: u16, text: &str) -> Self {
        Self {
            code,
            text: text.escape_debug().to_string(),
            remote: false,
        }
    }
    pub fn trouble(text: &str) -> Self {
        Self::ours(0, text)
    }
    /// Whether the same mail may be taken later.
    pub fn later(&self) -> bool {
        self.code == 0 || (400..500).contains(&self.code)
    }
    /// The enhanced status code (RFC 3463) that the text starts with, or its class.
    pub fn status(&self) -> String {
        if self.code == 0 {
            return "4.4.0".into();
        }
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
        if self.code == 0 {
            return write!(f, "{}", self.text);
        }
        write!(f, "{}", self.code)?;
        if self.text.is_empty() {
            return Ok(());
        }
        write!(f, " {}", self.text)
    }
}

/// The relay's host and port.
#[derive(Clone)]
pub struct Route {
    host: Vec<u8>,
    port: u16,
}
impl Route {
    /// SMTPHOST and SMTPPORT, or port 25 of this host.
    pub fn new(environment: bool) -> io::Result<Self> {
        let get = |name| std::env::var_os(name).filter(|_| environment);
        let host = get("SMTPHOST").unwrap_or_else(|| Ipv4Addr::LOCALHOST.to_string().into());
        let port = get("SMTPPORT").map_or(Ok(25), |s| bu_inet::service(s.as_bytes(), b"tcp"))?;
        Ok(Self {
            host: host.as_bytes().to_vec(),
            port,
        })
    }
    /// Whether the relay is this host's own mail server, which then knows best what to do
    /// with the mail for this host.
    pub fn here(&self) -> bool {
        self.host.eq_ignore_ascii_case(b"localhost")
            || bu_inet::parse_ip(&self.host).is_some_and(|ip| ip.is_loopback())
    }
}
impl std::fmt::Display for Route {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let host = String::from_utf8_lossy(&self.host)
            .escape_debug()
            .to_string();
        if bu_inet::parse_ip(&self.host).is_some() {
            write!(f, "[{host}]")
        } else {
            write!(f, "{host}")
        }
    }
}

/// What the envelope says beyond the addresses: whether the body has bytes above 127
/// (RFC 6152), its size (RFC 1870), and what the sender wants to hear (RFC 3461).
#[derive(Default)]
pub struct Extras<'a> {
    pub eight: bool,
    pub size: u64,
    pub notify: Option<&'a str>,
    pub headers: Option<bool>,
    pub id: &'a [u8],
}

pub struct Relay {
    link: BufReader<TcpStream>,
    /// The first words of the lines that answered EHLO.
    offers: Vec<Vec<u8>>,
    /// Show the conversation on standard output. An error there changes nothing about
    /// the message, which the relay can have by then.
    talk: bool,
}
impl Relay {
    pub fn open(route: &Route, talk: bool) -> Result<Self, Reply> {
        let trouble = |e: io::Error| match e.kind() {
            io::ErrorKind::ConnectionRefused => {
                Reply::trouble(&format!("Connection refused by {route}"))
            }
            _ => Reply::trouble(&format!("{route}: {}", bu_diag::file_error(&e))),
        };
        let reach = || {
            bu_inet::try_addresses(&bu_inet::endpoints(&route.host, route.port)?, |a| {
                bu_inet::connect(a, Some(Duration::from_secs(300)))
            })
        };
        let stream = reach().map_err(trouble)?;
        let identity = match stream.local_addr().map_err(trouble)?.ip() {
            std::net::IpAddr::V4(ip) => format!("[{ip}]"),
            std::net::IpAddr::V6(ip) => format!("[IPv6:{ip}]"),
        };
        let mut relay = Relay {
            link: BufReader::new(stream),
            offers: Vec::new(),
            talk,
        };
        let ready = relay.reply().map_err(trouble)?;
        if ready.code != 220 {
            return Err(ready);
        }
        let mut offers = Vec::new();
        let mut hello = relay
            .command(&[b"EHLO ", identity.as_bytes()])
            .and_then(|()| relay.read(&mut offers))
            .map_err(trouble)?;
        if hello.code == 250 {
            relay.offers = offers;
        } else if matches!(hello.code, 500 | 502 | 504) {
            hello = relay
                .ask(&[b"HELO ", identity.as_bytes()])
                .map_err(trouble)?;
        }
        if hello.code == 250 {
            Ok(relay)
        } else {
            Err(hello)
        }
    }
    fn offers(&self, name: &[u8]) -> bool {
        self.offers.iter().any(|o| o.eq_ignore_ascii_case(name))
    }
    /// Whether the relay itself tells the sender what became of the message.
    pub fn tells(&self) -> bool {
        self.offers(b"DSN")
    }
    fn reply(&mut self) -> io::Result<Reply> {
        self.read(&mut Vec::new())
    }
    /// Read a reply, and add the first word of each of its lines to `words`.
    fn read(&mut self, words: &mut Vec<Vec<u8>>) -> io::Result<Reply> {
        let mut first = None;
        for _ in 0..128 {
            let mut line = Vec::new();
            self.link.by_ref().take(513).read_until(10, &mut line)?;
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
            let text: String = line[3..]
                .trim_ascii_end()
                .iter()
                .map(|&b| {
                    if matches!(b, b' '..=b'~') {
                        b.into()
                    } else {
                        '?'
                    }
                })
                .collect();
            if self.talk {
                let _ = writeln!(bu_sys::stdout(), "{code}{text}");
            }
            let word = line[4.min(line.len())..].trim_ascii();
            let word = word.split(|&b| b == b' ' || b == b'=').next();
            words.push(word.unwrap_or_default().to_vec());
            if line.len() == 5 || line[3] == b' ' {
                return Ok(Reply {
                    code,
                    text: text.trim_start().into(),
                    remote: true,
                });
            }
            if line[3] != b'-' {
                break;
            }
        }
        Err(io::Error::other("invalid SMTP reply"))
    }
    fn command(&mut self, parts: &[&[u8]]) -> io::Result<()> {
        if self.talk {
            let text = parts.concat();
            let _ = writeln!(bu_sys::stdout(), ">>> {}", text.escape_ascii());
        }
        self.link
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
        extras: &Extras<'_>,
        body: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<Vec<(Vec<u8>, Reply)>> {
        let mut words = Vec::new();
        if self.offers(b"SIZE") {
            words.extend(format!(" SIZE={}", extras.size).bytes());
        }
        if extras.eight && self.offers(b"8BITMIME") {
            words.extend(b" BODY=8BITMIME");
        }
        let mut notify = Vec::new();
        if self.tells() {
            match extras.headers {
                Some(true) => words.extend(b" RET=HDRS"),
                Some(false) => words.extend(b" RET=FULL"),
                None => {}
            }
            if !extras.id.is_empty() {
                words.extend([b" ENVID=", extras.id].concat());
            }
            if let Some(wanted) = extras.notify {
                notify = format!(" NOTIFY={wanted}").into_bytes();
            }
        }
        let reply = self.ask(&[b"MAIL FROM:<", from, b">", &words])?;
        if reply.code != 250 {
            return Ok(refuse(to, &reply).collect());
        }
        let mut refused = Vec::new();
        let mut accepted = Vec::new();
        for address in to {
            let reply = self.ask(&[b"RCPT TO:<", address, b">", &notify])?;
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
        let mut out = BufWriter::new(self.link.get_mut());
        body(&mut out)?;
        out.write_all(b".\r\n")?;
        out.flush()?;
        drop(out);
        if self.talk {
            let _ = writeln!(bu_sys::stdout(), ">>> .");
        }
        let reply = self.reply()?;
        if reply.code != 250 {
            refused.extend(refuse(&accepted, &reply));
        }
        Ok(refused)
    }
    /// Drop what a refused message left behind, so that another can follow.
    pub fn reset(&mut self) -> io::Result<()> {
        let reply = self.ask(&[b"RSET"])?;
        if reply.code == 250 {
            Ok(())
        } else {
            Err(io::Error::other(format!("relay returned {reply}")))
        }
    }
    /// Acceptance is final. A failed QUIT must not induce duplicate delivery.
    pub fn quit(mut self) {
        if self.command(&[b"QUIT"]).is_ok() {
            let _ = self.reply();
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
