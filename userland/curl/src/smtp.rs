//! smtp:// and smtps:// (RFC 5321, with STARTTLS from RFC 3207 and AUTH from
//! RFC 4954). A mail goes out for -T or -F with --mail-rcpt. Without one, the
//! command asks about addresses or for help.
use super::{
    idn, meter,
    options::Options,
    output::FULL,
    sasl::{self, Login, Turn},
    talk::{failed, Talk, Upgrade, URL, WEIRD},
    trace,
    transfer::{sending, transport, Try},
    Result,
};
use bu_http::url::{decode, Url};
use std::{io::Write, os::unix::ffi::OsStrExt};

/// What the server can do (`Talk::flags`).
const SIZE: u32 = 1;
const WIDE: u32 = 2;
const TLS: u32 = 4;
const AUTH: u32 = 8;
/// The user logged in on this connection.
const KNOWN: u32 = 16;

pub(crate) fn smtp(this: &mut Try, url: &Url, name: &'static str) -> Result<()> {
    let opts = this.opts;
    let mut url = url.clone();
    let options = sasl::separate(&mut url);
    let login = Login::read(opts, &url, options.as_deref(), "smtp", &[]);
    let login = login.inspect_err(|_| this.info.ended = true)?;
    let hello = decode(url.path().strip_prefix(b"/").unwrap_or_default());
    let mut talk = Talk::open(this, &url, name, name == "smtps")?;
    if !talk.old {
        if let Err(error) = greet(this, &url, &login, hello, &mut talk) {
            return Err(talk.fail(this, error));
        }
        // The time for connecting covers all of that.
        talk.begin(this);
        talk.farewell = b"QUIT\r\n".to_vec();
    }
    let done = match this.body {
        Some(_) if (this.put || mails(opts)) && opts.has("mail-rcpt") => send(this, &mut talk),
        _ => ask(this, &mut talk),
    };
    match done {
        Ok(ended) => {
            talk.leave(this);
            ended?;
            this.sink.finish()
        }
        Err(error) => Err(talk.fail(this, error)),
    }
}
fn mails(opts: &Options) -> bool {
    opts.has("form") || opts.has("form-string")
}

/// A reply of the server. Each of its lines goes to `each` with its code.
fn reply(
    this: &mut Try,
    talk: &mut Talk,
    mut each: impl FnMut(&mut Try, u16, &[u8]) -> Result<()>,
) -> Result<u16> {
    loop {
        let line = talk.line(this)?;
        let digits = line.get(..3).filter(|d| d.iter().all(u8::is_ascii_digit));
        // Anything else is no part of a reply, and the reference skips it.
        let Some(digits) = digits else {
            continue;
        };
        let code = digits
            .iter()
            .fold(0, |all, d| all * 10 + u16::from(d - b'0'));
        each(this, code, &line)?;
        if line.get(3) != Some(&b'-') {
            this.info.status = code;
            return Ok(code);
        }
    }
}
fn code(this: &mut Try, talk: &mut Talk) -> Result<u16> {
    reply(this, talk, |_, _, _| Ok(()))
}

