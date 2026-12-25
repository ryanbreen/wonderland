//! pop3:// and pop3s:// (RFC 1939, with the capabilities of RFC 2449, STLS from
//! RFC 2595, and AUTH from RFC 5034). A URL names a message to get. Without
//! one, the command lists the messages.
use super::{
    sasl::{self, Login, Turn},
    split,
    talk::{clean, failed, Talk, Upgrade, WEIRD},
    trace,
    transfer::Try,
    Result,
};
use bu_http::url::Url;
use bu_mac::{digest, hex};
use std::time::Instant;

/// What the server can do (`Talk::flags`).
const TLS: u32 = 1;
const USER: u32 = 2;

pub(crate) fn pop3(this: &mut Try, url: &Url, name: &'static str) -> Result<()> {
    let mut url = url.clone();
    let options = sasl::separate(&mut url);
    let login = Login::read(this, &url, options.as_deref(), "pop", &["APOP"]);
    let login = login.inspect_err(|_| this.info.ended = true)?;
    let mut talk = Talk::open(this, &url, name, name == "pop3s")?;
    if !talk.old {
        if let Err(error) = greet(this, &url, &login, &mut talk) {
            return Err(talk.fail(this, error));
        }
        // The time for connecting covers all of that.
        talk.begin(this);
        talk.farewell = b"QUIT\r\n".to_vec();
    }
    match ask(this, &url, &mut talk) {
        Ok(()) => {
            talk.leave(this);
            this.sink.finish()
        }
        Err(error) => Err(talk.fail(this, error)),
    }
}

/// What the server says to a command.
enum Says {
    Yes(Vec<u8>),
    No,
    /// A step of a login, with its text.
    More(Vec<u8>),
}
fn hear(this: &mut Try, talk: &mut Talk) -> Result<Says> {
    loop {
        let line = talk.line(this)?;
        let text = line.trim_ascii_end();
        if text.starts_with(b"+OK") {
            return Ok(Says::Yes(text.to_vec()));
        } else if text.starts_with(b"-ERR") {
            return Ok(Says::No);
        } else if let Some(text) = text.strip_prefix(b"+") {
            return Ok(Says::More(text.trim_ascii().to_vec()));
        }
        // Anything else is no reply, and the reference skips it.
    }
}
/// The same for a command that needs nothing more from this side.
fn agreed(this: &mut Try, talk: &mut Talk) -> Result<bool> {
    loop {
        match hear(this, talk)? {
            Says::Yes(_) => return Ok(true),
            Says::No => return Ok(false),
            Says::More(_) => {}
        }
    }
}

