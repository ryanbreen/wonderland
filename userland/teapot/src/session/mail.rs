//! A client of a mail block: it says who it is, a server of HTTP says where that user belongs, and
//! once the server of mail there has the user, the two talk with each other as in a stream block.
use super::{silent, toward::origin, Session, Stage, Turn, DAY, LATE};
use crate::{
    callers::{Detail, Refusal},
    conf::*,
    conn::{done, is_early, Shared},
    door::{Closed, GREETS},
    listen::Address,
    log::{cause, shown},
    mailing::{self, escaped, xtext, Command, Expect, Judged, Read},
    outward::trouble,
    relay::{self, not_connected},
    resolver::{self, Answer, Waiter, NO_NAME},
    tls::Fact,
    upstream::{Socket, Start, Ways},
};
use bu_cipher::random;
use bu_http::auth::{base64, unbase64};
use bu_sys::events::Interest;
use std::{
    collections::VecDeque,
    net::{IpAddr, SocketAddr},
    rc::Rc,
    time::{Duration, Instant},
};

/// The most that a command of POP3 can have. The answers of RFC 5034 can be longer than others.
const COMMAND: usize = 4096;
/// The least time between two questions about a user who has to wait.
const PAUSE: Duration = Duration::from_secs(1);
const IN_AUTH: &str = " while in auth state";
const ASKS: &str = " while in http auth state";
const HEARS: &str = " while reading response from upstream";
/// What takes the place of the name of a client: nobody knows it, or nobody knows it now.
const UNKNOWN: &[u8] = b"[UNAVAILABLE]";
const UNKNOWN_YET: &[u8] = b"[TEMPUNAVAIL]";

/// How a client says who it is.
#[derive(Clone, Copy, Default, PartialEq)]
enum Way {
    #[default]
    Plain,
    Apop,
    Cram,
    External,
    /// It does not have to.
    None,
}
impl Way {
    fn name(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Apop => "apop",
            Self::Cram => "cram-md5",
            Self::External => "external",
            Self::None => "none",
        }
    }
}
/// What the next line of a client is to be, in the middle of a login.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Both,
    User,
    Password,
    Cram,
    External,
}
enum Then {
    /// Say this to the client, and take its next command.
    Say(Vec<u8>),
    AskAgain,
}
enum Step {
    /// Look for the name of the client.
    Name,
    /// Who the client is has to be asked.
    Login,
    /// The greeting has to wait, and the client with it.
    Delay,
    Commands,
    More(Ask),
    /// TLS begins as soon as the client has the answer.
    Upgrade,
    /// The server that knows the users has the question.
    Ask,
    Pause(Then),
    /// The server of mail gets the user.
    Enter,
}

pub struct Mail {
    kind: Mailing,
    step: Step,
    /// The name of this server.
    own: Vec<u8>,
    /// The name of the client, where servers of SMTP want one.
    host: Vec<u8>,
    lookup: Option<Waiter>,
    until: Instant,
    /// Whether nobody would see the client leave until then.
    is_blind: bool,
    /// What the password is mixed with in some ways to log in.
    salt: Vec<u8>,
    tag: Vec<u8>,
    way: Way,
    user: Option<Vec<u8>>,
    password: Vec<u8>,
    attempts: usize,
    errors: usize,
    /// How many texts of a command of IMAP the client may send.
    granted: usize,
    /// Whether the client said EHLO, and with what name.
    hello: Option<(bool, Vec<u8>)>,
    from: Option<Vec<u8>>,
    to: Vec<u8>,
    /// The server that has the question, or the user.
    peer: Option<Address>,
    socket: Option<Socket>,
    is_connected: bool,
    /// What came from it.
    heard: Vec<u8>,
    /// What is still to be said to the server of mail, each with the answer that it needs.
    script: VecDeque<(Vec<u8>, Expect)>,
    expect: Expect,
}
impl Drop for Mail {
    fn drop(&mut self) {
        self.forget();
        for (text, _) in &mut self.script {
            bu_sys::wipe(text);
        }
        bu_sys::wipe(&mut self.heard);
    }
}

/// Why a command is not carried out.
enum Wrong {
    /// There is no such command here.
    Command,
    /// Of SMTP: these are not its arguments, it comes at the wrong time, or not without a login.
    Argument,
    Order,
    Login,
}
type Said = Result<Vec<u8>, Wrong>;

