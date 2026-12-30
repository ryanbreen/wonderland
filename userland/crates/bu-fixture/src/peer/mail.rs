//! Mail servers for curl's cases. The name in EHLO says what the server can
//! do, one word after another with dots between them, and HELP answers with
//! every line that the server got, on any connection.
use super::{broker, directory, early, mailbox, media, share, socket, TIME};
use bu_http::auth::{base64, unbase64};
use bu_mac::{digest, hex, hmac, same};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    os::fd::AsFd,
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Mutex,
    },
    thread,
};

pub(super) const USER: &str = "ann";
pub(super) const PASSWORD: &str = "pw";
const TOKEN: &str = "tok";
/// The longest line that a client can send here.
const LINE: usize = 65536;

/// One connection, which can become a secure one.
pub(super) struct Link<'a> {
    wire: Option<Wire>,
    /// Whether the client said nothing so far.
    silent: bool,
    /// What the clients said on every connection.
    log: &'a Mutex<Vec<String>>,
}
enum Wire {
    Plain(TcpStream),
    Secure(Box<bu_tls::fixture::Server>),
}
impl Link<'_> {
    pub(super) fn note(&mut self, text: String) {
        self.silent = false;
        self.log.lock().unwrap().push(text);
    }
    /// What the clients said so far.
    pub(super) fn told(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
    pub(super) fn is_secure(&self) -> bool {
        matches!(self.wire, Some(Wire::Secure(_)))
    }
    pub(super) fn secure(&mut self) -> io::Result<()> {
        if let Some(Wire::Plain(stream)) = self.wire.take() {
            let site = bu_tls::fixture::Site::default();
            let server = bu_tls::fixture::accept(stream, &site)?;
            self.wire = Some(Wire::Secure(Box::new(server)));
            self.note("(TLS)".into());
        }
        Ok(())
    }
    fn byte(&mut self) -> io::Result<Option<u8>> {
        let mut byte = [0];
        let count = match &mut self.wire {
            Some(Wire::Plain(stream)) => stream.read(&mut byte)?,
            Some(Wire::Secure(server)) => server.read(&mut byte)?,
            None => 0,
        };
        Ok((count > 0).then_some(byte[0]))
    }
    /// A line without its end, or None after the last one.
    pub(super) fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        let line = self.unnoted()?;
        if let Some(line) = &line {
            self.note(line.escape_ascii().to_string());
        }
        Ok(line)
    }
    /// This many bytes, which need not end a line.
    pub(super) fn body(&mut self, size: usize) -> io::Result<()> {
        let body = self.take(size)?;
        self.note(body.escape_ascii().to_string());
        Ok(())
    }
    pub(super) fn take(&mut self, size: usize) -> io::Result<Vec<u8>> {
        super::check(size < LINE)?;
        let mut body = Vec::new();
        while body.len() < size {
            match self.byte()? {
                Some(byte) => body.push(byte),
                None => return Err(io::ErrorKind::UnexpectedEof.into()),
            }
        }
        Ok(body)
    }
    pub(super) fn unnoted(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut line = Vec::new();
        while let Some(byte) = self.byte()? {
            line.push(byte);
            if line.ends_with(b"\r\n") {
                line.truncate(line.len() - 2);
                return Ok(Some(line));
            }
            super::check(line.len() < LINE)?;
        }
        Ok(None)
    }
    pub(super) fn say(&mut self, text: &str) -> io::Result<()> {
        self.give(text.as_bytes())
    }
    pub(super) fn give(&mut self, bytes: &[u8]) -> io::Result<()> {
        match &mut self.wire {
            Some(Wire::Plain(stream)) => stream.write_all(bytes),
            Some(Wire::Secure(server)) => server.write_all(bytes),
            None => Ok(()),
        }
    }
    /// Leave the client with a reset. A close with bytes that nobody read does that on some
    /// systems, and FreeBSD ends the connection as usual.
    pub(super) fn reset(&mut self) -> io::Result<()> {
        match self.wire.take() {
            Some(Wire::Plain(stream)) => bu_sys::socket::reset_on_close(stream.as_fd()),
            _ => Ok(()),
        }
    }
    fn close(&mut self) -> io::Result<()> {
        match self.wire.take() {
            Some(Wire::Secure(server)) => server.close(),
            _ => Ok(()),
        }
    }
    /// Send a challenge and get the answer, without its Base64.
    fn ask(&mut self, lead: &str, text: &[u8]) -> io::Result<Vec<u8>> {
        self.challenge(lead, text)?;
        let line = self.line()?.unwrap_or_default();
        Ok(unbase64(&line).unwrap_or_default())
    }
    fn challenge(&mut self, lead: &str, text: &[u8]) -> io::Result<()> {
        self.say(&format!(
            "{lead}{}\r\n",
            String::from_utf8_lossy(&base64(text))
        ))
    }
    /// Hear out a mechanism of SASL. `lead` starts each challenge.
    pub(super) fn login(
        &mut self,
        name: &str,
        first: Option<&[u8]>,
        lead: &str,
    ) -> io::Result<bool> {
        let first = first.map(|text| unbase64(text).unwrap_or_default());
        let early = |this: &mut Self, text: &[u8]| match &first {
            Some(text) => Ok(text.clone()),
            None => this.ask(lead, text),
        };
        let bearer = |text: &[u8]| {
            let want = format!("\x01auth=Bearer {TOKEN}\x01\x01");
            text.ends_with(want.as_bytes())
        };
        Ok(match name {
            "PLAIN" => {
                let text = early(self, b"")?;
                let mut parts = text.split(|b| *b == 0).skip(1);
                parts.next() == Some(USER.as_bytes()) && parts.next() == Some(PASSWORD.as_bytes())
            }
            "LOGIN" => {
                let user = early(self, b"Username:")?;
                let password = self.ask(lead, b"Password:")?;
                user == USER.as_bytes() && password == PASSWORD.as_bytes()
            }
            "CRAM-MD5" => {
                let text = b"<1.2@mail.test>";
                let answer = self.ask(lead, text)?;
                let proof = hex(&hmac("md5", PASSWORD.as_bytes(), &[text]));
                same(&answer, format!("{USER} {proof}").as_bytes())
            }
            "DIGEST-MD5" => {
                let text = b"realm=\"mail.test\",nonce=\"n1\",qop=\"auth\",algorithm=md5-sess,charset=utf-8";
                self.challenge(lead, text)?;
                let answer = unbase64(&self.unnoted()?.unwrap_or_default()).unwrap_or_default();
                let answer = String::from_utf8_lossy(&answer);
                let known = proven(&answer);
                // The answer has a random part.
                let text = if known {
                    "(the right digest)"
                } else {
                    "(another digest)"
                };
                let own = answer.contains("digest-uri=\"own/");
                self.note(format!("{text}{}", if own { " for own" } else { "" }));
                if known {
                    self.ask(lead, b"rspauth=0")?;
                }
                known
            }
            // The second one never takes a session without a layer.
            "GSSAPI" | "GSSAPI-FALSE" => {
                self.challenge(lead, b"")?;
                let token = unbase64(&self.unnoted()?.unwrap_or_default()).unwrap_or_default();
                let Some((mut guest, answer)) = bu_krb5::fixture::accept(&token, b"") else {
                    self.note("(no ticket)".into());
                    return Ok(false);
                };
                self.note(format!("({} for {})", guest.client, guest.server));
                if !answer.is_empty() {
                    self.challenge(lead, &answer)?;
                    self.unnoted()?;
                }
                // Every layer is there, or only that with secrets, and room for 4096 bytes.
                let all = if name == "GSSAPI" { 7 } else { 4 };
                let layers = guest.context.wrap(&[all, 0, 16, 0], false);
                self.challenge(lead, &layers.map_err(io::Error::other)?)?;
                let token = self.unnoted()?.unwrap_or_default();
                if token == b"*" {
                    self.note("*".into());
                    return Ok(false);
                }
                let token = unbase64(&token).unwrap_or_default();
                let choice = guest.context.unwrap(&token).map_err(io::Error::other)?.0;
                self.note(format!("({})", choice.escape_ascii()));
                choice.starts_with(&[1])
            }
            "NTLM" => {
                early(self, b"")?;
                let answer = self.ask(lead, &super::web::plain_challenge())?;
                super::web::answer(&answer, PASSWORD.as_bytes()).is_some_and(|answer| answer.0)
            }
            "EXTERNAL" => early(self, b"")? == USER.as_bytes(),
            "XOAUTH2" | "OAUTHBEARER" => {
                let known = bearer(&early(self, b"")?);
                if !known {
                    self.ask(lead, b"{\"status\":\"401\"}")?;
                }
                known
            }
            _ => false,
        })
    }
}
/// Whether an answer of DIGEST-MD5 has the right proof (RFC 2831).
fn proven(answer: &str) -> bool {
    let field = |name: &str| {
        let at = answer
            .split(',')
            .find_map(|part| part.strip_prefix(name)?.strip_prefix('='));
        at.unwrap_or_default().trim_matches('"')
    };
    let (own, uri) = (field("cnonce"), field("digest-uri"));
    let secret = digest("md5", &[format!("{USER}:mail.test:{PASSWORD}").as_bytes()]);
    let one = hex(&digest("md5", &[&secret, format!(":n1:{own}").as_bytes()]));
    let two = hex(&digest("md5", &[format!("AUTHENTICATE:{uri}").as_bytes()]));
    let all = format!("{one}:n1:00000001:{own}:auth:{two}");
    let want = hex(&digest("md5", &[all.as_bytes()]));
    field("username") == USER
        && !own.is_empty()
        && same(field("response").as_bytes(), want.as_bytes())
}

