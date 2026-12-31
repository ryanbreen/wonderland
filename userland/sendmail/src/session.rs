//! What the mail server says to a client (RFC 5321, and the extensions that it offers).
use crate::{
    address::{Recipient, Site},
    exchange::{self, Said},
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

/// The logins at a port.
#[derive(Default)]
pub struct Door {
    /// The ways to log in, or none.
    pub ways: Vec<Way>,
    /// Whether nobody sends without a login.
    pub closed: bool,
    /// Whether this client has to wait before the next one.
    pub held: bool,
    /// Who hears them, or nobody when something is wrong with the logins here.
    pub guard: RefCell<Option<Guard>>,
}

/// What the server knows before the first word.
pub struct House<'a> {
    pub site: &'a Site,
    pub rules: &'a Rules,
    pub policy: Result<Policy, Reply>,
    pub queue: &'a Queue,
    /// The address that the client reached.
    pub near: Option<IpAddr>,
    pub door: Door,
    /// The certificate for STARTTLS.
    pub own: Option<Rc<Own>>,
    pub tag: &'a str,
    /// Hand on a message that is in the queue now.
    pub accepted: &'a dyn Fn(&str) -> io::Result<()>,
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
struct Letter {
    sender: Vec<u8>,
    recipients: Vec<Recipient>,
    headers: Option<bool>,
    key: Vec<u8>,
    /// Take the message, and forget it.
    discard: bool,
    /// Why nobody of this sender's gets in, once that is known.
    known: Option<Result<(), Reply>>,
}

struct Session<'a> {
    house: &'a House<'a>,
    peer: Peer,
    link: &'a mut Link,
    client: Result<Verdict, Reply>,
    /// What the client calls itself, and whether it did so with EHLO.
    hello: Option<Vec<u8>>,
    modern: bool,
    /// Who logged in.
    login: Option<String>,
    letter: Option<Letter>,
    wrong: usize,
    strangers: usize,
}

type Step = Result<(), End>;

/// Serve one client until it goes.
pub fn serve(house: &House<'_>, peer: Peer, link: &mut Link) {
    let client = match &house.policy {
        Ok(policy) => Ok(policy.client(&peer)),
        Err(reply) => Err(reply.clone()),
    };
    let mut session = Session {
        house,
        peer,
        link,
        client,
        hello: None,
        modern: false,
        login: None,
        letter: None,
        wrong: 0,
        strangers: 0,
    };
    if let Err(End::Said(code, text)) = session.talk() {
        let _ = session.say(code, &text);
    }
    link.close();
}