impl Mail {
    fn new(settings: &Settings, hostname: &[u8]) -> Self {
        let own = settings.mail.server_name.as_ref();
        Self {
            kind: settings.mail.protocol.unwrap_or(Mailing::Imap),
            step: Step::Commands,
            own: own.map_or_else(|| hostname.to_vec(), |own| own.to_vec()),
            host: UNKNOWN.into(),
            lookup: None,
            until: Instant::now(),
            is_blind: false,
            salt: Vec::new(),
            tag: Vec::new(),
            way: Way::Plain,
            user: None,
            password: Vec::new(),
            attempts: 0,
            errors: 0,
            granted: 0,
            hello: None,
            from: None,
            to: Vec::new(),
            peer: None,
            socket: None,
            is_connected: false,
            heard: Vec::new(),
            script: VecDeque::new(),
            expect: Expect::Any,
        }
    }
    fn forget(&mut self) {
        bu_sys::wipe(&mut self.password);
        self.password.clear();
        self.user = None;
    }
    /// Choose the salt.
    fn season(&mut self) {
        let number = random().map_or(0, u64::from_be_bytes);
        let time = crate::log::since_epoch().as_secs();
        self.salt = [format!("<{number}.{time}@").as_bytes(), &self.own, b">"].concat();
    }
    fn is_smtp(&self) -> bool {
        self.kind == Mailing::Smtp
    }
    /// Ask for the next line of a login.
    fn prompt(&self, text: &[u8]) -> Vec<u8> {
        let start: &[u8] = if self.is_smtp() { b"334 " } else { b"+ " };
        [start, text, b"\r\n"].concat()
    }
    /// The answer to a command that is not carried out.
    fn refusal(&self, wrong: &Wrong) -> Vec<u8> {
        let tag = match self.tag.is_empty() {
            true => b"*",
            false => &self.tag[..],
        };
        match (self.kind, wrong) {
            (Mailing::Imap, _) => [tag, b" BAD invalid command\r\n"].concat(),
            (Mailing::Pop3, _) => b"-ERR invalid command\r\n".into(),
            (_, Wrong::Command) => b"500 5.5.1 Invalid command\r\n".into(),
            (_, Wrong::Argument) => b"501 5.5.4 Invalid argument\r\n".into(),
            (_, Wrong::Order) => b"503 5.5.1 Bad sequence of commands\r\n".into(),
            (_, Wrong::Login) => b"530 5.7.1 Authentication required\r\n".into(),
        }
    }
    /// What a client hears at the end when something here is broken.
    fn broken(&self) -> &'static [u8] {
        match self.kind {
            Mailing::Imap => b"* BAD internal server error\r\n",
            Mailing::Pop3 => b"-ERR internal server error\r\n",
            Mailing::Smtp => b"451 4.3.2 Internal server error\r\n",
        }
    }
    /// Why a client does not get in without the certificate that it did not show.
    fn unwelcome(&self, code: u16) -> Vec<u8> {
        let why = match code {
            496 => "No required SSL certificate",
            _ => "SSL certificate error",
        };
        let start = match self.kind {
            Mailing::Imap => "* BYE",
            Mailing::Pop3 => "-ERR",
            Mailing::Smtp => "421 4.7.1",
        };
        format!("{start} {why}\r\n").into()
    }
    /// The command that a client gives to log in, in the words of the log.
    fn login(&self, ask: Ask) -> &'static str {
        match ask {
            Ask::Both => "AUTH PLAIN",
            Ask::User | Ask::Password => "AUTH LOGIN",
            Ask::Cram => "AUTH CRAM-MD5",
            Ask::External => "AUTH EXTERNAL",
        }
    }
    /// Take a line of a login. The error says what is wrong with it.
    fn take(&mut self, ask: Ask, text: &[u8]) -> Result<Option<Ask>, &'static str> {
        // An empty answer that comes along with the command: RFC 4954 section 4.
        let bytes = match text {
            b"" | b"=" => Vec::new(),
            text => unbase64(text).ok_or("invalid base64 encoding")?,
        };
        match ask {
            Ask::Both => {
                let mut parts = bytes.split(|byte| *byte == 0).skip(1);
                let (user, password) = (parts.next(), parts.next());
                let both = user.zip(password).filter(|_| parts.next().is_none());
                let (user, password) = both.ok_or("invalid login")?;
                (self.user, self.password) = (Some(user.into()), password.into());
            }
            Ask::User => {
                self.user = Some(bytes);
                return Ok(Some(Ask::Password));
            }
            Ask::Password => self.password = bytes,
            Ask::Cram => {
                let space = bytes.iter().rposition(|byte| *byte == b' ');
                let (user, digest) = bytes.split_at(space.ok_or("invalid CRAM-MD5 hash")?);
                let digest = &digest[1..];
                if digest.len() != 32 || !digest.iter().all(u8::is_ascii_hexdigit) {
                    return Err("invalid CRAM-MD5 hash");
                }
                (self.user, self.password) = (Some(user.into()), digest.into());
            }
            Ask::External => self.user = Some(bytes),
        }
        self.way = match ask {
            Ask::Cram => Way::Cram,
            Ask::External => Way::External,
            _ => Way::Plain,
        };
        Ok(None)
    }
    /// Whether nothing in the name or in the password could be another command.
    fn is_clean(&self) -> bool {
        let user = self.user.as_deref().unwrap_or_default();
        mailing::is_clean(user) && mailing::is_clean(&self.password)
    }
    /// What the server of mail gets, step by step.
    fn write_script(&mut self, mail: &crate::conf::Mail, client: Option<IpAddr>) {
        let user = self.user.as_deref().unwrap_or_default();
        let line = |parts: &[&[u8]]| [&parts.concat()[..], b"\r\n"].concat();
        let size = |text: &[u8]| text.len().to_string().into_bytes();
        let mut all: Vec<(Vec<u8>, Expect)> = Vec::new();
        match self.kind {
            Mailing::Imap => {
                self.expect = Expect::Ready;
                let first = [&self.tag[..], b" LOGIN {", &size(user)[..], b"}"];
                all.push((line(&first), Expect::More));
                let second = [user, b" {", &size(&self.password), b"}"];
                all.push((line(&second), Expect::More));
                all.push((line(&[&self.password]), Expect::Done));
            }
            Mailing::Pop3 => {
                self.expect = Expect::Good;
                all.push((line(&[b"USER ", user]), Expect::Good));
                all.push((line(&[b"PASS ", &self.password]), Expect::Good));
            }
            Mailing::Smtp => {
                self.expect = Expect::Fine;
                let says = |is_new| if is_new { &b"EHLO "[..] } else { b"HELO " };
                let is_new = self.hello.as_ref().is_some_and(|own| own.0);
                let first = says(mail.xclient || is_new);
                all.push((line(&[first, &self.own]), Expect::Fine));
                if mail.xclient {
                    let address = match client {
                        Some(IpAddr::V6(address)) => format!("IPV6:{address}"),
                        Some(address) => address.to_string(),
                        None => "[UNAVAILABLE]".into(),
                    };
                    let mut text = format!("XCLIENT ADDR={address}").into_bytes();
                    if !user.is_empty() && !mail.proxy_smtp_auth {
                        text.extend(b" LOGIN=");
                        text.extend(xtext(user));
                    }
                    all.push((line(&[&text, b" NAME=", &self.host]), Expect::Fine));
                    if let Some((is_new, name)) = &self.hello {
                        all.push((line(&[says(*is_new), name]), Expect::Fine));
                    }
                }
                if self.way == Way::None {
                    let from = self.from.as_deref().unwrap_or_default();
                    all.push((line(&[from]), Expect::Fine));
                    all.push((line(&[&self.to]), Expect::Any));
                } else if mail.proxy_smtp_auth {
                    let mut plain = [b"\0", user, b"\0", &self.password].concat();
                    let text = line(&[b"AUTH PLAIN ", &base64(&plain)]);
                    bu_sys::wipe(&mut plain);
                    all.push((text, Expect::Fine));
                }
            }
        }
        self.script = all.into();
    }
}

