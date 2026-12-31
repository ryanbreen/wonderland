//! What the mail server says to a client (RFC 5321, and the extensions that it offers).
use crate::{
    address::{Recipient, Site},
    exchange::{self, Said},
    filter::{self, Change, Field, Filters, Look},
    link::{Body, Link, Odd, Own, Trouble},
    logins::{self, Answer, Guard},
    message, moment, options,
    policy::{literal, Peer, Policy, Verdict},
    queue::{self, Envelope, Had, Queue},
    relay::Reply,
    rules::Rules,
    sasl::Way,
    saved::Saved,
    seconds, DATE,
};
use bu_dns::text::{base64, unbase64};
use std::{
    cell::RefCell,
    io::{self, Write},
    net::IpAddr,
    rc::Rc,
    time::{Duration, Instant},
};

/// How many wrong commands a client may send, and the longest one.
const WRONG: usize = 25;
const COMMAND: usize = 2048;
/// How long a client may stay without a message that is taken.
const STAY: Duration = Duration::from_secs(3600);

/// What the last wrong login of a connection hears.
const OVER: &str = "4.7.0 Too many failed logins; closing connection";

/// The logins at a port.
#[derive(Default)]
pub struct Door {
    /// The ways to log in, or none.
    pub ways: Vec<Way>,
    /// Whether nobody sends without a login.
    pub closed: bool,
    /// Who hears them, or nobody when something is wrong with the logins here.
    pub guard: RefCell<Option<Guard>>,
}

/// Where the client came to, and its own port.
#[derive(Default)]
pub struct Ends {
    pub port: String,
    pub near: u16,
    pub far: u16,
}

/// What the server knows before the first word.
pub struct House<'a> {
    pub site: &'a Site,
    pub rules: &'a Rules,
    pub policy: Result<Policy, Reply>,
    pub queue: &'a Queue,
    /// The address that the client reached.
    pub near: Option<IpAddr>,
    pub ends: Ends,
    pub door: Door,
    pub filters: RefCell<Filters>,
    /// The certificate for STARTTLS.
    pub own: Option<Rc<Own>>,
    pub tag: &'a str,
    /// Hand on a message that is in the queue now.
    pub accepted: &'a dyn Fn(&str) -> io::Result<()>,
}

/// What the filters can ask about, besides what the session knows.
#[derive(Default)]
struct About {
    /// The mailer, the host, and the address of a recipient.
    to: Option<[Vec<u8>; 3]>,
    /// The Message-Id field, and the size of the message.
    key: Option<Vec<u8>>,
    size: Option<u64>,
}

/// Why a connection is over.
enum End {
    /// The last answer.
    Said(u16, String),
    Gone,
}
impl From<Trouble> for End {
    fn from(trouble: Trouble) -> Self {
        match trouble {
            Trouble::Odd(Odd::Feed) => Self::Said(421, "4.5.0 Bare linefeed (LF) not allowed".into()),
            Trouble::Odd(Odd::Return) => {
                Self::Said(421, "4.5.0 Bare carriage return (CR) not allowed".into())
            }
            Trouble::Gone(e) => e.into(),
        }
    }
}
impl From<io::Error> for End {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::TimedOut => Self::Said(421, "4.4.2 timeout, closing connection".into()),
            _ => Self::Gone,
        }
    }
}

/// The message that a client is about to send.
#[derive(Clone)]
struct Letter {
    id: String,
    sender: Vec<u8>,
    recipients: Vec<Recipient>,
    headers: Option<bool>,
    key: Vec<u8>,
    /// Take the message, and forget it, because all of its recipients want that, or a filter.
    discard: bool,
    dropped: bool,
    /// How many recipients were refused.
    bad: usize,
    /// Why nobody of this sender's gets in, once that is known.
    known: Option<Result<(), Reply>>,
}

impl Letter {
    /// What the sender wants of the reports.
    fn wish(&mut self, name: &[u8], value: &[u8]) -> Result<(), Reply> {
        match (name, value.to_ascii_uppercase().as_slice()) {
            (b"RET", b"FULL") => self.headers = Some(false),
            (b"RET", b"HDRS") => self.headers = Some(true),
            (b"RET", _) => {
                let text = format!("5.5.4 Bad argument \"{}\" to RET", clean(value));
                return Err(no(501, &text));
            }
            _ if value.is_empty() || value.len() > 100 || !options::xtext(value) => {
                return Err(no(501, "5.5.4 Syntax error in ENVID parameter value"));
            }
            _ => self.key = value.to_vec(),
        }
        Ok(())
    }
}

struct Session<'a> {
    house: &'a House<'a>,
    peer: Peer,
    link: &'a mut Link,
    client: Result<Verdict, Reply>,
    /// What the client calls itself, and whether it did so with EHLO.
    hello: Option<Vec<u8>>,
    modern: bool,
    /// Who logged in, and how.
    login: Option<String>,
    way: &'static str,
    /// What the filters answer to everything that this client wants.
    barred: Option<Reply>,
    letter: Option<Letter>,
    wrong: usize,
    strangers: usize,
}

type Step = Result<(), End>;

/// Serve one client until it goes.
pub fn serve(house: &House<'_>, peer: Peer, link: &mut Link) {
    let mut session = Session::new(house, peer, link);
    if let Err(End::Said(code, text)) = session.talk() {
        let _ = session.say(code, &text);
    }
    house.filters.take().close();
    link.close();
}

impl<'a> Session<'a> {
    fn new(house: &'a House<'a>, peer: Peer, link: &'a mut Link) -> Self {
        let client = match &house.policy {
            Ok(policy) => Ok(policy.client(&peer)),
            Err(reply) => Err(reply.clone()),
        };
        Self {
            house,
            peer,
            link,
            client,
            hello: None,
            modern: false,
            login: None,
            way: "",
            barred: None,
            letter: None,
            wrong: 0,
            strangers: 0,
        }
    }

    fn log(&self, text: &str) {
        let tag = format!("{}[{}]", self.house.tag, std::process::id());
        // LOG_MAIL and LOG_INFO.
        let _ = bu_syslog::local(22, tag.as_bytes(), text.as_bytes());
    }

    fn say(&mut self, code: u16, text: &str) -> io::Result<()> {
        self.lines(code, &[text.to_string()])
    }
    fn lines(&mut self, code: u16, lines: &[String]) -> io::Result<()> {
        for (i, line) in lines.iter().enumerate() {
            let mark = if i + 1 == lines.len() { ' ' } else { '-' };
            // What the client said itself comes back in some of them.
            let mut line = line.replace(|c: char| !matches!(c, ' '..='~'), "?");
            line.truncate(500);
            write!(self.link, "{code}{mark}{line}\r\n")?;
        }
        Ok(())
    }

    fn talk(&mut self) -> Step {
        let rules = self.house.rules;
        let host = clean(&self.house.site.host);
        let date = moment(seconds(), DATE, false).unwrap_or_default();
        let version = env!("CARGO_PKG_VERSION");
        self.meet()?;
        match &self.barred {
            Some(reply) if reply.code >= 500 => self.say(554, &format!("{host} ESMTP not accepting messages"))?,
            _ => self.say(220, &format!("{host} ESMTP Wonderland sendmail {version}; {date}"))?,
        }
        let mut text = Vec::new();
        self.link.end = Instant::now() + STAY;
        loop {
            self.link.limit = rules.command;
            if !crate::link::line(self.link, self.peer.ip.is_some(), COMMAND, &mut text)? {
                let text = "4.7.0 Command too long, closing connection";
                return Err(End::Said(421, text.into()));
            }
            let line = std::mem::take(&mut text);
            let end = line.iter().position(u8::is_ascii_whitespace).unwrap_or(line.len());
            let (verb, rest) = (line[..end].to_ascii_uppercase(), line[end..].trim_ascii());
            match verb.as_slice() {
                b"HELO" | b"EHLO" => self.hello(&verb, rest)?,
                b"MAIL" | b"RCPT" | b"DATA" if self.barred.is_some() => {
                    self.wrong += 1;
                    let reply = self.barred.clone();
                    reply.map_or(Ok(()), |reply| self.deny(&reply, ""))?;
                }
                b"MAIL" => match self.mail(rest) {
                    Ok(letter) => self.begin(letter, rest)?,
                    Err(reply) => self.refuse(&reply)?,
                },
                b"RCPT" => self.recipient(rest)?,
                b"DATA" => self.data()?,
                b"RSET" => {
                    self.drop_letter();
                    self.say(250, "2.0.0 Reset state")?;
                }
                b"NOOP" => self.say(250, "2.0.0 OK")?,
                b"QUIT" => {
                    self.say(221, &format!("2.0.0 {host} closing connection"))?;
                    return Ok(());
                }
                b"VRFY" => self.verify(rest)?,
                b"EXPN" => self.say(502, "5.7.0 Sorry, we do not allow this operation")?,
                b"HELP" => {
                    let known = "HELO EHLO MAIL RCPT DATA RSET NOOP QUIT HELP VRFY STARTTLS AUTH";
                    self.lines(214, &[format!("2.0.0 {known}"), "2.0.0 End of HELP info".into()])?;
                }
                b"STARTTLS" => self.secure(rest)?,
                b"AUTH" => self.login(rest)?,
                // A web page or a proxy speaks to a server that was not meant.
                b"GET" | b"POST" | b"CONNECT" | b"USER" | b"PUT" | b"OPTIONS" if self.hello.is_none() => {
                    let peer = self.peer.shown();
                    self.log(&format!("no mail client: {peer}"));
                    return Err(End::Said(421, format!("4.7.0 Rejecting open proxy {peer}")));
                }
                _ => {
                    self.wrong += 1;
                    let verb = clean(&line);
                    let usual = no(500, &format!("5.5.1 Command unrecognized: \"{verb}\""));
                    let letter = self.letter.take();
                    let verdict = self.ask(letter.as_ref(), &About::default(), |all, look| all.unknown(&line, look));
                    self.letter = letter;
                    let reply = if let filter::Verdict::No(reply) = verdict { reply } else { usual };
                    self.deny(&reply, "")?;
                }
            }
            if self.wrong > WRONG {
                let text = "4.7.0 Too many bad commands; closing connection";
                return Err(End::Said(421, text.into()));
            }
        }
    }

