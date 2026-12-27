//! rtsp:// (RFC 2326). As in the reference, the command asks a server what it
//! can do, with OPTIONS for the server as a whole, and the reply is its header.
//! No stream starts, so the media that a server sends on its own go by.
use super::{
    door::{Door, Handshake, Pass},
    login, message,
    output::{How, FULL},
    request, sign, split,
    talk::{self, failed, Talk, WEIRD},
    trace,
    transfer::{check_range, held, hops, now, sending, Try, LARGE},
    Error, Result,
};
use bu_http::{url::Url, Response};
use std::{io::Write, time::Instant};

const VERSION: &[u8] = b"RTSP/1.0";
/// The most bytes of the header of a reply, as for HTTP.
const LONGEST: usize = 64 << 10;
/// The status of an answer to another request, or of a request that would
/// have a number of its own.
const NUMBER: u8 = 85;
const SILENT: Error = (52, "Empty reply from server");
const LONG: Error = (56, "Too large response headers");

pub(crate) fn rtsp(this: &mut Try, url: &Url) -> Result<()> {
    let opts = this.opts;
    login::printable(opts, url)?;
    // The request is about the server and not about the path of the URL.
    let mut all = url.clone();
    all.target = b"*".to_vec();
    let known = match this.away {
        true => login::beyond(opts, url)?,
        false => login::login(opts, url)?,
    };
    let signs = opts.has("aws-sigv4");
    let signer = known.as_ref().filter(|_| signs);
    let login = known.clone().filter(|_| !signs);
    let mut door = Door::server(opts, &all, login, !this.away).until(this.deadline);
    // How far NTLM is, if the user asks for it.
    let mut shake = Handshake::default();
    loop {
        let mut talk = Talk::open(this, url, "rtsp", false)?;
        talk.connection.settle(opts, this.deadline);
        let pass = match signer {
            Some(login) => {
                let goes = |name: &[u8], _: &[u8]| {
                    request::goes(name, (!this.away, false), this.info.proxied)
                };
                let place = (url, &goes as &dyn Fn(&[u8], &[u8]) -> bool);
                let login = (&login.user[..], &login.password[..]);
                sign::pass(opts, place, login, b"OPTIONS", None, None, now())
            }
            None => door.pass(&mut shake, &all, (b"OPTIONS", b"*", b"")),
        };
        let number = talk.count + 1;
        let text = match pass.and_then(|pass| header(this, number, pass)) {
            Ok(text) => text,
            Err(error) => {
                trace::info(error.1);
                talk.leave(this);
                return Err(error);
            }
        };
        talk.count = number;
        if trace::on() {
            this.identify(&text, known.is_some());
        }
        trace::asked(&text);
        if let Err(error) = talk.give(&text) {
            return Err(talk.fail(this, sending(error)));
        }
        this.info.asked += text.len() as u64;
        trace::info("Request completely sent off");
        let (reply, size) = match answer(this, &mut talk) {
            Ok(reply) => reply,
            Err(error) if error == SILENT => {
                talk.close(this);
                return Err(error);
            }
            Err(error) => return Err(talk.fail(this, error)),
        };
        let status = reply.status;
        let again =
            status == 401 && !signs && door.refused(&mut shake, &all, &reply, lasts(&reply));
        super::door::complain(door.failed.take());
        if again {
            trace::info("Ignoring the response-body");
        }
        trace::answered(b"\r\n");
        let result = match again {
            true if this.info.hops == hops(opts) => {
                let text = format!("Maximum ({}) redirects followed", this.info.hops);
                Err(message(47, text))
            }
            true => {
                if let Some(text) = astray(&talk, &reply) {
                    trace::info(&text);
                }
                match shake.begun() {
                    true => drain(&mut talk, size),
                    false => {
                        skip(&mut talk, size);
                        Ok(())
                    }
                }
            }
            false => match status {
                401 => Ok(()),
                _ => door.proven(&all, &reply),
            }
            .and_then(|()| check(this, &mut talk, &reply, size)),
        };
        match result {
            // As in the reference, a connection ends after a body, whose rest
            // can still be on its way. NTLM is about the connection, so it stays.
            Ok(()) if size > 0 && !(again && shake.begun()) => talk.close(this),
            Err(error) if error.0 != NUMBER || size > 0 => return Err(talk.fail(this, error)),
            _ => talk.leave(this),
        }
        result?;
        if !again {
            this.sink.finish()?;
            return match status >= 400 && opts.has("fail-with-body") {
                true => Err(refusal(status)),
                false => Ok(()),
            };
        }
        let shown = String::from_utf8_lossy(&this.info.effective);
        trace::info(&format!("Issue another request to this URL: '{shown}'"));
        this.info.hops += 1;
        this.info.redirect = this.info.start.elapsed();
        this.info.hop = Instant::now();
    }
}