/// Serve connections, side by side, until one says nothing. A client of MQTT that publishes
/// does not wait for an answer, so there the next one has to, or the log can have both mixed.
pub(super) fn serve(stream: TcpStream, listener: &TcpListener, id: &str) -> io::Result<()> {
    let log = Mutex::new(Vec::new());
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let ended = |worker: thread::ScopedJoinHandle<io::Result<()>>| {
            let panicked = |_| io::Error::other("fixture panicked");
            worker.join().map_err(panicked)?
        };
        let mut workers = Vec::new();
        let mut next = Some(stream);
        loop {
            if let Some(worker) = workers.pop_if(|_| id.starts_with("mqtt-")) {
                ended(worker)?;
            }
            let stream = match next.take() {
                Some(stream) => stream,
                None => listener.accept()?.0,
            };
            if done.load(SeqCst) {
                break;
            }
            workers.push(scope.spawn(|| {
                let served = serve_one(stream, id, &log);
                // After a failure no other client comes, and the loop above would wait forever.
                if !matches!(served, Ok(false)) {
                    done.store(true, SeqCst);
                    // This wakes the loop above.
                    TcpStream::connect(listener.local_addr()?)?;
                }
                served.map(drop)
            }));
        }
        for worker in workers {
            ended(worker)?;
        }
        Ok(())
    })
}
/// Whether the client said nothing.
fn serve_one(stream: TcpStream, id: &str, log: &Mutex<Vec<String>>) -> io::Result<bool> {
    // Answers go out in small pieces, and none waits for the client's receipt of the last.
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(TIME))?;
    stream.set_write_timeout(Some(TIME))?;
    let mut link = Link {
        wire: Some(Wire::Plain(stream)),
        silent: true,
        log,
    };
    let done = session(&mut link, id).and_then(|()| link.close());
    use io::ErrorKind::{BrokenPipe, ConnectionReset, NotConnected, UnexpectedEof};
    match done {
        // A client can leave at any time.
        Err(e)
            if [BrokenPipe, ConnectionReset, NotConnected, UnexpectedEof].contains(&e.kind()) => {}
        // A client that trusts no one says so.
        Err(e) if bu_tls::Fault::of(&e).is_some() => {}
        done => done?,
    }
    Ok(link.silent)
}
fn session(link: &mut Link, id: &str) -> io::Result<()> {
    let kind = id.split('-').next().unwrap_or_default();
    let secure = ["gophers", "imaps", "ldaps", "pop3s", "smbs", "smtps", "wss"];
    if secure.contains(&kind) {
        link.secure()?;
    }
    match kind {
        "dict" => early::dict(link, id),
        "gopher" | "gophers" => early::gopher(link, id),
        "ldap" | "ldaps" => directory::ldap(link, id),
        "mqtt" => broker::mqtt(link, id),
        "rtmp" => media::rtmp(link, id),
        "rtsp" => broker::rtsp(link, id),
        "smb" | "smbs" => share::smb(link, id),
        "telnet" => early::telnet(link, id),
        "imap" | "imaps" => mailbox::imap(link, id),
        "pop3" | "pop3s" => mailbox::pop3(link, id),
        "ws" | "wss" => socket::serve(link, id),
        _ => smtp(link, id),
    }
}