    /// Ask the filters something.
    fn ask<T>(&self, letter: Option<&Letter>, about: &About, what: impl FnOnce(&mut Filters, Look<'_>) -> T) -> T {
        let mut filters = self.house.filters.take();
        let done = what(&mut filters, &|name| self.value(name, letter, about));
        for text in filters.troubles() {
            self.log(&text);
        }
        self.house.filters.replace(filters);
        done
    }

    /// What a macro of the original stands for (the Installation and Operation Guide, section 5.2).
    fn value(&self, name: &str, letter: Option<&Letter>, about: &About) -> Option<String> {
        let text = |text: &[u8]| Some(clean(text));
        let peer = &self.peer;
        let bare = |ip: IpAddr| match ip {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("IPv6:{ip}"),
        };
        let part = |at: usize| about.to.as_ref().map(|to| clean(&to[at]));
        let from = |at: usize| letter.map(|letter| clean(&self.mailer(&letter.sender)[at]));
        let (version, suite) = self.link.agreed().unzip();
        let count = |count: usize| Some(count.to_string());
        match name {
            "j" => text(&self.house.site.host),
            "_" => Some(peer.shown()),
            "b" => moment(seconds(), DATE, false).ok(),
            "f" => letter.and_then(|letter| text(&letter.sender)),
            "i" => letter.map(|letter| letter.id.clone()),
            "r" => Some(self.protocol().into()),
            "s" => self.hello.as_deref().and_then(text),
            "v" => Some(env!("CARGO_PKG_VERSION").into()),
            "{daemon_name}" => Some(self.house.ends.port.clone()),
            "{daemon_addr}" | "{if_addr}" => self.house.near.map(bare),
            "{daemon_port}" if self.house.ends.near > 0 => count(self.house.ends.near.into()),
            "{if_name}" => text(&self.house.site.host),
            "{client_addr}" => peer.ip.map(bare),
            "{client_port}" if peer.ip.is_some() => count(self.house.ends.far.into()),
            "{client_name}" => text(&self.known()),
            "{client_ptr}" => peer.name.clone().or_else(|| peer.ip.map(|ip| literal(ip).into_bytes())).as_deref().and_then(text),
            "{client_resolve}" => peer.ip.map(|_| {
                match (&peer.name, peer.sure) {
                    (None, _) => "FAIL",
                    (_, true) => "OK",
                    _ => "FORGED",
                }
                .into()
            }),
            "{tls_version}" => version.map(String::from),
            "{cipher}" => suite.map(String::from),
            "{cipher_bits}" => suite.map(|suite| if suite.contains("128") { "128" } else { "256" }.into()),
            "{verify}" => suite.map(|_| "NO".into()),
            "{auth_type}" => self.login.as_ref().map(|_| self.way.into()),
            "{auth_authen}" => self.login.as_ref().and_then(|name| text(name.as_bytes())),
            "{mail_mailer}" => from(0),
            "{mail_host}" => from(1),
            "{mail_addr}" => from(2),
            "{mail_from}" => letter.map(|letter| format!("<{}>", clean(&letter.sender))),
            "{rcpt_mailer}" => part(0),
            "{rcpt_host}" => part(1),
            "{rcpt_addr}" => part(2),
            "{nrcpts}" => letter.and_then(|letter| count(letter.recipients.len())),
            "{nbadrcpts}" => letter.and_then(|letter| count(letter.bad)),
            "{msg_id}" => about.key.as_deref().and_then(text),
            "{msg_size}" => about.size.map(|size| size.to_string()),
            _ => None,
        }
    }
    /// The name of the client, or its address when no name is sure.
    fn known(&self) -> Vec<u8> {
        match (&self.peer.name, self.peer.ip) {
            (Some(name), Some(_)) if self.peer.sure => name.clone(),
            (_, Some(ip)) => literal(ip).into_bytes(),
            _ => b"localhost".to_vec(),
        }
    }
    /// What the original calls the way to an address: its mailer, its host, and the address there.
    fn mailer(&self, address: &[u8]) -> [Vec<u8>; 3] {
        let site = self.house.site;
        let whole = site.qualify(address);
        match site.local(&whole) {
            _ if address.is_empty() => [b"local".to_vec(), Vec::new(), Vec::new()],
            Some(name) => [b"local".to_vec(), Vec::new(), name.to_vec()],
            None => {
                let at = whole.iter().rposition(|&b| b == b'@').map_or(whole.len(), |at| at + 1);
                [b"esmtp".to_vec(), [&whole[at..], b"."].concat(), whole]
            }
        }
    }
    /// RFC 3848.
    fn protocol(&self) -> &'static str {
        match (self.modern, self.link.is_secure()) {
            (true, true) if self.login.is_some() => "ESMTPSA",
            (true, true) => "ESMTPS",
            (true, false) => "ESMTP",
            (false, _) => "SMTP",
        }
    }

    /// Say no in the words of a filter. `given` is what it is about.
    fn deny(&mut self, reply: &Reply, given: &str) -> Step {
        if reply.code == 421 {
            return Err(End::Said(421, reply.text.replace('\n', " ")));
        }
        let mut lines: Vec<String> = reply.text.split('\n').map(String::from).collect();
        if let ([one], 500.., false) = (&mut lines[..], reply.code, given.is_empty()) {
            let (status, text) = one.split_once(' ').unwrap_or((one, ""));
            *one = format!("{status} {given}... {text}");
        }
        self.lines(reply.code, &lines)?;
        Ok(())
    }

    /// Tell the filters of the client.
    fn meet(&mut self) -> Step {
        let name = self.known();
        let far = self.house.ends.far;
        let address = self.peer.ip.map(|ip| match ip {
            IpAddr::V4(ip) => (false, far, ip.to_string()),
            IpAddr::V6(ip) => (true, far, format!("IPv6:{ip}")),
        });
        let address = address.as_ref().map(|(six, port, text)| (*six, *port, &text[..]));
        let verdict = self.ask(None, &About::default(), |all, look| all.connect(&name, address, look));
        self.bar(verdict)
    }
    /// The filters want nothing of this client if they say so.
    fn bar(&mut self, verdict: filter::Verdict) -> Step {
        if let filter::Verdict::No(reply) = verdict {
            let peer = self.peer.shown();
            self.log(&format!("refused by a filter: relay={peer}, reply={}", shown(&reply)));
            self.house.filters.take().close();
            if reply.code == 421 {
                return self.deny(&reply, "");
            }
            // This is not about one message.
            let text = reply.text.replace("5.7.1 Command rejected", "5.0.0 Command rejected");
            self.barred = Some(Reply { text, ..reply });
        }
        Ok(())
    }

    /// The message that the client began, if there is one, is over.
    fn drop_letter(&mut self) {
        if self.letter.take().is_some() {
            self.ask(None, &About::default(), |all, _| all.abort());
        }
    }

    /// The server takes this sender. The filters can still say no.
    fn begin(&mut self, mut letter: Letter, rest: &[u8]) -> Step {
        let sender = clean(&letter.sender);
        let words = spoken(rest, b"FROM:");
        match self.ask(Some(&letter), &About::default(), |all, look| all.mail(&words, look)) {
            filter::Verdict::No(reply) => {
                self.wrong += 1;
                return self.deny(&reply, &format!("<{sender}>"));
            }
            filter::Verdict::Discard => letter.dropped = true,
            filter::Verdict::Go => {}
        }
        self.letter = Some(letter);
        self.say(250, &format!("2.1.0 <{sender}>... Sender ok"))?;
        Ok(())
    }

    /// Answer with a refusal. Each one counts, so that nobody can go on with them for ever.
    fn refuse(&mut self, reply: &Reply) -> io::Result<()> {
        self.wrong += usize::from(matches!(reply.code, 500..=503));
        self.say(reply.code, &reply.text)
    }

    fn hello(&mut self, verb: &[u8], name: &[u8]) -> Step {
        let name = name.split(u8::is_ascii_whitespace).next().unwrap_or_default();
        let fine = |b: &u8| b.is_ascii_alphanumeric() || b"-._:[]".contains(b);
        if name.is_empty() || name.len() > 255 || !name.iter().all(fine) {
            self.wrong += 1;
            let verb = clean(verb);
            self.say(501, &format!("5.0.0 {verb} requires domain address"))?;
            return Ok(());
        }
        self.drop_letter();
        self.hello = Some(name.to_vec());
        self.modern = verb == b"EHLO";
        if self.barred.is_none() {
            let verdict = self.ask(None, &About::default(), |all, look| all.hello(name, look));
            self.bar(verdict)?;
        }
        let host = clean(&self.house.site.host);
        let mut lines = vec![format!("{host} Hello {}, pleased to meet you", self.peer.shown())];
        if self.modern {
            let rules = self.house.rules;
            lines.extend(["ENHANCEDSTATUSCODES", "PIPELINING", "8BITMIME"].map(String::from));
            lines.push(match rules.largest {
                0 => "SIZE".into(),
                most => format!("SIZE {most}"),
            });
            if !rules.privacy.no_receipts {
                lines.push("DSN".into());
            }
            if self.house.own.is_some() && !self.link.is_secure() {
                lines.push("STARTTLS".into());
            }
            let ways = &self.house.door.ways;
            // A password never goes over an open connection, and nobody is asked for one there.
            if self.link.is_secure() && self.login.is_none() && !ways.is_empty() {
                let ways: Vec<_> = ways.iter().map(|way| way.name()).collect();
                lines.push(format!("AUTH {}", ways.join(" ")));
            }
            lines.push("HELP".into());
        }
        self.lines(250, &lines)?;
        Ok(())
    }