fn refusal(status: u16) -> Error {
    message(22, format!("The requested URL returned error: {status}"))
}
/// Whether the server takes another request on the connection. Unlike in HTTP, a reply without a
/// length has no body (section 4.4), so it does not end with the connection.
fn lasts(reply: &Response) -> bool {
    let mut words = reply
        .headers(b"Connection")
        .flat_map(|value| value.split(|b| *b == b','));
    !words.any(|word| word.trim_ascii().eq_ignore_ascii_case(b"close"))
}
/// What to say of a reply that has the number of another request.
fn astray(talk: &Talk, reply: &Response) -> Option<String> {
    let count = talk.count;
    let own = reply.header(b"cseq").and_then(number).unwrap_or(0);
    let text = format!("The CSeq of this request {count} did not match the response {own}");
    (own != count).then_some(text)
}
/// The number in a CSeq field.
fn number(value: &[u8]) -> Option<u32> {
    let digits = value.iter().take_while(|b| b.is_ascii_digit()).count();
    std::str::from_utf8(&value[..digits]).ok()?.parse().ok()
}

/// The request with this number (sections 6 and 12.17).
fn header(this: &Try, count: u32, pass: Pass) -> Result<Vec<u8>> {
    let opts = this.opts;
    // The fields of -H come last, but for Transport.
    let (mut transport, mut given, mut names) = (Vec::new(), Vec::new(), Vec::new());
    for row in &opts.headers {
        let (key, value) = split(row, b':');
        let bare = !row.contains(&b':');
        // An empty field has a semicolon there.
        let Some(key) = (if bare {
            row.strip_suffix(b";")
        } else {
            Some(key)
        }) else {
            continue;
        };
        let name = key.to_ascii_lowercase();
        match &name[..] {
            b"cseq" => return Err((NUMBER, "CSeq cannot be set as a custom header.")),
            b"session" => return Err((43, "Session ID cannot be set as a custom header.")),
            // The request has no body, so a length would only mislead.
            b"content-length" => continue,
            _ if !request::goes(&name, (this.trusted(), false), this.info.proxied) => continue,
            _ => {}
        }
        let line = match &name[..] {
            b"transport" => &mut transport,
            _ => &mut given,
        };
        match value.trim_ascii() {
            b"" if !bare => {}
            value => request::field(line, key, value)?,
        }
        if bare {
            // Without the blank after the colon.
            line.truncate(line.len() - 3);
            line.extend(b"\r\n");
        }
        names.push(name);
    }
    let own = |buf: &mut Vec<u8>, name: &[u8], value: &[u8]| match names
        .iter()
        .any(|own| own.eq_ignore_ascii_case(name))
    {
        true => Ok(()),
        false => request::field(buf, name, value),
    };
    let mut buf = [b"OPTIONS * ", VERSION, b"\r\n"].concat();
    request::field(&mut buf, b"CSeq", count.to_string().as_bytes())?;
    buf.extend(transport);
    if let How::Resume(offset @ 1..) = this.sink.how {
        own(&mut buf, b"Range", format!("{offset}-").as_bytes())?;
    } else if let Some(range) = opts.get("range") {
        own(&mut buf, b"Range", range)?;
    }
    if let Some(referer) = opts.get("referer").filter(|_| !this.away) {
        let referer = referer.strip_suffix(b";auto").unwrap_or(referer);
        if !referer.is_empty() {
            own(&mut buf, b"Referer", referer)?;
        }
    }
    // An empty name goes out too, as in the reference.
    own(&mut buf, b"User-Agent", request::agent(opts))?;
    if let Some(login) = &pass.field {
        own(&mut buf, b"Authorization", login)?;
    }
    for (name, value) in &pass.more {
        request::field(&mut buf, name, value)?;
    }
    buf.extend(given);
    if opts.has("json") {
        own(&mut buf, b"Content-Type", b"application/json")?;
        own(&mut buf, b"Accept", b"application/json")?;
    }
    buf.extend(b"\r\n");
    Ok(buf)
}

/// Bytes of media between the replies (section 10.12): a dollar sign, a
/// channel, and a length before each piece. The result is false while a piece
/// is not here as a whole.
fn media(talk: &mut Talk) -> bool {
    while let [b'$', rest @ ..] = talk.waiting() {
        let [_, one, two, rest @ ..] = rest else {
            return false;
        };
        let size = usize::from(u16::from_be_bytes([*one, *two]));
        if rest.len() < size {
            return false;
        }
        talk.consume(4 + size);
    }
    true
}

