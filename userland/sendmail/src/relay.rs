//! The client's side of an SMTP session (RFC 5321, sections 3, 4.1, and 4.5), over TLS if the
//! relay has it (RFC 3207), and the login there (RFC 4954).
use crate::{
    sasl::{self, Client as Proof},
    settings::{Login, Settings},
};
use bu_dns::text::{base64, unbase64};
use bu_sys::accounts::session::Secret;
use bu_tls::{Client, Trust};
use std::{
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    net::Ipv4Addr,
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

/// The relay's host and port, and what the configuration says about TLS and logins.
#[derive(Clone)]
pub struct Route {
    host: Vec<u8>,
    port: u16,
    settings: Settings,
    /// Whether somebody named the relay. Otherwise it is only the place where a mail server of
    /// this host would be.
    pub named: bool,
    /// A server that the name servers told of: what this host calls itself there.
    exchange: Option<Vec<u8>>,
}
impl Route {
    /// SMTPHOST and SMTPPORT, the relay of the configuration, or port 25 of this host.
    pub fn new(environment: bool, settings: Settings) -> io::Result<Self> {
        let get = |name| {
            let value = std::env::var_os(name).filter(|_| environment)?;
            Some(value.as_bytes().to_vec())
        };
        let (host, port) = match get("SMTPHOST") {
            Some(host) => (Some(host), None),
            None => (settings.relay.clone(), settings.port.clone()),
        };
        let port = get("SMTPPORT").or(port);
        Ok(Self {
            named: host.is_some() || port.is_some(),
            exchange: None,
            host: host.unwrap_or_else(|| Ipv4Addr::LOCALHOST.to_string().into()),
            port: port.map_or(Ok(25), |name| bu_inet::service(&name, b"tcp"))?,
            settings,
        })
    }
    /// The way to a host that takes the mail of a domain.
    pub fn exchange(&self, host: &[u8], own: &[u8]) -> Self {
        Self {
            host: host.to_vec(),
            port: 25,
            exchange: Some(own.to_vec()),
            ..self.clone()
        }
    }
    /// The same way to another port, where a test has its server.
    #[cfg(test)]
    pub fn at(self, port: u16) -> Self {
        Self { port, ..self }
    }
    /// The host without the period that can end a full name.
    pub fn name(&self) -> &[u8] {
        self.host.strip_suffix(b".").unwrap_or(&self.host)
    }
    /// Whether the relay is this host's own mail server, which then knows best what to do
    /// with the mail for this host.
    pub fn here(&self) -> bool {
        self.exchange.is_none()
            && (self.host.eq_ignore_ascii_case(b"localhost")
                || bu_inet::parse_ip(&self.host).is_some_and(|ip| ip.is_loopback()))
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

/// A recipient, what the sender wants to hear about it, and its first address, as RFC 3461 writes
/// both.
pub struct To {
    pub address: Vec<u8>,
    pub notify: Option<String>,
    pub original: Option<Vec<u8>>,
}

/// What the envelope says beyond the addresses: whether the body has bytes above 127
/// (RFC 6152), its size (RFC 1870), and what the sender wants to hear (RFC 3461).
#[derive(Default)]
pub struct Extras<'a> {
    pub eight: bool,
    pub size: u64,
    pub headers: Option<bool>,
    pub id: &'a [u8],
}

trait Link: Read + Write {}
impl<T: Read + Write> Link for T {}

pub struct Relay {
    link: BufReader<Box<dyn Link>>,
    /// The lines that answered EHLO.
    offers: Vec<Vec<u8>>,
    /// Show the conversation on standard output. An error there changes nothing about
    /// the message, which the relay can have by then.
    talk: bool,
    /// Whether it can have the message although nobody heard so: it broke off after the end.
    pub doubt: bool,
}
impl Relay {
    pub fn open(route: &Route, talk: bool) -> Result<Self, Reply> {
        let open = |upgrade| Self::reach(route, talk, upgrade);
        // A server of a domain gets the message in any case, so one whose TLS does not work gets
        // it without.
        match open(true) {
            Err((_, true)) if route.exchange.is_some() => open(false),
            opened => opened,
        }
        .map_err(|(reply, _)| reply)
    }
    /// Connect and greet. The second part of an error says that TLS failed.
    fn reach(route: &Route, talk: bool, upgrade: bool) -> Result<Self, (Reply, bool)> {
        let first = Self::connect(route, talk).map_err(|reply| (reply, false))?;
        let (mut relay, identity, login) = first;
        let near = route.here();
        let check = login.is_some() && !near;
        let trouble =
            |e: io::Error| (Reply::trouble(&format!("{route}: {}", bu_diag::file_error(&e))), false);
        // On this port TLS comes before the first word (RFC 8314).
        let mut secure = route.port == 465;
        if secure {
            relay = relay.secure(route, check).map_err(|reply| (reply, true))?;
        }
        let ready = relay.reply().map_err(trouble)?;
        if ready.code != 220 {
            return Err((ready, false));
        }
        relay.hello(&identity).map_err(trouble)?.map_err(|reply| (reply, false))?;
        if let Some(own) = &route.exchange {
            // The first word is what the server calls itself.
            let name = relay.offers.first().and_then(|line| line.split(|&b| b == b' ').next());
            if name.is_some_and(|name| name.eq_ignore_ascii_case(own)) {
                let text = format!("5.4.6 {route}: the mail of this domain leads back to this host");
                return Err((Reply::ours(554, &text), false));
            }
        }
        if !secure
            && upgrade
            && relay.offer(b"STARTTLS").is_some()
            && relay.ask(&[b"STARTTLS"]).map_err(trouble)?.code == 220
        {
            relay = relay.secure(route, check).map_err(|reply| (reply, true))?;
            relay.hello(&identity).map_err(trouble)?.map_err(|reply| (reply, false))?;
            secure = true;
        }
        if let Some(login) = &login {
            // Whoever is between here and the relay can take the offer of TLS out.
            if !secure && !near {
                let text = format!("{route} has no TLS, and there is a password for it");
                return Err((Reply::trouble(&text), false));
            }
            relay.sign_in(route, login).map_err(|reply| (reply, false))?;
        }
        Ok(relay)
    }
    /// The connection itself, what this host calls itself there, and the login for it.
    fn connect(route: &Route, talk: bool) -> Result<(Self, String, Option<Login>), Reply> {
        let trouble = |e: io::Error| match e.kind() {
            io::ErrorKind::ConnectionRefused => {
                Reply::trouble(&format!("Connection refused by {route}"))
            }
            _ => Reply::trouble(&format!("{route}: {}", bu_diag::file_error(&e))),
        };
        // One of the servers of a domain that is silent must not hold up the others for long.
        let limit = Duration::from_secs(if route.exchange.is_some() { 60 } else { 300 });
        let reach = || {
            bu_inet::try_addresses(&bu_inet::endpoints(&route.host, route.port)?, |a| {
                bu_inet::connect(a, Some(limit))
            })
        };
        let stream = reach().map_err(trouble)?;
        let patience = Some(Duration::from_secs(300));
        let waits = stream.set_read_timeout(patience).and(stream.set_write_timeout(patience));
        waits.map_err(trouble)?;
        let identity = match &route.exchange {
            Some(own) if own.contains(&b'.') => String::from_utf8_lossy(own).into_owned(),
            _ => crate::policy::literal(stream.local_addr().map_err(trouble)?.ip()),
        };
        let peer = stream.peer_addr().map_err(trouble)?.ip();
        // What goes to this host itself does not pass anybody else.
        let near = route.here();
        let address = peer.to_string();
        let login = match route.exchange {
            Some(_) => None,
            None => route
                .settings
                .login([route.name(), address.as_bytes()], near)?,
        };
        let relay = Relay {
            link: BufReader::new(Box::new(stream)),
            offers: Vec::new(),
            talk,
            doubt: false,
        };
        Ok((relay, identity, login))
    }
    /// Greet the relay, and hear what it offers.
    fn hello(&mut self, identity: &str) -> io::Result<Result<(), Reply>> {
        let mut offers = Vec::new();
        self.command(&[b"EHLO ", identity.as_bytes()])?;
        let mut hello = self.read(&mut offers)?;
        if hello.code == 250 {
            self.offers = offers;
        } else if matches!(hello.code, 500 | 502 | 504) {
            hello = self.ask(&[b"HELO ", identity.as_bytes()])?;
        }
        Ok(if hello.code == 250 {
            Ok(())
        } else {
            Err(hello)
        })
    }
    /// Go on over TLS. With `check` somebody whom the settings trust has to vouch for the
    /// relay. Without, whoever can change what passes could just as well take TLS away.
    fn secure(self, route: &Route, check: bool) -> Result<Self, Reply> {
        let trouble =
            |e: io::Error| Reply::trouble(&format!("{route}: TLS: {}", bu_diag::file_error(&e)));
        // This would count as said over TLS.
        if !self.link.buffer().is_empty() {
            return Err(trouble(io::Error::other("text ahead of the handshake")));
        }
        let own = match check {
            true => route.settings.authorities()?,
            false => None,
        };
        let identity = match route.exchange {
            Some(_) => None,
            None => route.settings.identity()?,
        };
        let settings = bu_tls::Settings {
            trust: match &own {
                _ if !check => Trust::Anyone,
                Some(own) => Trust::Only(own),
                None => Trust::System,
            },
            identity: identity.as_ref(),
            ..bu_tls::Settings::default()
        };
        let client =
            Client::connect(self.link.into_inner(), route.name(), &settings).map_err(trouble)?;
        Ok(Self {
            link: BufReader::new(Box::new(client)),
            offers: Vec::new(),
            talk: self.talk,
            doubt: false,
        })
    }
    /// Sign in. A relay that has no logins says later whether it takes the mail without. A
    /// wrong password can be put right, so the message waits then.
    fn sign_in(&mut self, route: &Route, login: &Login) -> Result<(), Reply> {
        let Some(offer) = self.offer(b"AUTH") else {
            return Ok(());
        };
        let offered: Vec<_> = offer
            .split(|b| matches!(b, b' ' | b'='))
            .map(<[u8]>::to_ascii_uppercase)
            .collect();
        let way = ["PLAIN", "LOGIN", "CRAM-MD5", "SCRAM-SHA-256"].into_iter().find(|way| {
            let is = |other: &Vec<u8>| other == way.as_bytes();
            offered.iter().any(is) && (login.ways.is_empty() || login.ways.iter().any(is))
        });
        let failed = |why: &str| Reply::trouble(&format!("{route}: login: {why}"));
        let way = way.ok_or_else(|| failed("no mechanism that both sides have"))?;
        let done = self.prove(way, login).map_err(|e| failed(&e.to_string()))?;
        match done.code {
            235 => Ok(()),
            _ => Err(failed(&done.to_string())),
        }
    }
    /// The conversation of one mechanism, up to the last reply.
    fn prove(&mut self, way: &str, login: &Login) -> io::Result<Reply> {
        if self.talk {
            let _ = writeln!(bu_sys::stdout(), ">>> AUTH dialogue");
        }
        let Login {
            user,
            name,
            password,
            ..
        } = login;
        if way == "PLAIN" {
            let text = base64(&[&user[..], b"\0", name, b"\0", password].concat());
            self.send(format!("AUTH PLAIN {text}").as_bytes())?;
            return self.reply();
        }
        if way == "SCRAM-SHA-256" {
            return self.prove_both(user, name, password);
        }
        self.send(format!("AUTH {way}").as_bytes())?;
        let mut reply = self.reply()?;
        if way == "LOGIN" {
            for text in [name, password] {
                if reply.code != 334 {
                    break;
                }
                self.send(base64(text).as_bytes())?;
                reply = self.reply()?;
            }
        } else if reply.code == 334 {
            // RFC 2195: the challenge under the password as the key.
            let asked = unbase64(&reply.text)
                .ok_or_else(|| io::Error::other("a challenge that is not Base64"))?;
            let proof = bu_mac::hex(&bu_mac::hmac("md5", password, &[&asked]));
            let answer = [&name[..], b" ", proof.as_bytes()].concat();
            self.send(base64(&answer).as_bytes())?;
            reply = self.reply()?;
        }
        Ok(reply)
    }
    /// SCRAM, in which the relay has to know the password too.
    fn prove_both(&mut self, user: &[u8], name: &[u8], password: &[u8]) -> io::Result<Reply> {
        let text = |text| std::str::from_utf8(text).map_err(|_| io::Error::other("a name that is not UTF-8"));
        let odd = || io::Error::other("the relay's answer is not SCRAM");
        let (mut proof, first) = Proof::new(text(name)?, text(user)?, sasl::nonce()?);
        self.send(format!("AUTH SCRAM-SHA-256 {}", base64(first.as_bytes())).as_bytes())?;
        let asked = self.reply()?;
        if asked.code != 334 {
            return Ok(asked);
        }
        let asked = unbase64(&asked.text).ok_or_else(odd)?;
        let secret = Secret(password.to_vec());
        let answer = proof.prove(&first, &asked, &secret).ok_or_else(odd)?;
        self.send(base64(answer.as_bytes()).as_bytes())?;
        let last = self.reply()?;
        if last.code != 334 {
            return match last.code {
                // It is no relay that knows the password.
                200..=299 => Err(odd()),
                _ => Ok(last),
            };
        }
        if !unbase64(&last.text).is_some_and(|last| proof.trusts(&last)) {
            return Err(io::Error::other("the relay does not know the password"));
        }
        self.send(b"")?;
        self.reply()
    }
    /// The line about an extension, if the relay has it.
    fn offer(&self, name: &[u8]) -> Option<&[u8]> {
        let word = |line: &[u8]| {
            let end = line.iter().position(|b| matches!(b, b' ' | b'='));
            line[..end.unwrap_or(line.len())].eq_ignore_ascii_case(name)
        };
        self.offers.iter().map(Vec::as_slice).find(|o| word(o))
    }
    fn offers(&self, name: &[u8]) -> bool {
        self.offer(name).is_some()
    }
    /// Whether the relay itself tells the sender what became of the message.
    pub fn tells(&self) -> bool {
        self.offers(b"DSN")
    }
    fn reply(&mut self) -> io::Result<Reply> {
        self.read(&mut Vec::new())
    }
    /// Read a reply, and add the text of each of its lines to `lines`.
    fn read(&mut self, lines: &mut Vec<Vec<u8>>) -> io::Result<Reply> {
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
            lines.push(line[4..].trim_ascii().to_vec());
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
        self.send(&parts.concat())
    }
    /// Send a line without showing it.
    fn send(&mut self, line: &[u8]) -> io::Result<()> {
        self.link.get_mut().write_all(&[line, b"\r\n"].concat())
    }
    fn ask(&mut self, parts: &[&[u8]]) -> io::Result<Reply> {
        self.command(parts)?;
        self.reply()
    }

    /// Submit one message, and add the recipients that do not get it to `refused`, each with
    /// the relay's reply. After an error none of the others has it, unless there is a `doubt`.
    /// The body is asked for only when a recipient was accepted.
    pub fn submit(
        &mut self,
        from: &[u8],
        to: &[To],
        extras: &Extras<'_>,
        refused: &mut Vec<(Vec<u8>, Reply)>,
        body: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()> {
        self.doubt = false;
        let mut words = Vec::new();
        if self.offers(b"SIZE") {
            words.extend(format!(" SIZE={}", extras.size).bytes());
        }
        if extras.eight && self.offers(b"8BITMIME") {
            words.extend(b" BODY=8BITMIME");
        }
        let tells = self.tells();
        if tells {
            match extras.headers {
                Some(true) => words.extend(b" RET=HDRS"),
                Some(false) => words.extend(b" RET=FULL"),
                None => {}
            }
            if !extras.id.is_empty() {
                words.extend([b" ENVID=", extras.id].concat());
            }
        }
        let reply = self.ask(&[b"MAIL FROM:<", from, b">", &words])?;
        if reply.code != 250 {
            let all: Vec<_> = to.iter().map(|one| one.address.clone()).collect();
            refused.extend(refuse(&all, &reply));
            return Ok(());
        }
        let mut accepted = Vec::new();
        for To { address, notify, original } in to {
            let mut words = Vec::new();
            if tells {
                if let Some(wanted) = notify {
                    words.extend(format!(" NOTIFY={wanted}").bytes());
                }
                if let Some(original) = original {
                    words.extend([b" ORCPT=", &original[..]].concat());
                }
            }
            let reply = self.ask(&[b"RCPT TO:<", address, b">", &words])?;
            match reply.code {
                250..=252 => accepted.push(address.clone()),
                _ => refused.push((address.clone(), reply)),
            }
        }
        if accepted.is_empty() {
            return Ok(());
        }
        let reply = self.ask(&[b"DATA"])?;
        if reply.code != 354 {
            refused.extend(refuse(&accepted, &reply));
            return Ok(());
        }
        let mut out = BufWriter::new(self.link.get_mut());
        body(&mut out)?;
        self.doubt = true;
        out.write_all(b".\r\n")?;
        out.flush()?;
        drop(out);
        if self.talk {
            let _ = writeln!(bu_sys::stdout(), ">>> .");
        }
        let reply = self.reply()?;
        self.doubt = false;
        if reply.code != 250 {
            refused.extend(refuse(&accepted, &reply));
        }
        Ok(())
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