/// What the servers of one kind can do for a client that has TLS or not.
struct Offer<'a> {
    mail: &'a crate::conf::Mail,
    kind: Mailing,
    has_tls: bool,
}
impl Offer<'_> {
    fn may_upgrade(&self) -> bool {
        self.mail.starttls != Upgrade::Never && !self.has_tls
    }
    fn may_login(&self) -> bool {
        self.mail.starttls != Upgrade::Must || self.has_tls
    }
    fn has(&self, way: u16) -> bool {
        let own = match self.kind {
            Mailing::Imap => self.mail.imap_auth,
            Mailing::Pop3 => self.mail.pop3_auth,
            Mailing::Smtp => self.mail.smtp_auth,
        };
        own & way != 0
    }
    /// Whether a client may send its password as it is, with a command of the protocol itself:
    /// LOGIN, or USER and PASS.
    fn may_say_password(&self) -> bool {
        self.may_login() && self.has(login::PLAIN)
    }
    /// Whether LOGIN of SASL is one of the ways. With POP3 it belongs to `plain`.
    fn has_login(&self) -> bool {
        let is_pop = self.kind == Mailing::Pop3;
        self.has(login::LOGIN) || is_pop && self.has(login::PLAIN)
    }
    /// The ways to log in that clients hear of.
    fn ways(&self) -> Vec<&'static str> {
        let all = [
            ("PLAIN", self.has(login::PLAIN)),
            ("LOGIN", self.has_login()),
            ("CRAM-MD5", self.has(login::CRAM)),
            ("EXTERNAL", self.has(login::EXTERNAL)),
        ];
        let all = all.into_iter().filter(|own| own.1 && self.may_login());
        all.map(|own| own.0).collect()
    }
    /// The answer to CAPABILITY, CAPA, or EHLO.
    fn list(&self, own: &[u8]) -> Vec<u8> {
        let ways = self.ways();
        let words = |list: &[Vec<u8>]| list.join(&b' ');
        match self.kind {
            Mailing::Imap => {
                let mut line =
                    [b"* CAPABILITY ", &words(&self.mail.imap_capabilities)[..]].concat();
                for way in ways {
                    line.extend(format!(" AUTH={way}").bytes());
                }
                if self.may_upgrade() {
                    line.extend(b" STARTTLS");
                }
                if !self.may_say_password() {
                    line.extend(b" LOGINDISABLED");
                }
                line.extend(b"\r\n");
                line
            }
            Mailing::Pop3 => {
                let mut text = b"+OK Capability list follows\r\n".to_vec();
                for own in self.mail.pop3_capabilities.iter() {
                    if self.may_say_password() || !own.eq_ignore_ascii_case(b"USER") {
                        text.extend([own, &b"\r\n"[..]].concat());
                    }
                }
                if self.may_login() {
                    text.extend(["SASL", &ways.join(" ")].join(" ").trim_end().bytes());
                    text.extend(b"\r\n");
                }
                if self.may_upgrade() {
                    text.extend(b"STLS\r\n");
                }
                text.extend(b".\r\n");
                text
            }
            Mailing::Smtp => {
                let mut lines = vec![own.to_vec()];
                lines.extend(self.mail.smtp_capabilities.iter().cloned());
                if !ways.is_empty() {
                    lines.push(["AUTH ", &ways.join(" ")].concat().into());
                }
                if self.may_upgrade() {
                    lines.push(b"STARTTLS".into());
                }
                let last = lines.len() - 1;
                let mut text = Vec::new();
                for (number, line) in lines.iter().enumerate() {
                    let start: &[u8] = if number == last { b"250 " } else { b"250-" };
                    text.extend([start, line, b"\r\n"].concat());
                }
                text
            }
        }
    }
}