/// Find the start of a reply, and drop what comes before it.
fn found(talk: &mut Talk) -> bool {
    while media(talk) {
        let waiting = talk.waiting();
        let some = waiting.len().min(VERSION.len() - 3);
        if waiting[..some] == VERSION[..some] {
            return some == VERSION.len() - 3;
        }
        talk.consume(1);
    }
    false
}
fn more(talk: &mut Talk) -> Result<bool> {
    let more = talk.more().map_err(talk::unheard)?;
    Ok(more.is_some())
}

/// The header of the reply, and the size of its body. The trace gets all but
/// the empty line at the end.
fn answer(this: &mut Try, talk: &mut Talk) -> Result<(Response, u64)> {
    while !found(talk) {
        if !more(talk)? {
            return Err(failed(SILENT.0, SILENT.1.into()));
        }
    }
    let include = this.opts.has("include") || this.opts.has("head");
    // The same header in the words of HTTP, which has the same form.
    let (mut text, mut plain) = (Vec::new(), Vec::new());
    let mut starts = true;
    let mut seen = false;
    loop {
        let Some(end) = talk.waiting().iter().position(|b| *b == b'\n') else {
            if text.len() + talk.waiting().len() > LONGEST {
                return Err(LONG);
            }
            if !more(talk)? {
                return Err(failed(56, "Recv failure: the reply has no end".into()));
            }
            continue;
        };
        let line = talk.waiting()[..=end].to_vec();
        talk.consume(line.len());
        if text.len() + line.len() > LONGEST {
            return Err(LONG);
        }
        if starts {
            let rest = line.strip_prefix(VERSION).filter(|rest| rest[0] == b' ');
            plain.extend([b"HTTP/1.1", rest.ok_or(WEIRD)?].concat());
            let status = line.get(9..12).unwrap_or_default();
            seen = status.first() != Some(&b'1');
        } else {
            plain.extend(&line);
        }
        let (name, value) = split(&line, b':');
        let bad = name.eq_ignore_ascii_case(b"cseq") && number(value.trim_ascii()).is_none();
        if bad {
            this.note(&read(&plain)?, &text);
            let line = String::from_utf8_lossy(&line);
            let text = format!("Unable to read the CSeq header: [{line}]");
            return Err(failed(NUMBER, text));
        }
        text.extend(&line);
        let last = line.trim_ascii().is_empty();
        if !(last && seen) {
            trace::answered(&line);
        }
        if let Some(file) = &mut *held(&this.job.plan.dump) {
            file.write_all(&line).map_err(|_| FULL)?;
        }
        if include {
            let line = this.styled(&line);
            match (this.sink.how, &this.sink.name) {
                // A file with the first part gets nothing until the reply goes on with it.
                (How::Resume(1..), Some(_)) => this.sink.before.extend(line),
                _ => this.put(&line)?,
            }
        }
        if last && seen {
            break;
        }
        starts = last;
    }
    let reply = read(&plain)?;
    this.note(&reply, &text);
    let size = reply.length().unwrap_or(0);
    Ok((reply, size))
}
fn read(text: &[u8]) -> Result<Response> {
    let text = [text, b"\r\n"].concat();
    Response::read_raw(&mut &text[..], false, &mut Vec::new()).map_err(|_| WEIRD)
}

/// Whether the reply is one that the user wants. Its body, if it has one, is no
/// part of the output, as in the reference.
fn check(this: &mut Try, talk: &mut Talk, reply: &Response, size: u64) -> Result<()> {
    let opts = this.opts;
    if let Some(text) = astray(talk, reply) {
        return Err(failed(NUMBER, text));
    }
    if reply.status >= 400 && opts.has("fail") {
        return Err(refusal(reply.status));
    }
    if let (How::Resume(offset @ 1..), false) = (this.sink.how, this.put) {
        check_range(reply, offset).inspect_err(|error| trace::info(error.1))?;
    }
    if opts.size("max-filesize").is_some_and(|most| size > most) {
        return Err(LARGE);
    }
    skip(talk, size);
    Ok(())
}
/// Drop all of a body, so that the connection can go on.
fn drain(talk: &mut Talk, mut size: u64) -> Result<()> {
    while size > 0 {
        let waiting = talk.waiting().len() as u64;
        if waiting == 0 && !more(talk)? {
            return Err((18, "Transferred a partial file"));
        }
        let some = size.min(waiting);
        skip(talk, some);
        size -= some;
    }
    Ok(())
}
/// Drop as much of a body as came along with its header.
fn skip(talk: &mut Talk, size: u64) {
    let waiting = talk.waiting();
    let some = usize::try_from(size).map_or(waiting.len(), |size| size.min(waiting.len()));
    if some > 0 {
        trace::got(&waiting[..some]);
    }
    talk.consume(some);
    media(talk);
}

#[test]
fn numbers_of_requests() {
    for (value, want) in [("1", Some(1)), ("12 ", Some(12)), ("x", None), ("", None)] {
        assert_eq!(number(value.as_bytes()), want, "{value}");
    }
}