    fn secure(&mut self, rest: &[u8]) -> Step {
        let Some(own) = self.house.own.clone().filter(|_| !self.link.is_secure()) else {
            self.wrong += 1;
            self.say(454, "4.3.3 TLS not available")?;
            return Ok(());
        };
        if !rest.is_empty() {
            self.wrong += 1;
            self.say(501, "5.5.2 Syntax error (no parameters allowed)")?;
            return Ok(());
        }
        // Whoever is between here and the client could have put a command before the first word
        // of TLS, and it would seem to come from the client.
        if self.link.is_ahead() {
            return Err(End::Said(421, "4.5.0 Data after STARTTLS".into()));
        }
        self.say(220, "2.0.0 Ready to start TLS")?;
        self.link.secure(own).map_err(|_| End::Gone)?;
        self.drop_letter();
        (self.hello, self.modern, self.letter) = (None, false, None);
        Ok(())
    }

    /// Whether this client may send to everybody.
    fn is_trusted(&self) -> bool {
        self.client == Ok(Verdict::Relay) || self.login.is_some()
    }

    /// AUTH (RFC 4954): the client proves who it is.
    fn login(&mut self, rest: &[u8]) -> Step {
        let door = &self.house.door;
        let mut words = rest.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
        let way = words.next().and_then(Way::of).filter(|way| door.ways.contains(way));
        let (first, more) = (words.next(), words.next());
        let first = match first {
            Some(b"=") => Some(Some(Vec::new())),
            Some(text) => decode(text).map(Some),
            None => Some(None),
        };
        let refusal = match (way, &first) {
            _ if door.ways.is_empty() => (503, "5.3.3 AUTH not available"),
            _ if !self.link.is_secure() => (504, "5.5.4 AUTH needs TLS: say STARTTLS first"),
            _ if self.hello.is_none() || !self.modern => (503, "5.0.0 Polite people say EHLO first"),
            _ if self.login.is_some() => (503, "5.5.0 Already Authenticated"),
            _ if self.letter.is_some() => (503, "5.5.0 AUTH not permitted during a mail transaction"),
            (None, _) => (504, "5.5.4 AUTH mechanism not available"),
            (_, None) => (501, "5.5.2 cannot decode the AUTH parameter"),
            _ if more.is_some() => (501, "5.5.2 Syntax error in AUTH"),
            _ => (0, ""),
        };
        let (Some(way), Some(mut first), (0, _)) = (way, first, refusal) else {
            self.wrong += usize::from(refusal.0 != 454);
            self.say(refusal.0, refusal.1)?;
            return Ok(());
        };
        let mut guard = self.house.door.guard.take();
        let gone = || io::Error::other("nobody hears logins");
        let mut answer = guard.as_mut().map_or_else(|| Err(gone()), |guard| guard.begin(way));
        let mut text = Vec::new();
        loop {
            let ask = match answer {
                Ok(Answer::Ask(ask)) => ask,
                Ok(Answer::Done(name)) => {
                    self.way = way.name();
                    let (way, peer) = (way.name(), self.peer.shown());
                    self.log(&format!("login: user={}, mech={way}, relay={peer}", clean(name.as_bytes())));
                    self.login = Some(name);
                    self.say(235, "2.7.0 Authentication successful")?;
                    return Ok(());
                }
                Ok(Answer::No) => {
                    self.say(535, "5.7.8 Authentication failed")?;
                    break;
                }
                Ok(Answer::Never) => {
                    self.say(535, "5.7.8 Authentication failed")?;
                    return Err(End::Said(421, OVER.into()));
                }
                Ok(Answer::Held) => {
                    self.wrong += 1;
                    self.say(454, "4.7.0 Too many failed logins, try again later")?;
                    break;
                }
                Ok(Answer::Damaged) => {
                    self.wrong += 1;
                    self.say(501, "5.5.2 Authentication exchange is damaged")?;
                    break;
                }
                Err(e) => {
                    self.log(&format!("no logins: {}", bu_diag::file_error(&e)));
                    self.wrong += 1;
                    self.say(454, "4.7.0 Temporary authentication failure")?;
                    return Ok(());
                }
            };
            let said = match first.take() {
                Some(first) => first,
                None => {
                    write!(self.link, "334 {}\r\n", base64(&ask))?;
                    if !crate::link::line(self.link, self.peer.ip.is_some(), logins::LONGEST, &mut text)? {
                        return Err(End::Said(500, "5.5.6 Authentication exchange line is too long".into()));
                    }
                    let said = if text == b"*" { None } else { decode(&text) };
                    let Some(said) = said else {
                        let why = if text == b"*" { "5.0.0 AUTH aborted" } else { "5.5.2 cannot decode the AUTH response" };
                        self.wrong += 1;
                        // After a name this counts like a wrong password.
                        if guard.as_mut().map_or_else(|| Err(gone()), Guard::cancel)? == Answer::Never {
                            self.say(501, why)?;
                            return Err(End::Said(421, OVER.into()));
                        }
                        self.say(501, why)?;
                        break;
                    };
                    said
                }
            };
            answer = guard.as_mut().map_or_else(|| Err(gone()), |guard| guard.answer(&said));
        }
        self.house.door.guard.replace(guard);
        Ok(())
    }

    fn mail(&mut self, rest: &[u8]) -> Result<Letter, Reply> {
        let rules = self.house.rules;
        if self.hello.is_none() && rules.privacy.hello {
            return Err(no(503, "5.0.0 Polite people say HELO first"));
        }
        if self.letter.is_some() {
            return Err(no(503, "5.5.0 Sender already specified"));
        }
        if self.house.door.closed && self.login.is_none() {
            return Err(no(530, "5.7.0 Authentication required"));
        }
        let (address, words) = path(rest, b"FROM:")?;
        let mut letter = Letter {
            id: String::new(),
            sender: address,
            recipients: Vec::new(),
            headers: None,
            key: Vec::new(),
            discard: false,
            dropped: false,
            bad: 0,
            known: None,
        };
        letter.id = queue::id(seconds()).map_err(|e| no(451, &format!("4.3.0 {}", bu_diag::file_error(&e))))?;
        let mut size = 0;
        for word in words {
            let (name, value) = pair(word);
            match name.as_slice() {
                b"SIZE" => {
                    let number = std::str::from_utf8(value).ok().and_then(|v| v.parse::<u64>().ok());
                    let odd = || no(501, "5.5.4 Syntax error in the SIZE parameter");
                    size = number.ok_or_else(odd)?;
                }
                b"BODY" if [&b"7BIT"[..], b"8BITMIME"].contains(&&value.to_ascii_uppercase()[..]) => {}
                b"BODY" => {
                    let text = format!("5.5.4 Unknown BODY type {}", clean(value));
                    return Err(no(501, &text));
                }
                b"RET" | b"ENVID" if !rules.privacy.no_receipts => letter.wish(&name, value)?,
                // Who logged in where the message came from (RFC 4954, section 5). Nothing here
                // depends on it, and it goes no further.
                b"AUTH" if !self.house.door.ways.is_empty() && self.link.is_secure() => {
                    if value != b"<>" && (value.is_empty() || !options::xtext(value)) {
                        return Err(no(501, "5.5.4 Syntax error in AUTH parameter value"));
                    }
                }
                _ => return Err(unknown(&name)),
            }
        }
        if rules.largest > 0 && size > rules.largest {
            let most = rules.largest;
            let text = format!("5.2.3 Message size exceeds fixed maximum message size ({most})");
            return Err(no(552, &text));
        }
        if !self.has_room(size) {
            let text = "4.4.5 Insufficient disk space; try again later";
            return Err(no(452, text));
        }
        Ok(letter)
    }

    fn has_room(&self, size: u64) -> bool {
        // A file system that does not tell has room.
        bu_sys::statfs(&self.house.queue.directory).map_or(true, |disk| {
            let unit = disk.f_frsize.max(1).unsigned_abs();
            disk.f_bavail >= self.house.rules.free.saturating_add(size / unit)
        })
    }

    fn recipient(&mut self, rest: &[u8]) -> Step {
        let Some(mut letter) = self.letter.take() else {
            self.wrong += 1;
            self.say(503, "5.0.0 Need MAIL before RCPT")?;
            return Ok(());
        };
        let given = clean(rest.splitn(2, |&b| b == b':').nth(1).unwrap_or(rest).trim_ascii());
        let given = given.split(' ').next().unwrap_or_default().to_string();
        let before = letter.recipients.len();
        let mut done = self.add(&mut letter, rest);
        let words = spoken(rest, b"TO:");
        if !words.is_empty() && !letter.dropped && done.as_ref().map_or_else(|reply| reply.code == 550, |()| true) {
            let address = words[0][1..words[0].len() - 1].to_vec();
            let mut to = self.mailer(&address);
            if done.is_err() {
                letter.bad += 1;
                to[0] = b"error".to_vec();
            }
            let about = About { to: Some(to), ..About::default() };
            match self.ask(Some(&letter), &about, |all, look| all.recipient(&words, done.is_ok(), look)) {
                filter::Verdict::No(reply) if reply.code == 421 => return self.deny(&reply, ""),
                filter::Verdict::No(reply) => {
                    letter.recipients.truncate(before);
                    done = Err(reply);
                }
                filter::Verdict::Discard => letter.dropped = true,
                filter::Verdict::Go => {}
            }
        }
        self.letter = Some(letter);
        match done {
            Ok(()) => self.say(250, &format!("2.1.5 {given}... Recipient ok"))?,
            Err(reply) => {
                let peer = self.peer.shown();
                self.log(&format!("refused: to={given}, relay={peer}, reply={}", shown(&reply)));
                self.strangers += 1;
                if self.strangers > self.house.rules.wrong {
                    // Whoever tries many names gets few answers.
                    self.link.flush()?;
                    std::thread::sleep(Duration::from_secs(1));
                }
                if self.strangers > 1000 {
                    return Err(End::Said(421, "4.7.0 Too many wrong recipients".into()));
                }
                self.deny(&reply, &given)?;
            }
        }
        Ok(())
    }