impl Session<'_> {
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
        self.say(220, &format!("{host} ESMTP Wonderland sendmail {version}; {date}"))?;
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
                b"MAIL" => match self.mail(rest) {
                    Ok(letter) => {
                        let sender = clean(&letter.sender);
                        self.letter = Some(letter);
                        self.say(250, &format!("2.1.0 <{sender}>... Sender ok"))?;
                    }
                    Err(reply) => self.refuse(&reply)?,
                },
                b"RCPT" => self.recipient(rest)?,
                b"DATA" => self.data()?,
                b"RSET" => {
                    self.letter = None;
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
                    self.say(500, &format!("5.5.1 Command unrecognized: \"{verb}\""))?;
                }
            }
            if self.wrong > WRONG {
                let text = "4.7.0 Too many bad commands; closing connection";
                return Err(End::Said(421, text.into()));
            }
        }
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
        self.hello = Some(name.to_vec());
        self.modern = verb == b"EHLO";
        self.letter = None;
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
            _ if door.held => (454, "4.7.0 Too many failed logins, try again later"),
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
                    return Err(End::Said(421, "4.7.0 Too many failed logins; closing connection".into()));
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
                    if text == b"*" {
                        self.wrong += 1;
                        self.say(501, "5.0.0 AUTH aborted")?;
                        break;
                    }
                    let Some(said) = decode(&text) else {
                        self.wrong += 1;
                        self.say(501, "5.5.2 cannot decode the AUTH response")?;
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
            sender: address,
            recipients: Vec::new(),
            headers: None,
            key: Vec::new(),
            discard: false,
            known: None,
        };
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
                b"RET" if !rules.privacy.no_receipts => {
                    letter.headers = match value.to_ascii_uppercase().as_slice() {
                        b"FULL" => Some(false),
                        b"HDRS" => Some(true),
                        _ => {
                            let text = format!("5.5.4 Bad argument \"{}\" to RET", clean(value));
                            return Err(no(501, &text));
                        }
                    }
                }
                b"ENVID" if !rules.privacy.no_receipts => {
                    if value.is_empty() || value.len() > 100 || !options::xtext(value) {
                        let text = "5.5.4 Syntax error in ENVID parameter value";
                        return Err(no(501, text));
                    }
                    letter.key = value.to_vec();
                }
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
        let done = self.add(&mut letter, rest);
        self.letter = Some(letter);
        match done {
            Ok(()) => self.say(250, &format!("2.1.5 {given}... Recipient ok"))?,
            Err(reply) => {
                let (status, text) = reply.text.split_once(' ').unwrap_or((&reply.text, ""));
                let peer = self.peer.shown();
                self.log(&format!("refused: to={given}, relay={peer}, reply={reply}"));
                self.strangers += 1;
                if self.strangers > self.house.rules.wrong {
                    // Whoever tries many names gets few answers.
                    self.link.flush()?;
                    std::thread::sleep(Duration::from_secs(1));
                }
                if self.strangers > 1000 {
                    return Err(End::Said(421, "4.7.0 Too many wrong recipients".into()));
                }
                self.say(reply.code, &format!("{status} {given}... {text}"))?;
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
        let (mut notify, mut original) = (None, None);
        for word in words {
            let (name, value) = pair(word);
            match name.as_slice() {
                b"NOTIFY" if !rules.privacy.no_receipts => {
                    let wrong = |_| {
                        let text = format!("5.5.4 Bad argument \"{}\" to NOTIFY", clean(value));
                        no(501, &text)
                    };
                    notify = Some(options::notify(value).map_err(wrong)?);
                }
                b"ORCPT" if !rules.privacy.no_receipts => {
                    if !options::original(value) {
                        let text = "5.5.4 Syntax error in ORCPT parameter value";
                        return Err(no(501, text));
                    }
                    original = Some(value.to_vec());
                }
                _ => return Err(unknown(&name)),
            }
        }
        // The address of this host that the client reached is this host.
        let near = self.house.near.map(|ip| format!("@{}", literal(ip)).into_bytes());
        let address = match near.and_then(|near| address.to_ascii_lowercase().strip_suffix(&near.to_ascii_lowercase()[..]).map(<[u8]>::len)) {
            Some(size) => [&address[..=size], &site.host].concat(),
            None => address,
        };
        // The one who looks after the mail hears everybody (RFC 5321, section 4.5.1).
        let local = site.local(&address);
        let post = local.is_some_and(|name| name.eq_ignore_ascii_case(b"postmaster"));
        let mut address = site.qualify(&address);
        let mut keep = true;
        if post {
            if !site.has(b"postmaster")? {
                address = site.qualify(b"root");
            }
        } else {
            keep = self.lets(letter, &address, local.is_some())?;
            if let Some(name) = local {
                if keep && !site.has(name)? {
                    return Err(no(550, "5.1.1 User unknown"));
                }
            }
        }
        let recipient = Recipient {
            notify,
            original,
            ..Recipient::new(address, false)
        };
        let same = |other: &Recipient| other.address == recipient.address;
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
        if !local && (odd || wanted != Some(Verdict::Relay)) {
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
        let Some(letter) = self.letter.take() else {
            self.wrong += 1;
            self.say(503, "5.0.0 Need MAIL command")?;
            return Ok(());
        };
        if letter.recipients.is_empty() && !letter.discard {
            self.letter = Some(letter);
            self.wrong += 1;
            self.say(503, "5.0.0 Need RCPT (recipient)")?;
            return Ok(());
        }
        self.say(354, "End data with <CR><LF>.<CR><LF>")?;
        self.link.flush()?;
        self.link.limit = self.house.rules.block;
        match self.take(letter)? {
            Ok(id) => {
                self.link.end = Instant::now() + STAY;
                self.say(250, &format!("2.0.0 {id} Message accepted for delivery"))?;
            }
            Err(reply) => {
                let peer = self.peer.shown();
                self.log(&format!("refused: relay={peer}, reply={reply}"));
                self.say(reply.code, &reply.text)?;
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
        let id = queue::id(created)?;
        // RFC 3848.
        let way = match (self.modern, self.link.is_secure()) {
            (true, true) if self.login.is_some() => "ESMTPSA",
            (true, true) => "ESMTPS",
            (true, false) => "ESMTP",
            (false, _) => "SMTP",
        };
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
        let added = fields(&site.host, &letter, &mail, &from, way, &id, created)?;
        let head = head.unwrap_or_default();
        // A body without an empty line before it starts with the last line of this.
        let line = head.strip_suffix(b"\n").unwrap_or(&head);
        let start = match mail.first {
            Some(_) => line.iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1),
            None => head.len(),
        };
        let mut size = head.len() as u64;
        let mut ended = Ok(());
        let saved = Saved::new(false, |out| {
            for field in added.iter().chain(&mail.headers) {
                for part in field.split(|&b| b == b'\n') {
                    out.write_all(part.strip_suffix(b"\r").unwrap_or(part))?;
                    out.write_all(b"\n")?;
                }
            }
            out.write_all(b"\n")?;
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
        if hops > rules.hops {
            return Ok(Err(no(554, &format!("5.4.6 Too many hops {hops} ({} max)", rules.hops))));
        }
        let (from, peer) = (clean(&letter.sender), self.peer.shown());
        let count = letter.recipients.len();
        let user = self.login.as_ref().map(|name| format!(", user={}", clean(name.as_bytes())));
        let user = user.unwrap_or_default();
        self.log(&format!("{id}: from=<{from}>, size={size}, nrcpts={count}, relay={peer}{user}"));
        if letter.recipients.is_empty() {
            self.log(&format!("{id}: discarded"));
            return Ok(Ok(id));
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
            Some(local) if near => match site.has(local) {
                Ok(true) => self.say(250, &format!("2.1.5 <{full}>"))?,
                Ok(false) => self.say(550, &format!("5.1.1 {given}... User unknown"))?,
                Err(reply) => self.refuse(&reply)?,
            },
            None if near => self.say(252, &format!("2.1.5 <{full}>"))?,
            // The names of this host are nobody else's business.
            _ => self.say(252, "2.5.2 Cannot VRFY user; try RCPT to attempt delivery")?,
        }
        Ok(())
    }
}

/// The fields that this server puts before the others.
fn fields(
    host: &[u8],
    letter: &Letter,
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
        let from = match &letter.sender[..] {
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
fn unknown(name: &[u8]) -> Reply {
    no(555, &format!("5.5.4 {} parameter unrecognized", clean(name)))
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
        let house = House {
            site: &Site::read(Some(&empty), &Settings::default()).unwrap(),
            rules: &rules,
            policy: Ok(Policy::parse(b"friend.example\n", b"spam@x.example REJECT\n")),
            queue: &queue,
            near: ip.parse().ok(),
            door: Door::default(),
            own: None,
            tag: "sendmail",
            accepted: &|_| Ok(()),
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
        let count = queue.list().unwrap().len();
        std::fs::remove_dir_all(folder).unwrap();
        (got, count)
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
        for wrong in ["x@far.example@friend.example", "x@friend.example@far.example", "x@friend.example,y@far.example"] {
            assert_eq!(ask(&format!("RCPT TO:<{wrong}>")), "553 221", "{wrong}");
        }
        assert_eq!(ask("AUTH PLAIN AGFubgBzZWNyZXQ=\r\nRCPT TO:<x@far.example>"), "503 550 221");
        assert_eq!(ask("RSET\r\nMAIL FROM:<spam@x.example>\r\nRCPT TO:<ann>"), "250 250 550 221");
        let (got, _) = hold("127.0.0.1", b"HELO x\r\nMAIL FROM:<>\r\nRCPT TO:<x@far.example>\r\n", "near");
        assert_eq!(codes(&got), "220 250 250 250");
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