/// Everything before the first command of the user.
fn greet(this: &mut Try, url: &Url, login: &Login, talk: &mut Talk) -> Result<()> {
    let opts = this.opts;
    let Says::Yes(hello) = hear(this, talk)? else {
        return Err(failed(8, "Got unexpected pop3-server response".into()));
    };
    let tls = Upgrade::read(opts);
    let must = tls == Upgrade::Must;
    let mut offered = abilities(this, talk)?;
    if !talk.secure && tls != Upgrade::No {
        if talk.flags & TLS != 0 {
            talk.say(b"STLS")?;
            if agreed(this, talk)? {
                talk.upgrade(this, url)?;
                // Nothing that came before TLS counts (RFC 2595 section 4).
                offered = abilities(this, talk)?;
            } else if must {
                return Err(failed(64, "STARTTLS denied".into()));
            }
        } else if must {
            return Err(failed(64, "STLS not supported.".into()));
        }
    }
    if !login.wanted() {
        return Ok(());
    }
    let (user, password) = login.pair();
    let stamp = stamp(&hello);
    if login.able(&offered) {
        // The first command of a mechanism has 255 bytes with its end (RFC
        // 5034 section 4).
        let early = opts.has("sasl-ir").then_some(255 - 8);
        login.prove(&offered, early, &mut Exchange { this, talk })
    } else if let Some(stamp) = stamp.filter(|_| login.falls("APOP")) {
        // RFC 1939 section 7.
        let proof = hex(&digest("md5", &[stamp, password]));
        talk.say(&[b"APOP ", user, b" ", proof.as_bytes()].concat())?;
        match agreed(this, talk)? {
            true => Ok(()),
            false => Err(failed(67, "Authentication failed: 45".into())),
        }
    } else if login.falls("USER") && talk.flags & USER != 0 {
        for command in [[b"USER ", user], [b"PASS ", password]] {
            talk.say(&command.concat())?;
            if !agreed(this, talk)? {
                return Err(failed(67, "Access denied. -".into()));
            }
        }
        Ok(())
    } else {
        login.prove(&offered, None, &mut Exchange { this, talk })
    }
}
/// The part of a greeting that a proof of APOP covers.
fn stamp(hello: &[u8]) -> Option<&[u8]> {
    let start = hello.iter().position(|b| *b == b'<')?;
    let end = start + hello[start..].iter().position(|b| *b == b'>')?;
    let text = &hello[start..=end];
    Some(text).filter(|text| text.contains(&b'@'))
}
/// Hear what the server can do. The result is its mechanisms.
fn abilities(this: &mut Try, talk: &mut Talk) -> Result<Vec<&'static str>> {
    talk.flags = 0;
    let mut offered = Vec::new();
    talk.say(b"CAPA")?;
    if !agreed(this, talk)? {
        // An old server knows this login and no other.
        talk.flags = USER;
        return Ok(offered);
    }
    loop {
        let line = talk.line(this)?;
        // Capitals and small letters are the same here (RFC 2449 section 3).
        let text = line.trim_ascii_end().to_ascii_uppercase();
        let (word, rest) = split(&text, b' ');
        match word {
            b"." => return Ok(offered),
            b"STLS" => talk.flags |= TLS,
            b"USER" => talk.flags |= USER,
            b"SASL" => {
                for word in rest.split(|b| *b == b' ') {
                    let name = sasl::known(word);
                    offered.extend(name.filter(|name| !offered.contains(name)));
                }
            }
            _ => {}
        }
    }
}

struct Exchange<'a, 'b, 'o> {
    this: &'a mut Try<'b, 'o>,
    talk: &'a mut Talk,
}
impl Exchange<'_, '_, '_> {
    fn turn(&mut self) -> Result<Turn> {
        Ok(match hear(self.this, self.talk)? {
            Says::Yes(_) => Turn::Done,
            Says::No => Turn::Denied,
            Says::More(text) => Turn::More(text),
        })
    }
}
impl sasl::Channel for Exchange<'_, '_, '_> {
    fn begin(&mut self, mechanism: &str, first: Option<&[u8]>) -> Result<Turn> {
        let mut line = [b"AUTH ", mechanism.as_bytes()].concat();
        if let Some(first) = first {
            line.push(b' ');
            line.extend(first);
        }
        self.talk.say(&line)?;
        self.turn()
    }
    fn answer(&mut self, text: &[u8]) -> Result<Turn> {
        self.talk.say(text)?;
        self.turn()
    }
    fn limit(&self) -> Option<Instant> {
        self.talk.limit()
    }
}