    /// Add a recipient, if this server takes mail from this client for it.
    fn add(&mut self, letter: &mut Letter, rest: &[u8]) -> Result<(), Reply> {
        let (rules, site) = (self.house.rules, self.house.site);
        if letter.recipients.len() >= rules.recipients {
            return Err(no(452, "4.5.3 Too many recipients"));
        }
        let (address, words) = path(rest, b"TO:")?;
        if address.is_empty() {
            return Err(no(553, "5.1.3 User address required"));
        }
        let (notify, original) = wishes(&words, !rules.privacy.no_receipts)?;
        let address = self.near(address);
        // The one who looks after the mail hears everybody (RFC 5321, section 4.5.1).
        let local = site.local(&address);
        let post = local.is_some_and(|name| name.eq_ignore_ascii_case(b"postmaster"));
        let is_local = local.is_some();
        let address = self.owner(&address)?;
        let mut keep = true;
        if !post {
            keep = self.lets(letter, &address, is_local)?;
            if keep {
                site.takes(&address)?;
            }
        }
        let recipient = Recipient {
            notify,
            original,
            ..Recipient::new(address, false)
        };
        let same = |other: &Recipient| site.same(&other.address, &recipient.address);
        if keep && !letter.recipients.iter().any(same) {
            letter.recipients.push(recipient);
        } else if !keep {
            // Nobody hears of it, and nobody gets it.
            letter.discard |= letter.recipients.is_empty();
        }
        Ok(())
    }

    /// Whether this client may send to this address from this sender. False means that the message
    /// is to be forgotten.
    fn lets(&mut self, letter: &mut Letter, to: &[u8], local: bool) -> Result<bool, Reply> {
        let policy = self.house.policy.as_ref().map_err(Clone::clone)?;
        let client = self.client.clone()?;
        let mut keep = true;
        for found in [Some(client.clone()), policy.sender(&letter.sender)].into_iter().flatten() {
            match found {
                Verdict::Refuse(reply) => return Err(reply),
                Verdict::Discard => keep = false,
                Verdict::Fine | Verdict::Relay => {}
            }
        }
        let wanted = policy.recipient(to);
        match &wanted {
            Some(Verdict::Refuse(reply)) => return Err(reply.clone()),
            Some(Verdict::Discard) => keep = false,
            _ => {}
        }
        if client == Verdict::Relay || self.login.is_some() {
            return Ok(keep);
        }
        // Another server could read a way to somebody else in the name, and this one would have
        // opened that way for a stranger.
        let at = to.iter().rposition(|&b| b == b'@').unwrap_or(to.len());
        let odd = to[..at].iter().any(|b| b"%!@".contains(b));
        // A line of virtusertable can take such a name to another domain.
        let led = local && odd && self.house.site.stands_for(to);
        if led || !local && (odd || wanted != Some(Verdict::Relay)) {
            let text = match self.peer.ip.filter(|_| self.peer.name.is_some() && !self.peer.sure) {
                Some(ip) => format!("5.7.1 Relaying denied. IP name possibly forged {}", literal(ip)),
                None => "5.7.1 Relaying denied".into(),
            };
            return Err(no(550, &text));
        }
        let site = self.house.site;
        letter.known.get_or_insert_with(|| real(site, &letter.sender)).clone()?;
        Ok(keep)
    }

    fn data(&mut self) -> Step {
        let Some(mut letter) = self.letter.take() else {
            self.wrong += 1;
            self.say(503, "5.0.0 Need MAIL command")?;
            return Ok(());
        };
        if letter.recipients.is_empty() && !letter.discard && !letter.dropped {
            self.letter = Some(letter);
            self.wrong += 1;
            self.say(503, "5.0.0 Need RCPT (recipient)")?;
            return Ok(());
        }
        if !letter.dropped {
            match self.ask(Some(&letter), &About::default(), |all, look| all.data(look)) {
                filter::Verdict::No(reply) => {
                    self.wrong += 1;
                    return self.deny(&reply, "");
                }
                filter::Verdict::Discard => letter.dropped = true,
                filter::Verdict::Go => {}
            }
        }
        self.say(354, "End data with <CR><LF>.<CR><LF>")?;
        self.link.flush()?;
        self.link.limit = self.house.rules.block;
        let taken = self.take(letter)?;
        // Whoever did not hear the end of it hears that there is none.
        self.ask(None, &About::default(), |all, _| all.abort());
        match taken {
            Ok(id) => {
                self.link.end = Instant::now() + STAY;
                self.say(250, &format!("2.0.0 {id} Message accepted for delivery"))?;
            }
            Err(reply) => {
                let peer = self.peer.shown();
                self.log(&format!("refused: relay={peer}, reply={}", shown(&reply)));
                self.deny(&reply, "")?;
            }
        }
        Ok(())
    }