/// Everything before the first mail of a connection.
fn greet(
    this: &mut Try,
    url: &Url,
    login: &Login,
    mut hello: Vec<u8>,
    talk: &mut Talk,
) -> Result<()> {
    let opts = this.opts;
    if hello.iter().any(u8::is_ascii_control) {
        return Err(URL);
    }
    let first = code(this, talk)?;
    if first / 100 != 2 {
        return Err(failed(
            8,
            format!("Got unexpected smtp-server response: {first}"),
        ));
    }
    if hello.is_empty() {
        let node = bu_sys::system_fields()
            .ok()
            .map(|fields| fields[1].as_bytes().to_vec());
        hello = node.unwrap_or_else(|| b"localhost".to_vec());
    }
    let tls = Upgrade::read(opts);
    let must = tls == Upgrade::Must;
    let mut offered = extend(this, &hello, must, talk)?;
    if !talk.secure && tls != Upgrade::No {
        if talk.flags & TLS == 0 {
            if must {
                return Err(failed(64, "STARTTLS not supported.".into()));
            }
        } else {
            talk.say(b"STARTTLS")?;
            let code = code(this, talk)?;
            if code == 220 {
                talk.upgrade(this, &url.host)?;
                // Nothing that came before TLS counts (RFC 3207 section 4.2).
                offered = extend(this, &hello, must, talk)?;
            } else if must {
                return Err(failed(64, format!("STARTTLS denied, code {code}")));
            }
        }
    }
    if login.wanted() && talk.flags & AUTH != 0 {
        // The first command of a mechanism has 512 bytes with its end (RFC
        // 4954 section 4).
        let early = opts.has("sasl-ir").then_some(512 - 8);
        login.prove(&offered, early, &mut Exchange { this, talk })?;
        talk.flags |= KNOWN;
    }
    Ok(())
}
/// Say hello, and hear what the server can do. The result is its mechanisms.
fn extend(this: &mut Try, hello: &[u8], must: bool, talk: &mut Talk) -> Result<Vec<&'static str>> {
    let mut flags = 0;
    let mut offered = Vec::new();
    talk.say(&[b"EHLO ", hello].concat())?;
    let ehlo = reply(this, talk, |_, code, line| {
        let text = line.get(4..).unwrap_or_default().trim_ascii_end();
        let (word, rest) =
            text.split_at(text.iter().position(|b| *b == b' ').unwrap_or(text.len()));
        if code / 100 == 2 {
            // Capitals and small letters are the same here (RFC 5321 section
            // 2.4). The reference takes only capitals, and so it can send a
            // mail without TLS or a login that the server offers.
            match &word.to_ascii_uppercase()[..] {
                b"SIZE" => flags |= SIZE,
                b"SMTPUTF8" => flags |= WIDE,
                b"STARTTLS" => flags |= TLS,
                b"AUTH" => {
                    flags |= AUTH;
                    for word in rest.split(u8::is_ascii_whitespace) {
                        let name = sasl::known(&word.to_ascii_uppercase());
                        offered.extend(name.filter(|name| !offered.contains(name)));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    })?;
    if ehlo / 100 != 2 {
        // An old server has no extensions, so none of the login either.
        (flags, offered) = (0, Vec::new());
        let mut last = ehlo;
        if !must || talk.secure {
            talk.say(&[b"HELO ", hello].concat())?;
            last = code(this, talk)?;
        }
        if last / 100 != 2 {
            return Err(failed(9, format!("Remote access denied: {last}")));
        }
    }
    talk.flags = flags;
    Ok(offered)
}

struct Exchange<'a, 'b, 'o> {
    this: &'a mut Try<'b, 'o>,
    talk: &'a mut Talk,
}
impl Exchange<'_, '_, '_> {
    fn turn(&mut self) -> Result<Turn> {
        let mut text = Vec::new();
        let code = reply(self.this, self.talk, |_, _, line| {
            text = line.get(4..).unwrap_or_default().trim_ascii().to_vec();
            Ok(())
        })?;
        Ok(match code {
            334 => Turn::More(text),
            code if code / 100 == 2 => Turn::Done,
            _ => Turn::Denied,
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
}

/// An address for a command: with the name of its host as DNS has it, and
/// whether it still has letters outside ASCII.
fn address(text: &[u8]) -> Result<(Vec<u8>, bool)> {
    let text = text.strip_prefix(b"<").unwrap_or(text);
    let text = text.strip_suffix(b">").unwrap_or(text);
    if text.iter().any(u8::is_ascii_control) {
        return Err(URL);
    }
    let Some(at) = text.iter().rposition(|b| *b == b'@') else {
        return Ok((text.to_vec(), !text.is_ascii()));
    };
    let (user, host) = text.split_at(at + 1);
    let host = idn::ascii(host).unwrap_or_else(|| host.to_vec());
    let whole = [user, &host].concat();
    let wide = !whole.is_ascii();
    Ok((whole, wide))
}

/// Commands without a mail: VRFY or that of -X for each address, or HELP. The
/// lines of the replies are the output.
fn ask(this: &mut Try, talk: &mut Talk) -> Result<Result<()>> {
    let opts = this.opts;
    let own = opts.get("request");
    let mut lines = Vec::new();
    for text in opts.all("mail-rcpt") {
        if let Some(own) = own {
            lines.push([own, b" ", text].concat());
            continue;
        }
        let (address, wide) = address(text)?;
        let mut line = [b"VRFY ", &address[..]].concat();
        if wide && talk.flags & WIDE != 0 {
            line.extend(b" SMTPUTF8");
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(own.unwrap_or(b"HELP").to_vec());
    }
    let quiet = opts.has("head");
    for line in lines {
        talk.say(&line)?;
        let code = reply(this, talk, |this, code, line| {
            if quiet || !fine(code) {
                return Ok(());
            }
            trace::got(line);
            meter::got(line.len());
            let written = this.sink.write_all(line);
            this.info.size = this.sink.count;
            written.map_err(|_| this.sink.cause(FULL))
        })?;
        if !fine(code) {
            return Err(failed(8, format!("Command failed: {code}")));
        }
    }
    Ok(Ok(()))
}
/// 553 tells that several users have the name (RFC 5321 section 3.5.1).
fn fine(code: u16) -> bool {
    code / 100 == 2 || code == 553
}

/// Send the mail. The inner result is about a mail that the server refuses at
/// its end, after which the session goes on.
fn send(this: &mut Try, talk: &mut Talk) -> Result<Result<()>> {
    let opts = this.opts;
    let Some(body) = this.body else {
        return Ok(Ok(()));
    };
    let to = opts
        .all("mail-rcpt")
        .map(address)
        .collect::<Result<Vec<_>>>()?;
    let (from, wide) = address(opts.get("mail-from").unwrap_or_default())?;
    let mut line = [b"MAIL FROM:<", &from[..], b">"].concat();
    let mut wide = wide || to.iter().any(|(_, wide)| *wide);
    if let Some(auth) = opts.get("mail-auth").filter(|_| talk.flags & KNOWN != 0) {
        let (auth, other) = address(auth)?;
        line.extend([b" AUTH=<", &auth[..], b">"].concat());
        wide |= other;
    }
    // The size is that of the file. The dots that the mail needs and the ends
    // of lines from --crlf do not count.
    let size = if !this.put {
        Some(body.bytes.len() as u64).filter(|_| body.sized && !opts.has("crlf"))
    } else {
        let name = this.job.upload.as_deref().unwrap_or_default();
        let name = Some(name).filter(|name| !matches!(name, [b'-'] | [b'.']));
        let path = name.map(std::ffi::OsStr::from_bytes);
        path.and_then(|path| std::fs::metadata(path).ok())
            .map(|m| m.len())
    };
    let size = size.filter(|size| *size > 0 && talk.flags & SIZE != 0);
    if let Some(size) = size {
        line.extend(format!(" SIZE={size}").bytes());
    }
    if wide && talk.flags & WIDE != 0 {
        line.extend(b" SMTPUTF8");
    }
    talk.say(&line)?;
    let answer = code(this, talk)?;
    if answer / 100 != 2 {
        return Err(failed(55, format!("MAIL failed: {answer}")));
    }
    let forgiving = opts.has("mail-rcpt-allowfails");
    let (mut taken, mut last) = (false, 0);
    for (to, _) in to {
        talk.say(&[b"RCPT TO:<", &to[..], b">"].concat())?;
        let answer = code(this, talk)?;
        if answer / 100 == 2 {
            taken = true;
        } else if forgiving {
            last = answer;
        } else {
            return Err(failed(55, format!("RCPT failed: {answer}")));
        }
    }
    if !taken {
        return Err(failed(55, format!("RCPT failed: {last} (last error)")));
    }
    talk.say(b"DATA")?;
    let answer = code(this, talk)?;
    if answer != 354 {
        return Err(failed(55, format!("DATA failed: {answer}")));
    }
    // A form keeps the ends of its lines until now.
    let converted = (!this.put && opts.has("crlf")).then(|| super::transfer::lines(&body.bytes));
    let bytes = converted.as_deref().unwrap_or(&body.bytes);
    let mut text = stuffed(bytes);
    let known = size.is_some() || body.sized;
    let end: &[u8] = if text.is_empty() || text.ends_with(b"\r\n") {
        b".\r\n"
    } else {
        b"\r\n.\r\n"
    };
    meter::upload(known.then_some(bytes.len() as u64));
    let mut last = &b""[..];
    if known {
        text.extend(end);
    } else {
        last = end;
    }
    let mut paced = bu_http::Paced::new(talk.wire()?, opts.size("limit-rate"), this.deadline);
    let mut count = 0;
    for piece in text.chunks(1 << 16).chain([last]).filter(|p| !p.is_empty()) {
        paced.write_all(piece).map_err(sending)?;
        trace::sent(piece);
        meter::sent(piece.len());
        count += piece.len() as u64;
        this.info.uploaded = count;
        this.info.asked = count;
    }
    paced.flush().map_err(transport)?;
    trace::info(&format!("upload completely sent off: {count} bytes"));
    let answer = code(this, talk)?;
    Ok(if answer == 250 { Ok(()) } else { Err(WEIRD) })
}
/// A line that starts with a dot gets another one (RFC 5321 section 4.5.2).
fn stuffed(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 64);
    for (at, &byte) in bytes.iter().enumerate() {
        if byte == b'.' && (at == 0 || bytes[..at].ends_with(b"\r\n")) {
            out.push(b'.');
        }
        out.push(byte);
    }
    out
}

#[test]
fn addresses_and_dots() {
    for (text, want, wide) in [
        ("a@x.test", "a@x.test", false),
        ("<a@x.test>", "a@x.test", false),
        ("a", "a", false),
        ("a@\u{e9}.test", "a@xn--9ca.test", false),
        ("\u{e9}@x.test", "\u{e9}@x.test", true),
    ] {
        assert_eq!(address(text.as_bytes()).unwrap(), (want.into(), wide));
    }
    assert!(address(b"a>\r\nRSET").is_err());
    assert_eq!(stuffed(b".\r\n.a\n.b\r\n\r\n."), b"..\r\n..a\n.b\r\n\r\n..");
}