impl Session {
    /// Begin with a client of a mail block, or go on with it once it has TLS.
    fn greet_mail(&mut self) {
        self.stage = Stage::Mail;
        let settings = Rc::clone(&self.settings);
        let now = Instant::now();
        self.deadline = now + settings.mail.timeout;
        let hostname = &self.x.config.hostname;
        let mut mail = match self.mail.take() {
            // What it said before TLS could be from anybody.
            Some(mut mail) => {
                mail.forget();
                (mail.hello, mail.from, mail.step) = (None, None, Step::Commands);
                self.mail = Some(mail);
                return;
            }
            None => Box::new(Mail::new(&settings, hostname)),
        };
        // A client of POP3 has it from the greeting on.
        let salted = login::APOP | login::CRAM | login::EXTERNAL;
        if mail.kind == Mailing::Pop3 && settings.mail.pop3_auth & salted != 0 {
            mail.season();
        }
        mail.step = Step::Commands;
        if mail.is_smtp() && settings.resolver.is_some() && self.x.address().is_some() {
            mail.step = Step::Name;
        } else {
            self.open(&mut mail);
        }
        self.mail = Some(mail);
    }
    /// A client that leaves meanwhile is let go, whatever it said.
    fn wait_for_name(
        &mut self,
        mail: &mut Mail,
        is_readable: &mut bool,
        shared: &mut Shared,
    ) -> Result<Turn, Closed> {
        let (interest, is_blind) = self.attend(false, is_readable, shared)?;
        if is_blind && !std::mem::replace(&mut mail.is_blind, true) {
            mail.until = mail.until.min(Instant::now() + LATE);
        }
        self.deadline = mail.until;
        Ok(Turn::Wait(interest))
    }
    /// Say the first word, now or after a while.
    fn open(&mut self, mail: &mut Mail) {
        let settings = &self.settings.mail;
        let now = Instant::now();
        self.deadline = now + settings.timeout;
        mail.step = Step::Commands;
        if mail.is_smtp() && !settings.smtp_greeting_delay.is_zero() {
            mail.step = Step::Delay;
            self.deadline = now + settings.smtp_greeting_delay;
            return;
        }
        self.say_hello(mail);
    }
    fn say_hello(&mut self, mail: &Mail) {
        let salt = match mail.salt.is_empty() {
            true => Vec::new(),
            false => [b" ", &mail.salt[..]].concat(),
        };
        self.back.bytes.extend(match mail.kind {
            Mailing::Imap => b"* OK IMAP4 ready\r\n".to_vec(),
            Mailing::Pop3 => [b"+OK POP3 ready", &salt[..], b"\r\n"].concat(),
            Mailing::Smtp => [b"220 ", &mail.own[..], b" ESMTP ready\r\n"].concat(),
        });
    }
    /// Go on with a client if its certificate is good enough, as far as TLS began. This is the way
    /// in for all of them: without TLS, behind a handshake, and by `pass`. If the certificate is
    /// not, the client hears of it.
    pub(super) fn enter_mail(&mut self) {
        let admitted = self.door.admit(self.x.server, &self.x.clock);
        let Err(Refusal(code, text)) = admitted else {
            return self.greet_mail();
        };
        self.x.log(Level::Info, &(text + GREETS));
        let mail = Mail::new(&self.settings, b"");
        self.last_words(&mail.unwelcome(code));
    }
    /// End with the client once it has this.
    fn last_words(&mut self, text: &[u8]) {
        self.back.bytes.extend(text);
        self.stage = Stage::Answer;
        self.deadline = Instant::now() + self.settings.mail.timeout;
    }
    /// Go on with a client that nobody has yet.
    pub(super) fn mail(
        &mut self,
        is_readable: &mut bool,
        shared: &mut Shared,
    ) -> Result<Turn, Closed> {
        let Some(mut mail) = self.mail.take() else {
            return Ok(Turn::Over);
        };
        let result = self.mail_step(&mut mail, is_readable, shared);
        if self.stage != Stage::Relay {
            self.mail = Some(mail);
        }
        result
    }
    fn mail_step(
        &mut self,
        mail: &mut Mail,
        is_readable: &mut bool,
        shared: &mut Shared,
    ) -> Result<Turn, Closed> {
        while !self.back.is_empty() {
            match done(self.door.stream.write(self.back.rest())) {
                Ok(0) => return Ok(Turn::Wait(Interest::Write)),
                Ok(count) => {
                    self.back.skip(count);
                    self.x.sent += count as u64;
                }
                Err(error) => return Err(failed("send()", &error)),
            }
        }
        if matches!(self.door.stream.flush(), Ok(false)) {
            return Ok(Turn::Wait(Interest::Write));
        }
        match &mail.step {
            Step::Name => self.look_for_name(mail, is_readable, shared),
            Step::Delay => {
                // Some of it can be here already, from while it had no name.
                let is_here = !self.door.input.is_empty();
                if !std::mem::take(is_readable) && !self.door.stream.has_news() && !is_here {
                    return Ok(Turn::Wait(Interest::Read));
                }
                if is_here || self.hear(shared)? {
                    let text =
                        "client was rejected before greeting while in delay pipelining state";
                    self.x.log(Level::Info, text);
                    self.last_words(b"503 5.5.0 Improper use of SMTP command pipelining\r\n");
                }
                Ok(Turn::On)
            }
            Step::Commands | Step::More(_) => self.next_command(mail, is_readable, shared),
            Step::Upgrade => {
                // Whoever put something behind the command did so without TLS: RFC 3207 section 6.
                self.door.input.clear();
                self.door.stream.begin_tls(Vec::new());
                if let Some(talk) = &mut self.x.talk {
                    talk.is_upgraded = true;
                }
                self.stage = Stage::Greeting;
                self.deadline = Instant::now() + self.settings.mail.timeout;
                *is_readable = true;
                Ok(Turn::On)
            }
            Step::Login => {
                self.ask_for_user(mail, shared);
                Ok(Turn::On)
            }
            Step::Ask => self.hear_verdict(mail, shared),
            Step::Pause(_) => Ok(Turn::Wait(Interest::Nothing)),
            Step::Enter => self.enter_server(mail, is_readable),
        }
    }
    /// Read what the client says. False means that there is nothing now.
    fn hear(&mut self, shared: &mut Shared) -> Result<bool, Closed> {
        match self.door.stream.read(&mut shared.room) {
            Ok(0) => {
                self.is_gone = true;
                Err(silent(200))
            }
            Ok(count) => {
                self.x.length += count as u64;
                self.door.input.extend(&shared.room[..count]);
                Ok(true)
            }
            Err(error) if is_early(&error) => Ok(false),
            Err(error) => Err(failed("recv()", &error)),
        }
    }
    fn next_command(
        &mut self,
        mail: &mut Mail,
        is_readable: &mut bool,
        shared: &mut Shared,
    ) -> Result<Turn, Closed> {
        let own = &self.settings.mail;
        let size = match mail.kind {
            Mailing::Imap => own.imap_client_buffer,
            Mailing::Pop3 => COMMAND,
            Mailing::Smtp => own.smtp_client_buffer,
        };
        let input = &self.door.input;
        let command = match mail.step {
            Step::More(ask) => match mailing::line(input) {
                Some((line, used)) if used <= size => {
                    let line = line.to_vec();
                    bu_sys::wipe(&mut self.door.input[..used]);
                    self.door.input.drain(..used);
                    self.take_login(mail, ask, &line);
                    return Ok(Turn::On);
                }
                _ => Read::Part(0),
            },
            _ => mailing::read(mail.kind, input, size),
        };
        match command {
            Read::Whole(command, used) if used <= size => {
                bu_sys::wipe(&mut self.door.input[..used]);
                self.door.input.drain(..used);
                (mail.granted, mail.tag) = (0, command.tag.clone());
                self.obey(mail, command);
                return Ok(Turn::On);
            }
            Read::Part(texts) if texts > mail.granted => {
                mail.granted = texts;
                self.back.bytes.extend(b"+ OK\r\n");
                return Ok(Turn::On);
            }
            _ => (),
        }
        if self.door.input.len() >= size {
            let text = "client sent too long command".to_owned() + IN_AUTH;
            self.x.log(Level::Info, &text);
            mail.tag = Vec::new();
            self.last_words(&mail.refusal(&Wrong::Command));
            return Ok(Turn::On);
        }
        if !std::mem::take(is_readable) && !self.door.stream.has_news() {
            return Ok(Turn::Wait(Interest::Read));
        }
        *is_readable = self.hear(shared)?;
        Ok(Turn::On)
    }
    /// Answer, and give the client its time for the next command.
    fn reply(&mut self, text: &[u8]) {
        self.back.bytes.extend(text);
        self.deadline = Instant::now() + self.settings.mail.timeout;
    }
    fn deny(&mut self, mail: &mut Mail, wrong: &Wrong) {
        mail.step = Step::Commands;
        let text = mail.refusal(wrong);
        if matches!(wrong, Wrong::Command) {
            mail.errors += 1;
            if mail.errors >= self.settings.mail.max_errors {
                let why = "client sent too many invalid commands".to_owned() + IN_AUTH;
                self.x.log(Level::Info, &why);
                return self.last_words(&text);
            }
        }
        self.reply(&text);
    }
    fn obey(&mut self, mail: &mut Mail, command: Command) {
        let settings = Rc::clone(&self.settings);
        let offer = Offer {
            mail: &settings.mail,
            kind: mail.kind,
            has_tls: self.x.link.has_tls(),
        };
        let result = match mail.kind {
            Mailing::Imap => self.obey_imap(mail, &offer, command),
            Mailing::Pop3 => self.obey_pop3(mail, &offer, command),
            Mailing::Smtp => self.obey_smtp(mail, &offer, command),
        };
        match result {
            Ok(text) => self.reply(&text),
            Err(wrong) => self.deny(mail, &wrong),
        }
    }
    fn obey_imap(&mut self, mail: &mut Mail, offer: &Offer<'_>, mut own: Command) -> Said {
        let done = [&mail.tag, &b" OK completed\r\n"[..]].concat();
        Ok(match &own.name[..] {
            b"NOOP" => done,
            b"CAPABILITY" => [offer.list(&mail.own), done].concat(),
            b"LOGOUT" => {
                self.last_words(&[b"* BYE\r\n", &done[..]].concat());
                Vec::new()
            }
            b"STARTTLS" if offer.may_upgrade() => {
                mail.step = Step::Upgrade;
                done
            }
            b"LOGIN"
                if offer.may_say_password() && own.words.len() == 2 && !own.words[0].is_empty() =>
            {
                mail.password = own.words.pop().unwrap_or_default();
                (mail.user, mail.way) = (own.words.pop(), Way::Plain);
                self.begin_login(mail)?;
                Vec::new()
            }
            b"AUTHENTICATE" => self.begin_auth(mail, offer, &own)?,
            _ => return Err(Wrong::Command),
        })
    }
    fn obey_pop3(&mut self, mail: &mut Mail, offer: &Offer<'_>, mut own: Command) -> Said {
        let ok = || b"+OK\r\n".to_vec();
        let has_user = mail.user.is_some();
        Ok(match &own.name[..] {
            b"NOOP" => ok(),
            b"CAPA" => offer.list(&mail.own),
            b"QUIT" => {
                self.last_words(&ok());
                Vec::new()
            }
            b"STLS" if offer.may_upgrade() => {
                mail.step = Step::Upgrade;
                ok()
            }
            b"AUTH" if offer.may_login() && own.words.is_empty() => {
                let lines = offer.ways().into_iter().map(|way| format!("{way}\r\n"));
                let lines: String = lines.collect();
                format!("+OK methods supported:\r\n{lines}.\r\n").into()
            }
            b"AUTH" => {
                mail.forget();
                self.begin_auth(mail, offer, &own)?
            }
            b"USER" if offer.may_say_password() && !has_user && !own.words.is_empty() => {
                mail.user = Some(own.rest);
                ok()
            }
            b"PASS" if offer.may_say_password() && has_user && !own.rest.is_empty() => {
                (mail.password, mail.way) = (own.rest, Way::Plain);
                self.begin_login(mail)?;
                Vec::new()
            }
            b"APOP"
                if offer.may_login()
                    && offer.has(login::APOP)
                    && !has_user
                    && own.words.len() == 2 =>
            {
                mail.password = own.words.pop().unwrap_or_default();
                (mail.user, mail.way) = (own.words.pop(), Way::Apop);
                self.begin_login(mail)?;
                Vec::new()
            }
            _ => return Err(Wrong::Command),
        })
    }
    fn obey_smtp(&mut self, mail: &mut Mail, offer: &Offer<'_>, own: Command) -> Said {
        let ok = || b"250 2.0.0 OK\r\n".to_vec();
        Ok(match &own.name[..] {
            b"NOOP" => ok(),
            b"RSET" => {
                mail.from = None;
                ok()
            }
            b"HELO" | b"EHLO" => {
                let [name] = &own.words[..] else {
                    return Err(Wrong::Argument);
                };
                let is_new = own.name == b"EHLO";
                (mail.hello, mail.from) = (Some((is_new, name.clone())), None);
                match is_new {
                    true => offer.list(&mail.own),
                    false => [b"250 ", &mail.own[..], b"\r\n"].concat(),
                }
            }
            b"QUIT" => {
                self.last_words(b"221 2.0.0 Bye\r\n");
                Vec::new()
            }
            b"STARTTLS" if offer.may_upgrade() => {
                mail.step = Step::Upgrade;
                b"220 2.0.0 Start TLS\r\n".into()
            }
            b"AUTH" if offer.may_login() => match own.words.is_empty() {
                true => return Err(Wrong::Argument),
                false => self.begin_auth(mail, offer, &own)?,
            },
            b"MAIL" | b"RCPT" if own.words.is_empty() => return Err(Wrong::Argument),
            b"MAIL" if !offer.may_login() || !offer.has(login::NONE) => {
                let line = shown(&own.line);
                let text = format!("client was rejected: \"{line}\"{IN_AUTH}");
                self.x.log(Level::Info, &text);
                return Err(Wrong::Login);
            }
            b"MAIL" if mail.from.is_none() => {
                mail.from = Some(own.line);
                ok()
            }
            b"RCPT" if mail.from.is_some() => {
                mail.forget();
                (mail.to, mail.way) = (own.line, Way::None);
                self.begin_login(mail)?;
                Vec::new()
            }
            b"MAIL" | b"RCPT" => return Err(Wrong::Order),
            _ => return Err(Wrong::Command),
        })
    }
    /// Begin with a way of SASL, which can have its first answer along with the command.
    fn begin_auth(&mut self, mail: &mut Mail, offer: &Offer<'_>, own: &Command) -> Said {
        const USER: &[u8] = b"VXNlcm5hbWU6";
        let (way, first) = match &own.words[..] {
            [way] => (way, None),
            [way, first] => (way, Some(first)),
            _ => return Err(Wrong::Command),
        };
        if !offer.may_login() {
            return Err(Wrong::Command);
        }
        let (ask, prompt) = match &way.to_ascii_uppercase()[..] {
            b"PLAIN" if offer.has(login::PLAIN) => (Ask::Both, Vec::new()),
            b"LOGIN" if offer.has_login() => (Ask::User, USER.into()),
            b"CRAM-MD5" if offer.has(login::CRAM) && first.is_none() => {
                if mail.salt.is_empty() {
                    mail.season();
                }
                (Ask::Cram, base64(&mail.salt))
            }
            b"EXTERNAL" if offer.has(login::EXTERNAL) => (Ask::External, USER.into()),
            _ => return Err(Wrong::Command),
        };
        mail.step = Step::More(ask);
        match first {
            Some(first) => self.take_login(mail, ask, first),
            None => return Ok(mail.prompt(&prompt)),
        }
        Ok(Vec::new())
    }
    fn take_login(&mut self, mail: &mut Mail, ask: Ask, text: &[u8]) {
        match mail.take(ask, text) {
            Ok(Some(next)) => {
                mail.step = Step::More(next);
                let text = mail.prompt(b"UGFzc3dvcmQ6");
                self.reply(&text);
            }
            Ok(None) => {
                if self.begin_login(mail).is_err() {
                    self.deny(mail, &Wrong::Command);
                }
            }
            Err(why) => {
                let command = mail.login(ask);
                let text = format!("client sent {why} in {command} command{IN_AUTH}");
                self.x.log(Level::Info, &text);
                mail.forget();
                self.deny(mail, &Wrong::Command);
            }
        }
    }
    fn begin_login(&mut self, mail: &mut Mail) -> Result<(), Wrong> {
        if !mail.is_clean() {
            mail.forget();
            return Err(Wrong::Command);
        }
        if let Some(talk) = &mut self.x.talk {
            talk.login = mail.user.clone().filter(|user| !user.is_empty());
        }
        mail.attempts += 1;
        mail.step = Step::Login;
        Ok(())
    }