/// Whether the reply to a command goes on after its first line. `about` tells
/// that the command is about one message.
fn long(command: &[u8], about: bool) -> bool {
    match &command.to_ascii_uppercase()[..] {
        b"LIST" | b"UIDL" => !about,
        b"APOP" | b"AUTH" | b"DELE" | b"NOOP" | b"PASS" | b"QUIT" | b"RSET" | b"STAT" | b"STLS"
        | b"USER" | b"UTF8" => false,
        _ => true,
    }
}
fn ask(this: &mut Try, url: &Url, talk: &mut Talk) -> Result<()> {
    let opts = this.opts;
    let path = url.path();
    let message = clean(path.strip_prefix(b"/").unwrap_or(path))?;
    let mut line = match opts.get("request") {
        Some(own) => clean(own)?,
        None if message.is_empty() || opts.has("list-only") => b"LIST".to_vec(),
        None => b"RETR".to_vec(),
    };
    if !message.is_empty() {
        line.push(b' ');
        line.extend(message);
    }
    talk.say(&line)?;
    if !agreed(this, talk)? {
        return Err(WEIRD);
    }
    let word = split(&line, b' ').0;
    if !long(word, line.len() > word.len()) {
        return Ok(());
    }
    let mut dots = Dots::Start;
    let mut any = false;
    // With -I, the reference leaves the message on the connection, where the
    // next transfer takes it for a reply. This one reads it.
    let head = opts.has("head");
    let whole = talk.stream(this, &mut |bytes, out| {
        let done = dots.read(bytes, out);
        any |= !out.is_empty();
        if done.is_some() && !any {
            // As in the reference, a body has the end of a line at least.
            out.extend(b"\r\n");
        }
        if head {
            out.clear();
        }
        // The trace shows each line and its end, as in the reference.
        for line in out.split_inclusive(|b| *b == b'\n') {
            let text = line.strip_suffix(b"\r\n").unwrap_or(line);
            let parts = [text, &line[text.len()..]];
            let parts = parts.into_iter().filter(|part| !part.is_empty());
            parts.for_each(trace::got);
        }
        done
    })?;
    // The reference calls a message whole that the end of the connection cuts.
    match whole {
        true => Ok(()),
        false => Err((18, "partial file")),
    }
}

/// Where a body stands with the dots at the starts of its lines (RFC 1939
/// section 3).
#[derive(Clone, Copy)]
enum Dots {
    Start,
    Dot,
    DotReturn,
    Middle,
    Return,
}
impl Dots {
    /// Add what the bytes mean to `out`. At the end of the body, the result is
    /// how many of them belong to it.
    fn read(&mut self, bytes: &[u8], out: &mut Vec<u8>) -> Option<usize> {
        for (at, &byte) in bytes.iter().enumerate() {
            let before = *self;
            *self = match (before, byte) {
                (Self::Start, b'.') => Self::Dot,
                (Self::Dot, b'\r') => Self::DotReturn,
                (Self::DotReturn, b'\n') => return Some(at + 1),
                _ => {
                    // A dot before another one is not a part of the line. A
                    // server has no reason to send any other line that starts
                    // with one, and the reference keeps its dot.
                    match before {
                        Self::Dot if byte != b'.' => out.push(b'.'),
                        Self::DotReturn => out.extend(b".\r"),
                        _ => {}
                    }
                    out.push(byte);
                    match (before, byte) {
                        (Self::Return, b'\n') => Self::Start,
                        (_, b'\r') => Self::Return,
                        _ => Self::Middle,
                    }
                }
            };
        }
        None
    }
}

#[test]
fn bodies() {
    for (text, want, rest) in [
        ("a\r\n.\r\n", "a\r\n", 0),
        ("a\r\n..\r\n...b\r\n.\r\n+OK", "a\r\n.\r\n..b\r\n", 3),
        ("a\n.\nb\r.\r\n.\r\n", "a\n.\nb\r.\r\n", 0),
        (".\r\n", "", 0),
        (".b\r\n.\rc\r\n.\r\n", ".b\r\n.\rc\r\n", 0),
    ] {
        // The pieces of a body can end anywhere.
        for size in 1..=text.len() {
            let (mut dots, mut out, mut end) = (Dots::Start, Vec::new(), None);
            for (at, piece) in text.as_bytes().chunks(size).enumerate() {
                end = dots.read(piece, &mut out).map(|n| at * size + n);
                if end.is_some() {
                    break;
                }
            }
            assert_eq!(out, want.as_bytes(), "{text:?}");
            assert_eq!(end, Some(text.len() - rest));
        }
    }
}
#[test]
fn greetings() {
    let own: &[u8] = b"<1896.697170952@dbc.mtview.ca.us>";
    let hello = [b"+OK POP3 server ready ", own].concat();
    assert_eq!(stamp(&hello), Some(own));
    // The example of RFC 1939 section 7.
    assert_eq!(
        hex(&digest("md5", &[own, b"tanstaaf"])),
        "c4c9334bac560ecc979e58001b3e22fb"
    );
    assert_eq!(stamp(b"+OK <hi>"), None);
}