    /// Read the message to its end, and put it into the queue.
    fn take(&mut self, mut letter: Letter) -> Result<Result<String, Reply>, End> {
        let (rules, site) = (self.house.rules, self.house.site);
        letter.sender = site.qualify(&letter.sender);
        let strict = self.peer.ip.is_some();
        let created = seconds();
        let id = letter.id.clone();
        let way = self.protocol();
        let most = match rules.largest {
            0 => u64::MAX,
            most => most,
        };
        let trusted = self.is_trusted();
        let mut refused = None;
        let mut body = Body::new(&mut *self.link, strict);
        let head = body.header()?;
        let mail = match &head {
            None => Err("5.6.0 Headers too large"),
            Some(head) => {
                message::parse(&mut &head[..], Vec::new(), false, true)
                    .map_err(|_| "5.6.0 a line of the header is too long")
            }
        };
        let mut text = Vec::new();
        let mut mail = match mail {
            Ok(mail) => mail,
            Err(why) => {
                while body.next(&mut text)? {}
                return Ok(Err(no(552, why)));
            }
        };
        let hops = mail.count(b"received");
        let renamed = mail.rename(&site.tables, &site.host);
        // Only the names of this host's own users go without a domain.
        if trusted {
            mail.complete(&site.host);
        }
        let from = match (&self.peer.user, &self.hello) {
            (Some(user), _) => [b"(from ", &user[..], b"@localhost)"].concat(),
            (None, hello) => {
                let hello = hello.as_deref().unwrap_or(b"unknown");
                [b"from ", hello, b" (", self.peer.shown().as_bytes(), b")"].concat()
            }
        };
        let sender = site.tables.sender(&letter.sender, &site.host);
        let renamed = renamed.and_then(|()| Ok(sender?.unwrap_or_else(|| letter.sender.clone())));
        let shown = renamed.as_ref().unwrap_or(&letter.sender);
        let added = fields(&site.host, (&letter, shown), &mail, &from, way, &id, created)?;
        let head = head.unwrap_or_default();
        // A body without an empty line before it starts with the last line of this.
        let line = head.strip_suffix(b"\n").unwrap_or(&head);
        let start = match mail.first {
            Some(_) => line.iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1),
            None => head.len(),
        };
        let mut size = head.len() as u64;
        let mut ended = Ok(());
        let headers = mail.headers.into_iter().map(|field| Field::new(field, false));
        let mut fields: Vec<Field> = added.into_iter().map(|field| Field::new(field, true)).chain(headers).collect();
        let top = top(&fields);
        let saved = Saved::new(false, |out| {
            out.write_all(&top)?;
            out.write_all(&head[start..])?;
            loop {
                match body.next(&mut text) {
                    Ok(true) => {}
                    Ok(false) => return Ok(()),
                    Err(trouble) => {
                        ended = Err(End::from(trouble));
                        return Ok(());
                    }
                }
                size += text.len() as u64;
                if size > most {
                    return Ok(());
                }
                out.write_all(&text)?;
            }
        });
        ended?;
        if size > most {
            let text = format!("5.2.3 Message exceeds maximum fixed size ({most})");
            refused = Some(no(552, &text));
        }
        // What the disk does not hold still has to be read before the client hears of it.
        while body.next(&mut text)? {}
        let mut saved = match saved {
            _ if refused.is_some() => return Ok(refused.map_or(Ok(id), Err)),
            Ok(saved) => saved,
            Err(e) => {
                let why = bu_diag::file_error(&e);
                return Ok(Err(no(452, &format!("4.3.1 the message cannot be kept: {why}"))));
            }
        };
        if let Err(reply) = renamed {
            return Ok(Err(reply));
        }
        if hops > rules.hops {
            return Ok(Err(no(554, &format!("5.4.6 Too many hops {hops} ({} max)", rules.hops))));
        }
        let mut held = None;
        if !letter.dropped && !letter.recipients.is_empty() {
            let filtered = self.filter(&mut letter, &mut fields, saved, top.len() as u64, (size, most));
            match filtered {
                Ok((text, reason)) => (saved, held) = (text, reason),
                Err(reply) => return Ok(Err(reply)),
            }
        }
        let (from, peer) = (clean(&letter.sender), self.peer.shown());
        let count = letter.recipients.len();
        let user = self.login.as_ref().map(|name| format!(", user={}", clean(name.as_bytes())));
        let user = user.unwrap_or_default();
        self.log(&format!("{id}: from=<{from}>, size={size}, nrcpts={count}, relay={peer}{user}"));
        if letter.recipients.is_empty() || letter.dropped {
            let why = match (letter.dropped, letter.discard) {
                (true, _) => " by a filter",
                (_, true) => "",
                _ => ", because a filter removed each recipient",
            };
            self.log(&format!("{id}: discarded{why}"));
            return Ok(Ok(id));
        }
        if let Some(reason) = &held {
            self.log(&format!("{id}: quarantine={}", clean(reason.as_bytes())));
        }
        let envelope = Envelope {
            id: id.clone(),
            created,
            sender: letter.sender,
            recipients: letter.recipients,
            had: Had::default(),
            notify: None,
            headers: letter.headers,
            key: letter.key,
            errors: b'm',
            reason: String::new(),
            warned: false,
            owed: Vec::new(),
            held,
            unnamed: None,
        };
        let kept = self.house.queue.keep(&envelope, &mut saved).and_then(|()| (self.house.accepted)(&id));
        Ok(match kept {
            Ok(()) => Ok(id),
            Err(e) => {
                let why = bu_diag::file_error(&e);
                self.log(&format!("{id}: the message cannot be kept: {why}"));
                Err(no(451, "4.3.0 the message cannot be kept"))
            }
        })
    }

    /// Give the message to each filter, and do what they want. `start` is where its text begins. The
    /// answer has the message again, and why it is to be held, if it is.
    fn filter(
        &mut self,
        letter: &mut Letter,
        fields: &mut Vec<Field>,
        mut text: Saved,
        mut start: u64,
        (size, most): (u64, u64),
    ) -> Result<(Saved, Option<String>), Reply> {
        let count = self.house.filters.borrow().count();
        let (mut touched, mut held) = (false, None);
        for at in 0..count {
            let name = b"message-id:";
            let key = fields.iter().find(|field| field.text.get(..name.len()).is_some_and(|head| head.eq_ignore_ascii_case(name)));
            let key = key.map(|field| field.text[name.len()..].trim_ascii().to_vec());
            let about = About { key, size: Some(size), to: None };
            let (verdict, work) = self.ask(Some(letter), &about, |all, look| all.message(at, fields, (&mut text, start), most, look));
            match verdict {
                filter::Verdict::Go => {}
                filter::Verdict::No(reply) => return Err(reply),
                filter::Verdict::Discard => {
                    letter.dropped = true;
                    return Ok((text, None));
                }
            }
            if let Some(body) = work.body {
                (text, start, touched) = (body, 0, true);
            }
            let (name, blanks) = self.house.filters.borrow().known(at);
            touched |= work.changes.iter().any(|change| matches!(change, Change::Add(..) | Change::Set(..)));
            match self.changed(letter, fields, &work.changes, blanks) {
                Ok((new, header, reason)) => {
                    (*letter, *fields) = (new, header);
                    held = reason.or(held);
                }
                Err((reply, why)) => {
                    let id = &letter.id;
                    self.log(&format!("{id}: filter {name}: a change cannot be made: {why}"));
                    return Err(reply);
                }
            }
        }
        if touched {
            if !filter::fits(fields) {
                return Err(no(552, "5.6.0 Headers too large"));
            }
            let top = top(fields);
            let whole = Saved::new(false, |out| {
                out.write_all(&top)?;
                text.rest(start, out)
            });
            text = whole.map_err(|e| no(452, &format!("4.3.1 the message cannot be kept: {}", bu_diag::file_error(&e))))?;
        }
        Ok((text, held))
    }
    /// The letter and its header after all that one filter wants, and why it is to be held. When one of
    /// the changes cannot be made, none is, and the client keeps the message: nobody would have one whose
    /// new recipient is none. The error is what the client hears, and what the log says.
    fn changed(
        &self,
        letter: &Letter,
        fields: &[Field],
        changes: &[Change],
        blanks: bool,
    ) -> Result<(Letter, Vec<Field>, Option<String>), (Reply, String)> {
        let (mut letter, mut fields, mut held) = (letter.clone(), fields.to_vec(), None);
        // The client did not name this address, so it keeps the message until the filter is repaired.
        let named = |address: &[u8], reply: Reply| {
            let address = clean(&address[..address.len().min(300)]);
            let why = format!("{address}: {}", shown(&reply));
            (if reply.later() { reply } else { unable("a wrong address") }, why)
        };
        for change in changes {
            match change {
                Change::Add(..) | Change::Set(..) => {
                    if !filter::alter(&mut fields, change, blanks) {
                        let why = "a field without a right name";
                        return Err((unable(why), why.into()));
                    }
                }
                Change::To(address, words) => {
                    self.more(&mut letter, address, words).map_err(|reply| named(address, reply))?;
                }
                Change::NotTo(address) => {
                    let gone = bare(address).and_then(|gone| self.owner(&self.near(gone)));
                    let gone = gone.map_err(|reply| named(address, reply))?;
                    let before = letter.recipients.len();
                    letter.recipients.retain(|to| !self.house.site.same(&to.address, &gone));
                    if letter.recipients.len() == before {
                        let gone = clean(&gone);
                        self.log(&format!("{}: a filter removes {gone}, which is no recipient", letter.id));
                    }
                }
                Change::From(address, words) => {
                    self.other(&mut letter, address, words).map_err(|reply| named(address, reply))?;
                }
                Change::Hold(reason) => held = Some(reason.clone()),
            }
        }
        fields.retain(|field| !field.gone);
        Ok((letter, fields, held))
    }
    /// The address of this host that the client reached is this host.
    fn near(&self, address: Vec<u8>) -> Vec<u8> {
        let near = self.house.near.map(|ip| format!("@{}", literal(ip)).to_ascii_lowercase().into_bytes());
        match near.and_then(|near| address.to_ascii_lowercase().strip_suffix(&near[..]).map(<[u8]>::len)) {
            Some(size) => [&address[..=size], &self.house.site.host].concat(),
            None => address,
        }
    }
    /// The address of this host's own that stands for this one.
    fn owner(&self, address: &[u8]) -> Result<Vec<u8>, Reply> {
        let site = self.house.site;
        let whole = site.qualify(address);
        if site.local(address).is_some_and(|name| name.eq_ignore_ascii_case(b"postmaster")) {
            match site.takes(&whole) {
                Err(reply) if reply.later() => return Err(reply),
                Err(_) => return Ok(site.qualify(b"root")),
                Ok(()) => {}
            }
        }
        Ok(whole)
    }
    /// A filter adds a recipient, which may be anybody.
    fn more(&self, letter: &mut Letter, address: &[u8], words: &[u8]) -> Result<(), Reply> {
        let address = self.owner(&self.near(bare(address)?))?;
        if address.is_empty() {
            return Err(no(553, "5.1.3 User address required"));
        }
        self.house.site.takes(&address)?;
        let words: Words<'_> = words.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()).collect();
        let (notify, original) = wishes(&words, true).map_err(|reply| unable(&reply.text))?;
        if !letter.recipients.iter().any(|to| self.house.site.same(&to.address, &address)) {
            letter.recipients.push(Recipient { notify, original, ..Recipient::new(address, false) });
        }
        Ok(())
    }
    /// A filter names another sender.
    fn other(&self, letter: &mut Letter, address: &[u8], words: &[u8]) -> Result<(), Reply> {
        letter.sender = self.house.site.qualify(&bare(address)?);
        for word in words.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()) {
            let (name, value) = pair(word);
            // The others say how the message came, which is over.
            if matches!(&name[..], b"RET" | b"ENVID") {
                letter.wish(&name, value).map_err(|reply| unable(&reply.text))?;
            }
        }
        Ok(())
    }

    fn verify(&mut self, name: &[u8]) -> Step {
        let site = self.house.site;
        let near = self.is_trusted() && !self.house.rules.privacy.no_verify;
        let given = clean(name);
        let Ok((address, _)) = path(name, b"") else {
            self.wrong += 1;
            self.say(553, &format!("5.1.3 {given}... a wrong address"))?;
            return Ok(());
        };
        let full = clean(&site.qualify(&address));
        match site.local(&address) {
            Some(_) if near => match site.takes(&site.qualify(&address)) {
                Ok(()) => self.say(250, &format!("2.1.5 <{full}>"))?,
                Err(reply) if reply.later() => self.refuse(&reply)?,
                Err(_) => self.say(550, &format!("5.1.1 {given}... User unknown"))?,
            },
            None if near => self.say(252, &format!("2.1.5 <{full}>"))?,
            // The names of this host are nobody else's business.
            _ => self.say(252, "2.5.2 Cannot VRFY user; try RCPT to attempt delivery")?,
        }
        Ok(())
    }
}

/// The header as the queue has it, with the empty line after it.
fn top(fields: &[Field]) -> Vec<u8> {
    let mut out = Vec::new();
    for field in fields {
        for part in field.text.split(|&b| b == b'\n') {
            out.extend(part.strip_suffix(b"\r").unwrap_or(part));
            out.push(b'\n');
        }
    }
    out.push(b'\n');
    out
}
/// The address that a filter names, in angle brackets or without them.
fn bare(text: &[u8]) -> Result<Vec<u8>, Reply> {
    let text = text.trim_ascii();
    address(text.strip_prefix(b"<").and_then(|text| text.strip_suffix(b">")).unwrap_or(text))
}