fn smtp(link: &mut Link, id: &str) -> io::Result<()> {
    if id == "smtp-busy" {
        link.say("554-No mail\r\n554 today\r\n")?;
        return link.line().map(drop);
    }
    link.say("220-mail.test\r\n220 ready\r\n")?;
    let mut able: Vec<String> = Vec::new();
    while let Some(line) = link.line()? {
        let line = String::from_utf8_lossy(&line).into_owned();
        let (word, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let can = |word: &str| able.iter().any(|own| own == word);
        match word {
            "EHLO" | "HELO" => {
                able = rest.split('.').map(Into::into).collect();
                let can = |word: &str| able.iter().any(|own| own == word);
                if word == "EHLO" && can("old") {
                    link.say("502 What?\r\n")?;
                    continue;
                }
                if can("silent") {
                    return link.line().map(drop);
                }
                let mut out = String::from("250-mail.test\r\n");
                if can("size") {
                    out += "250-SIZE 100000\r\n";
                }
                if can("utf8") {
                    out += "250-SMTPUTF8\r\n";
                }
                if can("tls") && matches!(link.wire, Some(Wire::Plain(_))) {
                    out += "250-STARTTLS\r\n";
                }
                let names = able
                    .iter()
                    .filter(|word| word.starts_with(|c: char| c.is_ascii_uppercase()));
                let names: Vec<_> = names.map(String::as_str).collect();
                if !names.is_empty() {
                    out += &format!("250-AUTH {}\r\n", names.join(" "));
                }
                if can("small") {
                    out.make_ascii_lowercase();
                }
                link.say(&(out + "250 HELP\r\n"))?;
            }
            "STARTTLS" if can("early") => {
                // What comes before TLS must not count after it.
                link.say("220 Go on\r\n250-mail.test\r\n250 AUTH PLAIN\r\n")?;
                link.secure()?;
            }
            "STARTTLS" if can("tls") => {
                link.say("220 Go on\r\n")?;
                link.secure()?;
            }
            "STARTTLS" => link.say("454 Not now\r\n")?,
            "AUTH" => {
                let (name, first) = match rest.split_once(' ') {
                    Some((name, first)) => (name, Some(first.as_bytes())),
                    None => (rest, None),
                };
                let known = link.login(name, first, "334 ")?;
                link.say(if known {
                    "235 Welcome\r\n"
                } else {
                    "535 Who?\r\n"
                })?;
            }
            "MAIL" if can("nomail") => link.say("451 Not now\r\n")?,
            "RCPT" if rest.contains("<no") => link.say("550 Nobody\r\n")?,
            "DATA" if can("nodata") => link.say("452 Full\r\n")?,
            "DATA" => {
                link.say("354 Go on\r\n")?;
                loop {
                    match link.line()? {
                        None => return Ok(()),
                        Some(line) if line == b"." => break,
                        Some(_) => {}
                    }
                }
                if can("cut") {
                    return Ok(());
                }
                link.say(if can("spam") {
                    "554 Spam\r\n"
                } else {
                    "250 Sent\r\n"
                })?;
            }
            "VRFY" if rest == "two" => {
                link.say("553-Which?\r\n553-<two@a.test>\r\n553 <two@b.test>\r\n")?
            }
            "VRFY" if rest.starts_with("no") => link.say("550 Nobody\r\n")?,
            "VRFY" => link.say(&format!("250 <{rest}>\r\n"))?,
            "HELP" if rest == "long" => {
                // A line without an end.
                for _ in 0..70 {
                    link.say(&"x".repeat(1024))?;
                }
                link.line()?;
                return Ok(());
            }
            "HELP" => {
                let lines = link
                    .told()
                    .iter()
                    .map(|l| format!("214-{l}\r\n"))
                    .collect::<String>();
                link.say(&(lines + "214 done\r\n"))?;
            }
            "NOOP" | "RSET" | "MAIL" | "RCPT" => link.say("250 OK\r\n")?,
            "QUIT" => return link.say("221 Bye\r\n"),
            _ => link.say("500 What?\r\n")?,
        }
    }
    Ok(())
}