    /// Look for the name of the client, and whether that name has its address.
    fn look_for_name(
        &mut self,
        mail: &mut Mail,
        is_readable: &mut bool,
        shared: &mut Shared,
    ) -> Result<Turn, Closed> {
        let owner = self.door.link.token.get();
        let own = self.settings.resolver.clone().zip(self.x.address());
        let Some((resolver, address)) = own else {
            self.open(mail);
            return Ok(Turn::On);
        };
        let has_name = mail.host != UNKNOWN;
        let answer = match &mail.lookup {
            Some(waiter) => waiter.lookup.answer(),
            None => {
                let time = Some(self.settings.resolver_timeout).filter(|time| !time.is_zero());
                mail.until = Instant::now() + time.unwrap_or(DAY);
                Some(match has_name {
                    false => resolver.ask_name(&shared.net, address, owner),
                    true => resolver.ask(&shared.net, &mail.host, owner),
                })
            }
        };
        let is_late = mail.until <= Instant::now();
        let code = match answer {
            Some(Answer::Later(waiter)) => {
                mail.lookup = Some(waiter);
                return self.wait_for_name(mail, is_readable, shared);
            }
            None if !is_late => return self.wait_for_name(mail, is_readable, shared),
            Some(Answer::Name(name)) if !has_name => {
                let is_sign = |byte: &u8| byte.is_ascii_alphanumeric() || b"-._".contains(byte);
                if !name.is_empty() && name.iter().all(is_sign) {
                    (mail.host, mail.lookup) = (name, None);
                    return Ok(Turn::On);
                }
                Some(NO_NAME)
            }
            Some(Answer::Addresses(all)) if has_name => {
                if !all.iter().any(|own| own.to_canonical() == address) {
                    mail.host = UNKNOWN.into();
                }
                mail.lookup = None;
                self.open(mail);
                return Ok(Turn::On);
            }
            Some(Answer::Name(_) | Answer::Addresses(_)) => Some(NO_NAME),
            Some(Answer::Nothing(code)) => Some(code),
            None => None,
        };
        let why = match code {
            Some(code) => resolver::reason(code),
            None => format!("{}: Operation timed out", relay::TIMED_OUT),
        };
        let text = match has_name {
            false => {
                format!("{address} could not be resolved ({why}) while in resolving client address")
            }
            true => {
                let name = shown(&mail.host);
                format!(
                    "\"{name}\" could not be resolved ({why}) while in resolving client hostname"
                )
            }
        };
        self.x.log(Level::Error, &text);
        let is_known = code == Some(NO_NAME);
        mail.host = if is_known { UNKNOWN } else { UNKNOWN_YET }.into();
        mail.lookup = None;
        self.open(mail);
        Ok(Turn::On)
    }