/// The fields that this server puts before the others.
fn fields(
    host: &[u8],
    (letter, sender): (&Letter, &[u8]),
    mail: &message::Message,
    from: &[u8],
    way: &str,
    id: &str,
    created: i64,
) -> io::Result<Vec<Vec<u8>>> {
    let date = moment(created, DATE, false)?;
    let version = env!("CARGO_PKG_VERSION");
    let to = match &letter.recipients[..] {
        [one] => [b"\r\n\tfor <", &one.address[..], b">; "].concat(),
        _ => b";\r\n\t".to_vec(),
    };
    let by = format!(" (Wonderland {version}) with {way} id {id}");
    let received = [
        b"Received: ",
        from,
        b"\r\n\tby ",
        host,
        by.as_bytes(),
        &to,
        date.as_bytes(),
    ];
    let mut added = vec![received.concat()];
    if !mail.has(b"date") {
        added.push(format!("Date: {date}").into_bytes());
    }
    if !mail.has(b"from") {
        let from = match sender {
            b"" => b"MAILER-DAEMON",
            sender => sender,
        };
        added.push([b"From: ", from].concat());
    }
    if !mail.has(b"message-id") {
        let stamp = moment(created, "%Y%m%d%H%M", true)?;
        added.push(format!("Message-Id: <{stamp}.{id}@{}>", clean(host)).into_bytes());
    }
    Ok(added)
}

/// Whether a report could reach the sender, as far as the name servers know.
fn real(site: &Site, sender: &[u8]) -> Result<(), Reply> {
    if sender.is_empty() {
        return Ok(());
    }
    let at = sender.iter().rposition(|&b| b == b'@');
    let domain = at.map_or(&b""[..], |at| &sender[at + 1..]);
    if site.is_own(domain) || domain.starts_with(b"[") {
        return Ok(());
    }
    if !domain.contains(&b'.') {
        let text = format!("5.5.4 Domain name required for sender address {}", clean(sender));
        return Err(no(553, &text));
    }
    let mut unknown = false;
    for kind in [15, 1, 28] {
        match exchange::ask(domain, kind) {
            Ok(Said::Found(records)) if !records.is_empty() => return Ok(()),
            Ok(Said::Found(_)) => {}
            Ok(Said::Nobody) => break,
            Err(_) => {
                unknown = true;
                break;
            }
        }
    }
    Err(if unknown {
        no(451, &format!("4.1.8 Domain of sender address {} does not resolve", clean(sender)))
    } else {
        no(553, &format!("5.1.8 Domain of sender address {} does not exist", clean(sender)))
    })
}

/// What a client says in a login. Nothing but Base64 is left out of account (RFC 4954, section 4).
fn decode(text: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(text).ok().filter(|text| !text.contains(char::is_whitespace))?;
    unbase64(text)
}

/// Text of the client for a reply or the log, where only printable characters stay.
fn clean(text: &[u8]) -> String {
    text.iter().map(|&b| if matches!(b, b' '..=b'~') { char::from(b) } else { '?' }).collect()
}
fn no(code: u16, text: &str) -> Reply {
    Reply {
        code,
        text: text.into(),
        remote: false,
    }
}
/// What a client hears when a filter wants what cannot be done. The client did nothing wrong.
fn unable(why: &str) -> Reply {
    no(451, &format!("4.3.0 a filter wants what cannot be done: {why}"))
}
fn unknown(name: &[u8]) -> Reply {
    no(555, &format!("5.5.4 {} parameter unrecognized", clean(name)))
}

/// A reply that can have several lines, for the log.
fn shown(reply: &Reply) -> String {
    clean(format!("{} {}", reply.code, reply.text.replace('\n', " / ")).as_bytes())
}

/// What a sender wants to hear of a recipient (RFC 3461, section 4).
fn wishes(words: &[&[u8]], known: bool) -> Result<(Option<String>, Option<Vec<u8>>), Reply> {
    let (mut notify, mut original) = (None, None);
    for word in words {
        let (name, value) = pair(word);
        match name.as_slice() {
            b"NOTIFY" if known => {
                let wrong = |_| {
                    let text = format!("5.5.4 Bad argument \"{}\" to NOTIFY", clean(value));
                    no(501, &text)
                };
                notify = Some(options::notify(value).map_err(wrong)?);
            }
            b"ORCPT" if known => {
                if !options::original(value) {
                    let text = "5.5.4 Syntax error in ORCPT parameter value";
                    return Err(no(501, text));
                }
                original = Some(value.to_vec());
            }
            _ => return Err(unknown(&name)),
        }
    }
    Ok((notify, original))
}

/// The address of MAIL or RCPT and its parameters, as the filters get them, or nothing if they are
/// wrong.
fn spoken(rest: &[u8], tag: &[u8]) -> Vec<Vec<u8>> {
    let Ok((address, words)) = path(rest, tag) else {
        return Vec::new();
    };
    let mut out = vec![[b"<", &address[..], b">"].concat()];
    out.extend(words.into_iter().map(<[u8]>::to_vec));
    out
}

/// A parameter of MAIL or RCPT: its name in capitals, and its value.
fn pair(word: &[u8]) -> (Vec<u8>, &[u8]) {
    let end = word.iter().position(|&b| b == b'=').unwrap_or(word.len());
    (word[..end].to_ascii_uppercase(), word.get(end + 1..).unwrap_or_default())
}

type Words<'a> = Vec<&'a [u8]>;

/// The address behind `tag`, and the parameters that follow it. The address has only what an
/// address can have, so nothing of it can pass for a file, a program, or an option anywhere.
fn path<'a>(text: &'a [u8], tag: &[u8]) -> Result<(Vec<u8>, Words<'a>), Reply> {
    let wrong = || {
        let text = format!("5.5.2 Syntax error in parameters scanning \"{}\"", clean(text));
        no(501, &text)
    };
    let head = text.get(..tag.len()).filter(|head| head.eq_ignore_ascii_case(tag));
    head.ok_or_else(wrong)?;
    let rest = text[tag.len()..].trim_ascii_start();
    let (inner, rest) = match rest.strip_prefix(b"<") {
        Some(rest) => {
            let mut quoted = false;
            let mut escaped = false;
            let end = rest.iter().position(|&b| {
                if escaped {
                    escaped = false;
                } else if quoted && b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    quoted = !quoted;
                }
                b == b'>' && !quoted
            });
            let end = end.ok_or_else(wrong)?;
            (&rest[..end], &rest[end + 1..])
        }
        None => rest.split_at(rest.iter().position(u8::is_ascii_whitespace).unwrap_or(rest.len())),
    };
    if !rest.is_empty() && !rest[0].is_ascii_whitespace() {
        return Err(wrong());
    }
    let words = rest.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
    Ok((address(inner)?, words.collect()))
}

fn address(text: &[u8]) -> Result<Vec<u8>, Reply> {
    let mut text = text;
    if text.is_empty() {
        return Ok(Vec::new());
    }
    if text.len() > 254 {
        return Err(no(553, "5.1.3 the address is too long"));
    }
    if !text.is_ascii() {
        return Err(no(553, "5.6.7 only ASCII is an address here"));
    }
    if text.starts_with(b"@") {
        // A way that somebody chose long ago (RFC 5321, appendix C).
        let end = text.iter().position(|&b| b == b':');
        text = &text[end.map_or(text.len(), |at| at + 1)..];
    }
    let special = text.strip_prefix(b"\"").unwrap_or(text);
    match special.first() {
        Some(b'|') => return Err(no(550, "5.7.1 Cannot mail directly to programs")),
        Some(b'/') => return Err(no(550, "5.7.1 Cannot mail directly to files")),
        _ => {}
    }
    let wrong = || no(553, "5.1.3 a wrong address");
    let atom = |b: &u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~.".contains(b);
    let end = if text.starts_with(b"\"") {
        let mut escaped = false;
        let close = text[1..].iter().position(|&b| {
            let end = b == b'"' && !escaped;
            escaped = b == b'\\' && !escaped;
            end
        });
        close.ok_or_else(wrong)? + 2
    } else {
        text.iter().position(|b| !atom(b)).unwrap_or(text.len())
    };
    let (local, domain) = text.split_at(end);
    if local.is_empty() || local == b"\"\"" || !local.iter().all(|b| matches!(b, b' '..=b'~')) {
        return Err(wrong());
    }
    let domain = match domain {
        b"" => return Ok(local.to_vec()),
        [b'@', domain @ ..] => domain,
        _ => return Err(wrong()),
    };
    let literal = domain.strip_prefix(b"[").and_then(|d| d.strip_suffix(b"]"));
    let fine = match literal {
        Some(ip) => ip.iter().all(|b| b.is_ascii_alphanumeric() || b".:".contains(b)),
        None => exchange::is_domain(domain),
    };
    if !fine {
        return Err(wrong());
    }
    Ok([local, b"@", domain.strip_suffix(b".").unwrap_or(domain)].concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn addresses_of_commands() {
        let read = |text: &str| {
            let found = path(text.as_bytes(), b"TO:");
            found
                .map(|(a, w)| format!("{} {}", String::from_utf8(a).unwrap(), w.len()))
                .map_err(|reply| reply.code)
        };
        assert_eq!(read("TO:<a@b.example> NOTIFY=NEVER X").unwrap(), "a@b.example 2");
        assert_eq!(read("to: a+b@b.example.").unwrap(), "a+b@b.example 0");
        assert_eq!(read("TO:<>").unwrap(), " 0");
        assert_eq!(read("TO:<\"a > b\"@b.example>").unwrap(), "\"a > b\"@b.example 0");
        assert_eq!(read("TO:<@x.example,@y.example:a@b.example>").unwrap(), "a@b.example 0");
        assert_eq!(read("TO:<a@[192.0.2.1]>").unwrap(), "a@[192.0.2.1] 0");
        for (text, code) in [
            ("FROM:<a>", 501),
            ("TO:<a", 501),
            ("TO:<a>x", 501),
            ("TO:<|sh>", 550),
            ("TO:<\"|sh\">", 550),
            ("TO:</etc/passwd>", 550),
            ("TO:<\\a>", 553),
            ("TO:<a b@c>", 553),
            ("TO:<a@>", 553),
            ("TO:<a@-c.example>", 553),
            ("TO:<a@b@c>", 553),
            ("TO:<a@b.example,c@d.example>", 553),
            ("TO:<\"a@b>", 501),
            ("TO:<\u{e9}@b.example>", 553),
        ] {
            assert_eq!(read(text), Err(code), "{text}");
        }
    }
    /// Hold a conversation with a client at this address. The answer is what the server said,
    /// and how many messages came into the queue.
    fn hold(ip: &str, said: &[u8], name: &str) -> (String, usize) {
        hold_with(ip, said, name, Filters::default())
    }
    fn hold_with(ip: &str, said: &[u8], name: &str, filters: Filters) -> (String, usize) {
        let (got, queue) = hold_and_see(ip, said, name, filters);
        (got, queue.len())
    }
    fn hold_and_see(ip: &str, said: &[u8], name: &str, filters: Filters) -> (String, Vec<Envelope>) {
        use std::{io::Read, os::unix::net::UnixStream};
        let folder = std::env::temp_dir().join(format!("sendmail-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (mut near, far) = UnixStream::pair().unwrap();
        let said = said.to_vec();
        let client = std::thread::spawn(move || {
            let mut other = near.try_clone().unwrap();
            let sender = std::thread::spawn(move || {
                let _ = other.write_all(&said);
                let _ = other.shutdown(std::net::Shutdown::Write);
            });
            let mut got = Vec::new();
            near.read_to_end(&mut got).unwrap();
            sender.join().unwrap();
            String::from_utf8(got).unwrap()
        });
        let rules = Rules {
            free: 0,
            largest: 3000,
            wrong: usize::MAX,
            ..Rules::default()
        };
        let empty = folder.join("aliases");
        std::fs::write(&empty, "ann: /dev/null\n").unwrap();
        let queue = Queue {
            directory: folder.clone(),
        };
        let table = folder.join("table");
        let lines = "ann@virt.example\tann\n@virt.example\t%1@far.example\nno@own.example\terror:5.7.0:550 not here\n\
            @own.example\t%1@far.example\n@same.example\t%1\n";
        std::fs::write(&table, lines).unwrap();
        let mut settings = Settings::default();
        settings.names.names = vec![b"own.example".to_vec(), b"same.example".to_vec()];
        settings.hosts.names = vec![b"virt.example".to_vec()];
        settings.tables[1] = Some(crate::tables::Source::File(table, false));
        let (relays, access) = (folder.join("relays"), folder.join("access"));
        std::fs::write(&relays, "friend.example\n").unwrap();
        std::fs::write(&access, "spam@x.example REJECT\n").unwrap();
        let house = House {
            site: &Site::read(Some(&empty), &settings).unwrap(),
            rules: &rules,
            policy: Policy::of(&settings, &relays, &access),
            queue: &queue,
            near: ip.parse().ok(),
            door: Door::default(),
            own: None,
            tag: "sendmail",
            accepted: &|_| Ok(()),
            ends: Ends::default(),
            filters: RefCell::new(filters),
        };
        let peer = Peer {
            ip: ip.parse().ok(),
            ..Peer::default()
        };
        let mut link = Link::new(Box::new(far.try_clone().unwrap()), Box::new(far));
        link.limit = Duration::from_secs(10);
        serve(&house, peer, &mut link);
        drop(link);
        let got = client.join().unwrap();
        let left = queue.list().unwrap().iter().map(|id| queue.envelope(id).unwrap()).collect();
        std::fs::remove_dir_all(folder).unwrap();
        (got, left)
    }
    fn codes(text: &str) -> String {
        let last = text.lines().filter(|line| line.as_bytes()[3] == b' ');
        last.map(|line| &line[..3]).collect::<Vec<_>>().join(" ")
    }

    const LETTER: &str = "EHLO x\r\nMAIL FROM:<>\r\nRCPT TO:<ann@localhost>\r\nDATA\r\n\
        Subject: s\r\n\r\nbody\r\n.\r\n";

    #[test]
    fn strangers_reach_this_host_and_nobody_else() {
        let ask = |text: &str| {
            let text = format!("HELO x\r\nMAIL FROM:<>\r\n{text}\r\nQUIT\r\n");
            let (got, _) = hold("192.0.2.1", text.as_bytes(), "strangers");
            codes(&got)[12..].to_string()
        };
        assert_eq!(ask("RCPT TO:<ann@localhost>"), "250 221");
        assert_eq!(ask("RCPT TO:<ann@[192.0.2.1]>"), "250 221");
        assert_eq!(ask("RCPT TO:<postmaster>"), "250 221");
        assert_eq!(ask("RCPT TO:<x@a.friend.example>"), "250 221");
        assert_eq!(ask("RCPT TO:<x@far.example>"), "550 221");
        assert_eq!(ask("RCPT TO:<x%far.example@localhost>"), "550 221");
        assert_eq!(ask("RCPT TO:<\"x@far.example\"@localhost>"), "550 221");
        // This server relays for the domain. A name in which the next one can read another way is
        // none of its people.
        for odd in [
            "x%far.example@friend.example",
            "far.example!x@friend.example",
            "\"x@far.example\"@friend.example",
            "\"x%far.example\"@friend.example",
            "@friend.example:x%far.example@friend.example",
            "@friend.example,@localhost:x@far.example",
            "x%friend.example@far.example",
            "\"far.example!x\"@localhost",
            "far.example!x@localhost",
            "x%far.example",
            "x%far.example@[192.0.2.1]",
            "\"x@far.example\"@[192.0.2.1]",
        ] {
            assert_eq!(ask(&format!("RCPT TO:<{odd}>")), "550 221", "{odd}");
        }
        // The tables lead to other hosts, and only where they say.
        for (to, code) in [
            ("ann@virt.example", "250"),
            ("ann@own.example", "250"),
            ("zed@own.example", "250"),
            ("no@own.example", "550"),
            ("ann@same.example", "250"),
            ("nobody-here@same.example", "550"),
            ("ann@sub.own.example", "550"),
            ("postmaster@own.example", "250"),
            ("x%far.example@own.example", "550"),
            ("far.example!x@own.example", "550"),
            ("\"x@far.example\"@own.example", "550"),
            ("@own.example:x%far.example@own.example", "550"),
            ("\"x@far.example\"@same.example", "550"),
            ("x%far.example@virt.example", "550"),
            ("\"x@far.example\"@virt.example", "550"),
            ("x%own.example@far.example", "550"),
        ] {
            assert_eq!(ask(&format!("RCPT TO:<{to}>")), format!("{code} 221"), "{to}");
        }
        for wrong in ["x@far.example@own.example", "x@far.example@friend.example", "x@friend.example@far.example", "x@friend.example,y@far.example"] {
            assert_eq!(ask(&format!("RCPT TO:<{wrong}>")), "553 221", "{wrong}");
        }
        assert_eq!(ask("AUTH PLAIN AGFubgBzZWNyZXQ=\r\nRCPT TO:<x@far.example>"), "503 550 221");
        assert_eq!(ask("RSET\r\nMAIL FROM:<spam@x.example>\r\nRCPT TO:<ann>"), "250 250 550 221");
        let (got, _) = hold("127.0.0.1", b"HELO x\r\nMAIL FROM:<>\r\nRCPT TO:<x@far.example>\r\n", "near");
        assert_eq!(codes(&got), "220 250 250 250");
    }

    /// Who may send to whom: whoever is in a class that this server relays for may send to everybody,
    /// and everybody may send to those whom it takes mail for. A domain of the second kind makes no
    /// client of its own trusted.
    #[test]
    fn who_may_send_to_whom() {
        use std::os::unix::net::UnixStream;
        let folder = std::env::temp_dir().join(format!("sendmail-who-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = |name: &str, text: &str| {
            let path = folder.join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let cf = file("cf", "Cwown.example\nCRpartner.example\nC{VirtHost}virt.example\nCGgen.example\n");
        let settings = Settings::read(Some(&cf)).unwrap();
        let aliases = file("aliases", "ann: /dev/null\n");
        let house = House {
            site: &Site::read(Some(&aliases), &settings).unwrap(),
            rules: &Rules::default(),
            policy: Policy::of(&settings, &file("relays", "listed.example\n"), &file("access", "")),
            queue: &Queue { directory: folder.clone() },
            near: None,
            door: Door::default(),
            own: None,
            tag: "sendmail",
            accepted: &|_| Ok(()),
            ends: Ends::default(),
            filters: RefCell::default(),
        };
        // The class w, the class R, relay-domains, VirtHost, the class G, and none.
        let domains = ["own", "partner", "listed", "virt", "gen", "far"];
        let relayed = ["partner", "listed"];
        // Of these all that is in them counts, and of the others only the name itself.
        let taken = |to: &str| match to.strip_prefix("sub.") {
            Some(to) => relayed.contains(&to),
            None => ["own", "virt"].contains(&to) || relayed.contains(&to),
        };
        let far = "192.0.2.1".parse().ok();
        let named = |name: String, sure| Peer { ip: far, name: Some(name.into_bytes()), sure, user: None };
        let mut clients = vec![
            ("a program of this host".to_string(), Peer::default(), None, true),
            ("this host".into(), Peer { ip: "127.0.0.1".parse().ok(), ..Peer::default() }, None, true),
            ("no name".into(), Peer { ip: far, ..Peer::default() }, None, false),
            ("a login".into(), Peer { ip: far, ..Peer::default() }, Some("ann"), true),
        ];
        for domain in domains {
            for host in [format!("{domain}.example"), format!("mail.{domain}.example")] {
                clients.push((format!("{host}, sure"), named(host.clone(), true), None, relayed.contains(&domain)));
                clients.push((format!("{host}, not sure"), named(host.clone(), false), None, false));
                clients.push((format!("{host}, a login"), named(host, false), Some("ann"), true));
            }
        }
        for (who, peer, login, all) in clients {
            let (one, other) = UnixStream::pair().unwrap();
            let mut link = Link::new(Box::new(one), Box::new(other));
            let mut session = Session::new(&house, peer, &mut link);
            session.login = login.map(String::from);
            session.hello = Some(b"x".to_vec());
            for to in domains.into_iter().flat_map(|domain| [domain.to_string(), format!("sub.{domain}")]) {
                let Ok(mut letter) = session.mail(b"FROM:<>") else {
                    panic!("{who} sends nothing");
                };
                let done = session.add(&mut letter, format!("TO:<ann@{to}.example>").as_bytes());
                let code = done.map_or_else(|reply| reply.code, |()| 250);
                let expected = if all || taken(&to) { 250 } else { 550 };
                assert_eq!(code, expected, "{who} to {to}");
            }
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// A filter whose answers at the end of the message are these. After them it goes, or stays silent.
    fn filter_at(place: &std::path::Path, answer: Vec<u8>, stays: bool) -> std::thread::JoinHandle<()> {
        use std::{io::Read, os::unix::net::UnixListener};
        let socket = UnixListener::bind(place).unwrap();
        std::thread::spawn(move || {
            let (mut link, _) = socket.accept().unwrap();
            let mut size = [0; 4];
            while link.read_exact(&mut size).is_ok() {
                let mut data = vec![0; u32::from_be_bytes(size) as usize];
                link.read_exact(&mut data).unwrap();
                let known: &[u8] = match data[0] {
                    b'O' => b"\0\0\0\x0dO\0\0\0\x06\0\0\x01\xff\0\0\0\0",
                    b'D' | b'A' | b'Q' => continue,
                    b'E' => &answer,
                    _ => b"\0\0\0\x01c",
                };
                link.write_all(known).unwrap();
                if data[0] == b'E' && !stays {
                    return;
                }
            }
        })
    }
    fn filters_at(place: &std::path::Path, flag: &str) -> Filters {
        let line = format!("one, S=local:{}, {flag}T=R:5s;E:1s", place.display());
        let filters = [filter::Filter::parse(line.as_bytes()).unwrap()];
        Filters::open(&filters, &filter::Macros::default())
    }

    /// All that a filter wants is done, or nothing of it, and then the client keeps the message.
    #[test]
    fn a_filter_changes_all_or_nothing() {
        let place = std::env::temp_dir().join(format!("sendmail-changes-{}.sock", std::process::id()));
        for (wants, code, left) in [
            (&["-<ann@localhost>\0", "+<zed@far.example>\0"][..], "250", &["zed@far.example"][..]),
            (&["+<zed@far.example>\0"], "250", &["ann@localhost", "zed@far.example"]),
            // The client did not name the address that is wrong, so it tries again.
            (&["-<ann@localhost>\0", "+<nobody-here@localhost>\0"], "451", &[]),
            (&["-<ann@localhost>\0", "+<a b>\0"], "451", &[]),
            (&["-<ann@localhost>\0", "+<>\0"], "451", &[]),
            (&["+<zed@far.example>\0", "-<a b>\0"], "451", &[]),
            (&["e<a b>\0"], "451", &[]),
            (&["+<zed@far.example>\0", "hA B\0value\0"], "451", &[]),
            (&["2<zed@far.example>\0NOTIFY=SOMETIMES\0"], "451", &[]),
            // Without a recipient nobody has it, which is what the filter wants.
            (&["-<ann@localhost>\0"], "250", &[]),
            // The same person has more than one address.
            (&["-<ANN@LocalHost>\0"], "250", &[]),
            (&["-<\"ann\"@localhost>\0"], "250", &[]),
            (&["-<ann@[192.0.2.1]>\0"], "250", &[]),
            (&["-<ann>\0"], "250", &[]),
            (&["+<Ann@LOCALHOST>\0"], "250", &["ann@localhost"]),
            // One that is no recipient changes nothing.
            (&["-<zed@localhost>\0"], "250", &["ann@localhost"]),
        ] {
            let frame = |text: &str| [&(text.len() as u32).to_be_bytes()[..], text.as_bytes()].concat();
            let answer: Vec<u8> = wants.iter().chain(&["c"]).flat_map(|text| frame(text)).collect();
            let filter = filter_at(&place, answer, false);
            let (got, queue) = hold_and_see("192.0.2.1", LETTER.as_bytes(), "changes", filters_at(&place, ""));
            filter.join().unwrap();
            std::fs::remove_file(&place).unwrap();
            assert_eq!(codes(&got), format!("220 250 250 250 354 {code}"), "{wants:?}: {got}");
            // What the filter wanted is for the log, and not for the client.
            assert!(!got.contains("nobody-here") && !got.contains("a b"), "{got}");
            assert_eq!(queue.len(), usize::from(!left.is_empty()), "{wants:?}");
            let people = queue.iter().flat_map(|one| &one.recipients);
            let people: Vec<_> = people.map(|to| String::from_utf8_lossy(&to.address)).collect();
            assert_eq!(people, left, "{wants:?}");
        }
    }

    /// Whatever a filter does, its client hears whether the message was taken, and it is in the queue
    /// then, and only then.
    #[test]
    fn no_filter_loses_a_message() {
        let place = std::env::temp_dir().join(format!("sendmail-filter-{}.sock", std::process::id()));
        // What the filter answers at the end of the message, after which it goes, or stays silent.
        let ends: [(&str, &[u8], bool); 6] = [
            ("takes it", b"\0\0\0\x01c", false),
            ("refuses it", b"\0\0\0\x01r", false),
            ("goes", b"", false),
            ("goes in the middle", b"\0\0\0\x09hX\0", false),
            ("is silent", b"", true),
            ("says nothing known", b"\0\0\0\x01z", true),
        ];
        for (what, answer, stays) in ends {
            for (flag, failed) in [("", "250"), ("F=T, ", "451"), ("F=R, ", "554")] {
                let filter = filter_at(&place, answer.to_vec(), stays);
                let (got, count) = hold_with("192.0.2.1", LETTER.as_bytes(), "filter", filters_at(&place, flag));
                filter.join().unwrap();
                std::fs::remove_file(&place).unwrap();
                let end = match what {
                    "takes it" => "250",
                    "refuses it" => "554",
                    _ => failed,
                };
                let shown = format!("{what}, {flag}: {got}");
                assert!(codes(&got).starts_with(&format!("220 250 250 250 354 {end}")), "{shown}");
                assert_eq!(count, usize::from(end == "250"), "{shown}");
            }
        }
    }

    #[test]
    fn a_message_counts_only_whole() {
        let letter = |text: &str| hold("192.0.2.1", text.as_bytes(), "whole");
        let (got, count) = letter(&format!("{LETTER}QUIT\r\n"));
        assert_eq!((codes(&got).as_str(), count), ("220 250 250 250 354 250 221", 1));
        // Another server could see a second message in this one.
        for wrong in ["body\n.\r\nMAIL FROM:<>", "body\r\n.\nMAIL FROM:<>", "body\r.\r\nMAIL"] {
            let (got, count) = letter(&LETTER.replace("body", wrong));
            assert_eq!((codes(&got).as_str(), count), ("220 250 250 250 354 421", 0), "{wrong}");
        }
        assert_eq!(letter(&LETTER[..LETTER.len() - 3]).1, 0);
        // A message that is too large is read to its end, and the client can go on.
        let large = LETTER.replace("body", &"line\r\n".repeat(1000));
        let (got, count) = letter(&format!("{large}{}QUIT\r\n", &LETTER[8..]));
        assert_eq!(codes(&got), "220 250 250 250 354 552 250 250 354 250 221");
        assert_eq!(count, 1);
        let loops = LETTER.replace("Subject", &format!("{}Subject", "Received: x\r\n".repeat(26)));
        assert_eq!(codes(&letter(&loops).0), "220 250 250 250 354 554");
    }

    /// Whatever comes, the server ends, and says nothing that is not a reply.
    #[test]
    fn damage_ends_a_conversation_at_worst() {
        let mut seed = 0x9e37_79b9_u32;
        let mut next = |most: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % most
        };
        let parts: [&[u8]; 9] = [b"\r\n", b"\n", b"\r", b".", b"\0", b"\xff", b"<", b"\"", b"MAIL FROM:<>\r\n"];
        for _ in 0..200 {
            let mut text = format!("{LETTER}VRFY ann\r\n{}", &LETTER[8..]).into_bytes();
            for _ in 0..=next(4) {
                let at = next(text.len());
                match next(3) {
                    0 => text[at] = next(256) as u8,
                    1 => drop(text.drain(at..(at + next(20)).min(text.len()))),
                    _ => drop(text.splice(at..at, parts[next(parts.len())].iter().copied())),
                }
            }
            let (got, count) = hold("192.0.2.1", &text, "damage");
            assert!(count <= 3);
            for line in got.lines() {
                let fine = line.len() <= 512 && line.as_bytes()[..3].iter().all(u8::is_ascii_digit);
                assert!(fine && line.bytes().all(|b| (b' '..=b'~').contains(&b)), "{line:?}");
            }
        }
    }
}