    /// Connect to a server, and have something said as soon as that is possible.
    fn call(&mut self, mail: &mut Mail, shared: &mut Shared, to: &Address, first: &[u8]) -> bool {
        let ways = Ways {
            protocol: Protocol::Http,
            from: None,
            keeps_alive: false,
            is_datagram: false,
            safety: None,
        };
        let owner = self.door.link.token.get();
        mail.heard.clear();
        mail.is_connected = false;
        mail.peer = Some(to.clone());
        match Socket::open(&shared.net, to, &ways, Start::default(), owner) {
            Ok(mut socket) => {
                socket.expect();
                let _ = socket.watch(Interest::Write);
                socket.put_ahead(first);
                mail.socket = Some(socket);
                true
            }
            Err(error) => {
                let (level, text) = not_connected(to, &error);
                let text = match mail.step {
                    Step::Ask => text.replace(" while connecting to upstream", ASKS),
                    _ => text,
                };
                self.x.log(level, &text);
                self.last_words(mail.broken());
                false
            }
        }
    }
    /// End with the client because of a server, which the log has to say.
    fn quit(&mut self, mail: &mut Mail, level: Level, text: &str, words: &[u8]) -> Turn {
        self.x.log(level, text);
        mail.socket = None;
        self.last_words(words);
        Turn::On
    }
    /// End with the client because of the server that knows the users.
    fn mistrust(&mut self, mail: &mut Mail, text: String) -> Result<Turn, Closed> {
        let broken = mail.broken();
        Ok(self.quit(mail, Level::Error, &(text + ASKS), broken))
    }
    /// Hear what a server says that has been called. True means that more came, and the end of it
    /// is an error without a cause.
    fn listen(mail: &mut Mail) -> std::io::Result<bool> {
        let Some(socket) = &mut mail.socket else {
            return Ok(false);
        };
        if !mail.is_connected {
            if !socket.is_connected()? {
                return Ok(false);
            }
            mail.is_connected = true;
        }
        let is_out = socket.flush()?;
        let _ = socket.watch(match is_out {
            true => Interest::Read,
            false => Interest::Both,
        });
        if !socket.has_input() {
            return Ok(false);
        }
        match socket.read(&mut mail.heard, 4096) {
            Ok(0) => Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(_) => Ok(true),
            Err(error) if is_early(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn ask_for_user(&mut self, mail: &mut Mail, shared: &mut Shared) {
        let settings = Rc::clone(&self.settings);
        let Some(authority) = &settings.mail.auth_http else {
            return self.last_words(mail.broken());
        };
        let mut request = self.question(mail, authority);
        mail.step = Step::Ask;
        self.deadline = Instant::now() + settings.mail.auth_http_timeout;
        self.call(mail, shared, &authority.address, &request);
        bu_sys::wipe(&mut request);
    }
    /// The question about a user.
    fn question(&self, mail: &Mail, authority: &Authority) -> Vec<u8> {
        let settings = &self.settings.mail;
        let mut out = [b"GET ", &authority.uri[..], b" HTTP/1.0\r\n"].concat();
        let mut field = |name: &str, value: &[u8]| {
            out.extend([name.as_bytes(), b": ", value, b"\r\n"].concat());
        };
        field("Host", &authority.host);
        field("Auth-Method", mail.way.name().as_bytes());
        field(
            "Auth-User",
            &escaped(mail.user.as_deref().unwrap_or_default()),
        );
        field("Auth-Pass", &escaped(&mail.password));
        if !mail.salt.is_empty() {
            field("Auth-Salt", &mail.salt);
        }
        field(
            "Auth-Protocol",
            match mail.kind {
                Mailing::Imap => b"imap",
                Mailing::Pop3 => b"pop3",
                Mailing::Smtp => b"smtp",
            },
        );
        field("Auth-Login-Attempt", mail.attempts.to_string().as_bytes());
        field("Client-IP", self.x.client().as_bytes());
        if mail.is_smtp() {
            field("Client-Host", &mail.host);
        }
        if mail.way == Way::None {
            let name = mail.hello.as_ref().map_or(&b""[..], |own| &own.1);
            field("Auth-SMTP-Helo", name);
            field("Auth-SMTP-From", mail.from.as_deref().unwrap_or_default());
            field("Auth-SMTP-To", &mail.to);
        }
        if let Some(origin) = self.x.link.origin.get() {
            for (name, end) in [("", &origin.client), ("Server-", &origin.server)] {
                field(&format!("Proxy-Protocol-{name}Addr"), end.text.as_bytes());
                let port = end.port.to_string();
                field(&format!("Proxy-Protocol-{name}Port"), port.as_bytes());
            }
        }
        if let Some(agreed) = self.x.link.agreed.get() {
            field("Auth-SSL", b"on");
            if let Some(version) = Fact::Protocol.of(agreed) {
                field("Auth-SSL-Protocol", &version);
            }
            field(
                "Auth-SSL-Cipher",
                agreed.suite().unwrap_or_default().as_bytes(),
            );
            let caller = agreed.caller.as_deref();
            let known = [
                ("Verify", Detail::Verified),
                ("Subject", Detail::Subject),
                ("Issuer", Detail::Issuer),
                ("Serial", Detail::Serial),
                ("Fingerprint", Detail::Fingerprint),
                ("Cert", Detail::Raw),
            ];
            for (name, detail) in known {
                if self.settings.ssl_verify_client == crate::callers::Demand::Off
                    || detail == Detail::Raw && !settings.auth_http_pass_client_cert
                {
                    continue;
                }
                let Some(value) = detail.of(caller) else {
                    continue;
                };
                let value = match detail {
                    Detail::Raw => escaped(&value),
                    // A name can have anything in it.
                    _ => value
                        .into_iter()
                        .map(|byte| if byte.is_ascii_control() { b'?' } else { byte })
                        .collect(),
                };
                field(&format!("Auth-SSL-{name}"), &value);
            }
        }
        for (name, value) in settings.auth_http_header.iter() {
            out.extend([name, &b": "[..], value, b"\r\n"].concat());
        }
        out.extend(b"\r\n");
        out
    }
    fn hear_verdict(&mut self, mail: &mut Mail, shared: &mut Shared) -> Result<Turn, Closed> {
        let who = match &self.settings.mail.auth_http {
            Some(own) => format!("auth http server {}", own.address),
            None => String::new(),
        };
        let is_over = match Self::listen(mail) {
            Ok(true) => false,
            Ok(false) => return Ok(Turn::Wait(Interest::Nothing)),
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => true,
            Err(error) if mail.is_connected => {
                return self.mistrust(mail, format!("recv() failed ({})", trouble(&error)))
            }
            Err(error) => {
                return self.mistrust(mail, format!("connect() failed ({})", cause(&error)))
            }
        };
        let mut verdict = match mailing::verdict(&mail.heard) {
            Ok(Some(verdict)) => verdict,
            Ok(None) if is_over => {
                return self.mistrust(mail, format!("{who} ended ahead of its answer"))
            }
            Ok(None) => return Ok(Turn::On),
            Err(text) => return self.mistrust(mail, format!("{who} {text}")),
        };
        mail.socket = None;
        bu_sys::wipe(&mut mail.heard);
        let status = verdict.status.take().unwrap_or_default();
        if status == b"WAIT" {
            self.pause(mail, verdict.wait, Then::AskAgain);
            return Ok(Turn::On);
        }
        if status.is_empty() {
            return self.mistrust(mail, format!("{who} did not send a status"));
        }
        if status != b"OK" {
            let why = shown(&status);
            let text = format!("client login failed: \"{why}\"{ASKS}");
            self.x.log(Level::Info, &text);
            let text = match mail.kind {
                Mailing::Imap => [&mail.tag, &b" NO "[..], &status, b"\r\n"].concat(),
                Mailing::Pop3 => [b"-ERR ", &status[..], b"\r\n"].concat(),
                Mailing::Smtp => {
                    let code = verdict.code.as_deref().unwrap_or(b"535 5.7.0");
                    [code, b" ", &status, b"\r\n"].concat()
                }
            };
            mail.forget();
            match verdict.wait {
                0 => self.last_words(&text),
                wait => self.pause(mail, wait, Then::Say(text)),
            }
            return Ok(Turn::On);
        }
        let (Some(server), Some(port)) = (verdict.server.take(), verdict.port.take()) else {
            return self.mistrust(mail, format!("{who} did not send server or port"));
        };
        match verdict.password.take() {
            Some(password) => {
                bu_sys::wipe(&mut mail.password);
                mail.password = password;
            }
            // What the client sent is no password.
            None if !matches!(mail.way, Way::Plain | Way::None) => {
                return self.mistrust(mail, format!("{who} did not send password"));
            }
            None => (),
        }
        if let Some(user) = verdict.user.take() {
            if let Some(talk) = &mut self.x.talk {
                talk.login = Some(user.clone());
            }
            mail.user = Some(user);
        }
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        let Ok(ip) = text(&server).parse::<IpAddr>() else {
            let server = shown(&server);
            return self.mistrust(
                mail,
                format!("{who} sent invalid server address:\"{server}\""),
            );
        };
        let port = match text(&port).parse::<u16>() {
            Ok(number) if number != 0 => number,
            _ => {
                let port = shown(&port);
                return self.mistrust(mail, format!("{who} sent invalid server port:\"{port}\""));
            }
        };
        let to = Address::Net(SocketAddr::new(ip, port));
        self.x.toward = to.to_string().into_bytes();
        mail.step = Step::Enter;
        self.deadline = Instant::now() + self.settings.mail.timeout;
        let first = match self.settings.mail.proxy_protocol {
            true => origin(&self.x),
            false => Vec::new(),
        };
        let settings = Rc::clone(&self.settings);
        mail.write_script(&settings.mail, self.x.address());
        self.call(mail, shared, &to, &first);
        Ok(Turn::On)
    }
    fn pause(&mut self, mail: &mut Mail, seconds: u64, then: Then) {
        let time = Duration::from_secs(seconds).clamp(PAUSE, DAY);
        self.deadline = Instant::now() + time;
        mail.step = Step::Pause(then);
    }

    /// Hand the user to the server of mail, and pass on what the two say from then on.
    fn enter_server(&mut self, mail: &mut Mail, is_readable: &mut bool) -> Result<Turn, Closed> {
        let settings = Rc::clone(&self.settings);
        let broken = mail.broken();
        let heard = match Self::listen(mail) {
            Ok(heard) => heard,
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                let text = "upstream prematurely closed connection".to_owned() + HEARS;
                return Ok(self.quit(mail, Level::Error, &text, broken));
            }
            Err(error) => {
                let (level, text) = match (&mail.peer, mail.is_connected) {
                    (Some(peer), false) => not_connected(peer, &error),
                    _ => (
                        Level::Error,
                        format!("recv() failed ({}){HEARS}", trouble(&error)),
                    ),
                };
                return Ok(self.quit(mail, level, &text, broken));
            }
        };
        if !heard && mail.heard.is_empty() {
            return Ok(Turn::Wait(Interest::Nothing));
        }
        let used = match mailing::judge(mail.expect, &mail.tag, &mail.heard) {
            Judged::Part if mail.heard.len() >= settings.mail.proxy_buffer => {
                let text = "upstream sent too long response line".to_owned() + HEARS;
                return Ok(self.quit(mail, Level::Error, &text, broken));
            }
            Judged::Part if heard => return Ok(Turn::On),
            Judged::Part => return Ok(Turn::Wait(Interest::Nothing)),
            Judged::Right(used) => used,
            Judged::Wrong(used) => {
                let passes = settings.mail.proxy_pass_error_message;
                let words = &mail.heard[..used];
                let why = shown(words.trim_ascii_end());
                let text = format!("upstream sent invalid response: \"{why}\"{HEARS}");
                let words = words.to_vec();
                return Ok(match passes {
                    true => self.quit(mail, Level::Info, &text, &words),
                    false => self.quit(mail, Level::Error, &text, broken),
                });
            }
        };
        self.deadline = Instant::now() + settings.mail.timeout;
        if let Some((mut text, expect)) = mail.script.pop_front() {
            // Nobody should have answered what is not said yet.
            mail.heard.clear();
            mail.expect = expect;
            if let Some(socket) = &mail.socket {
                socket.put_ahead(&text);
            }
            bu_sys::wipe(&mut text);
            return Ok(Turn::On);
        }
        // The server has the user. What it said last is for the client, except where the client
        // knows nothing of what was said.
        if mail.is_smtp() && mail.way != Way::None {
            self.back.bytes.extend(b"235 2.0.0 OK\r\n");
            mail.heard.drain(..used);
        }
        self.back.bytes.append(&mut mail.heard);
        self.x.log(Level::Info, "client logged in");
        let Some(socket) = mail.socket.take() else {
            return Ok(Turn::Over);
        };
        self.relay_mail(socket);
        *is_readable = true;
        Ok(Turn::On)
    }

    /// Nothing happened in time.
    pub(super) fn mail_is_late(&mut self, shared: &mut Shared) -> Result<(), Closed> {
        let Some(mut mail) = self.mail.take() else {
            return Err(silent(200));
        };
        let time = relay::timed_out();
        let time = time.trim_start_matches("upstream ").to_owned();
        let mut result = Ok(());
        match std::mem::replace(&mut mail.step, Step::Commands) {
            // The name says itself that it is late.
            Step::Name => mail.step = Step::Name,
            Step::Delay => {
                self.deadline = Instant::now() + self.settings.mail.timeout;
                self.say_hello(&mail);
            }
            Step::Pause(Then::AskAgain) => self.ask_for_user(&mut mail, shared),
            Step::Pause(Then::Say(text)) => self.reply(&text),
            Step::Ask => {
                if let Some(own) = &self.settings.mail.auth_http {
                    let text = format!("auth http server {} {time}{ASKS}", own.address);
                    self.x.log(Level::Error, &text);
                }
                mail.socket = None;
                self.last_words(mail.broken());
            }
            Step::Enter => {
                let doing = if mail.is_connected {
                    HEARS
                } else {
                    " while connecting to upstream"
                };
                self.x.log(Level::Error, &format!("upstream {time}{doing}"));
                mail.socket = None;
                self.last_words(mail.broken());
            }
            Step::Commands | Step::More(_) | Step::Upgrade | Step::Login => {
                result = Err(Closed {
                    text: format!("client {time}{IN_AUTH}"),
                    ..silent(200)
                });
            }
        }
        self.mail = Some(mail);
        result
    }
}
fn failed(call: &str, error: &std::io::Error) -> Closed {
    Closed {
        text: format!("{call} failed ({}){IN_AUTH}", trouble(error)),
        ..silent(200)
    }
}
