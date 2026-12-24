//! mqtt:// (the OASIS standard MQTT 3.1.1). The path of a URL is a topic. With
//! -d, the data go there as a message. Otherwise the command subscribes, and
//! the messages are the output, each with its topic, until the server leaves.
use super::{
    connect, login, meter,
    talk::{failed, Talk, WEIRD},
    trace,
    transfer::{sending, transport, Counted, Try, LARGE, TIME},
    Error, Result, BAD,
};
use bu_http::url::{decode, Url};
use std::{
    cell::Cell,
    io::Write,
    time::{Duration, Instant},
};

/// The first bytes of the packets (section 2.2). The low bits of a PUBLISH say
/// how sure its delivery is.
const CONNECT: u8 = 0x10;
const CONNACK: u8 = 0x20;
const PUBLISH: u8 = 0x30;
const SUBSCRIBE: u8 = 0x82;
const SUBACK: u8 = 0x90;
const PINGREQ: u8 = 0xc0;
const PINGRESP: u8 = 0xd0;
const DISCONNECT: u8 = 0xe0;
/// The server gives up on a client that says nothing for one and a half times
/// this long (section 3.1.2.10).
const PATIENCE: u16 = 60;
/// The only subscription of a connection.
const ID: [u8; 2] = [0, 1];
/// As much of a message as the reference takes at once, which the trace shows.
const PIECE: usize = 4 << 10;
const GONE: &str = "Connection disconnected";

pub(crate) fn mqtt(this: &mut Try, url: &Url) -> Result<()> {
    login::printable(this.opts, url)?;
    let mut talk = Talk::open(this, url, "mqtt", false)?;
    // The options about a least speed mean nothing to a subscription.
    talk.connection.until(this.deadline);
    let mut session = Session {
        next: Instant::now(),
        stage: 2,
        count: Cell::new(0),
    };
    match session.converse(this, &mut talk, url) {
        Err(error) if error != TIME => {
            talk.close(this);
            Err(error)
        }
        result => talk.end(this, result),
    }
}

struct Session {
    /// When the server has to hear something again.
    next: Instant,
    /// What comes next, as the trace of the reference counts it: 2 is the
    /// answer to CONNECT, 3 the one to SUBSCRIBE, and 5 anything else.
    stage: u8,
    /// The bytes of all messages so far, for --max-filesize.
    count: Cell<u64>,
}
impl Session {
    fn converse(&mut self, this: &mut Try, talk: &mut Talk, url: &Url) -> Result<()> {
        // A message is what -d and its relatives have. A form or a file is none.
        let sends = this.opts.data.is_some() && !this.put;
        let message = this.body.filter(|_| sends);
        let hello = hello(this, url)?;
        self.send(this, talk, &hello)?;
        state(0);
        let Some((kind, size)) = self.head(this, talk)? else {
            return Ok(());
        };
        if kind != CONNACK || size != 2 {
            return Err(WEIRD);
        }
        let answer = self.take(this, talk, size)?;
        if answer != [0, 0] {
            // The second byte tells why (section 3.2.2.3).
            let (one, two) = (answer[0], answer[1]);
            let text = format!("Expected 0000 but got {one:02x}{two:02x}");
            return Err(failed(8, text));
        }
        let topic = topic(url)?;
        if let Some(message) = message {
            let bytes = packet(PUBLISH, &[&topic, &message.bytes.whole()?])?;
            self.send(this, talk, &bytes)?;
            return self.send(this, talk, &[DISCONNECT, 0]);
        }
        let bytes = packet(SUBSCRIBE, &[&ID, &topic, &[0]])?;
        self.send(this, talk, &bytes)?;
        self.stage = 3;
        self.listen(this, talk)
    }
    fn listen(&mut self, this: &mut Try, talk: &mut Talk) -> Result<()> {
        // A message can come before the answer (section 3.8.4).
        let mut answered = false;
        while let Some((kind, size)) = self.head(this, talk)? {
            match kind {
                SUBACK if !answered && size == 3 => {
                    let answer = self.take(this, talk, size)?;
                    if answer != [ID[0], ID[1], 0] {
                        return Err(WEIRD);
                    }
                    answered = true;
                }
                _ if kind & 0xf0 == PUBLISH => self.message(this, talk, size)?,
                PINGRESP if size == 0 => trace::info("Received ping response."),
                _ => return Err(WEIRD),
            }
            self.stage = 5;
        }
        Ok(())
    }

    /// The type and the length of the next packet, or None if the server says
    /// that it leaves.
    fn head(&mut self, this: &mut Try, talk: &mut Talk) -> Result<Option<(u8, usize)>> {
        state(0);
        let kind = self.take(this, talk, 1)?[0];
        // Seven bits in each byte, the lowest first (section 2.2.3).
        let mut size = 0;
        for place in 0.. {
            if place == 4 {
                return Err(WEIRD);
            }
            let byte = self.take(this, talk, 1)?[0];
            size |= usize::from(byte & 0x7f) << (7 * place);
            if byte < 0x80 {
                break;
            }
        }
        if size > 0 {
            state(self.stage);
        }
        if kind == DISCONNECT {
            trace::info("Got DISCONNECT");
            return Ok(None);
        }
        Ok(Some((kind, size)))
    }
    /// The next bytes of a packet that has few of them.
    fn take(&mut self, this: &mut Try, talk: &mut Talk, size: usize) -> Result<Vec<u8>> {
        while talk.waiting().len() < size {
            if !self.more(this, talk)? {
                return Err(failed(56, GONE.into()));
            }
        }
        let bytes = talk.waiting()[..size].to_vec();
        talk.consume(size);
        trace::answered(&bytes);
        Ok(bytes)
    }
    /// Wait for bytes, and tell the server now and then that this side is there.
    /// The result is false at the end of the connection.
    fn more(&mut self, this: &mut Try, talk: &mut Talk) -> Result<bool> {
        loop {
            let end = talk.connection.until(Some(self.next));
            let sooner = end.is_some_and(|end| end < self.next);
            if sooner {
                talk.connection.until(end);
            }
            let read = talk.more();
            talk.connection.until(end);
            match read {
                Ok(more) => return Ok(more.is_some()),
                Err(error) => {
                    let error = connect::failure(error);
                    if error != TIME {
                        return Err(failed(error.0, error.1.into()));
                    }
                    if sooner {
                        return Err(error);
                    }
                }
            }
            self.send(this, talk, &[PINGREQ, 0])?;
            trace::info("mqtt_ping: sent ping request.");
        }
    }
    fn send(&mut self, this: &mut Try, talk: &mut Talk, bytes: &[u8]) -> Result<()> {
        trace::asked(bytes);
        talk.give(bytes).map_err(sending)?;
        this.info.asked += bytes.len() as u64;
        self.next = Instant::now() + Duration::from_secs(PATIENCE.into());
        Ok(())
    }
    /// Write a message as it came, with the name of its topic.
    fn message(&mut self, this: &mut Try, talk: &mut Talk, size: usize) -> Result<()> {
        if size == 0 {
            return Ok(());
        }
        trace::info(&format!("Remaining length: {size} bytes"));
        this.info.expected = Some(size as u64);
        meter::expect(this.info.expected);
        let before = self.count.get();
        let most = this.opts.size("max-filesize");
        if most.is_some_and(|most| most < before + size as u64) {
            return Err(failed(LARGE.0, LARGE.1.into()));
        }
        this.sink.begins();
        // As in the reference, the size of the output is that of the last message.
        let mut left = size;
        while left > 0 {
            if left < size {
                state(6);
            }
            if talk.waiting().is_empty() && !self.more(this, talk)? {
                trace::info("server disconnected");
                return Err((18, "Transferred a partial file"));
            }
            let some = talk.waiting().len().min(left).min(PIECE);
            let piece = &talk.waiting()[..some];
            trace::got(piece);
            if this.opts.has("head") {
                // As in the reference, there is no output that -I allows.
                return Err(WEIRD);
            }
            let written = Counted::new(&mut *this.sink, this.opts, &self.count).write_all(piece);
            this.info.size = self.count.get() - before;
            written.map_err(|error| this.sink.cause(transport(error)))?;
            meter::got(some);
            talk.consume(some);
            left -= some;
        }
        Ok(())
    }
}
/// The trace of the reference tells where it stands.
fn state(number: u8) {
    trace::info(&format!("mqtt_doing: state [{number}]"));
}

/// The start of a session, which the server forgets when it ends (section 3.1).
fn hello(this: &Try, url: &Url) -> Result<Vec<u8>> {
    const LETTERS: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut name = b"curl".to_vec();
    while name.len() < 12 {
        let mut bytes = [0; 16];
        bu_sys::random_bytes(&mut bytes).map_err(|_| BAD)?;
        let letters = bytes
            .iter()
            .filter_map(|b| LETTERS.get(usize::from(b & 63)));
        name.extend(letters.take(12 - name.len()));
    }
    let shown = String::from_utf8_lossy(&name);
    trace::info(&format!("Using client id '{shown}'"));
    let login = this.login(url)?.unwrap_or_default();
    connect_packet(&name, &login)
}
fn connect_packet(name: &[u8], (user, password): &(Vec<u8>, Vec<u8>)) -> Result<Vec<u8>> {
    let mut flags = 2;
    let mut parts = vec![text(name).ok_or(BAD)?];
    for (what, value, flag) in [("Username", user, 0x80), ("Password", password, 0x40)] {
        if value.is_empty() {
            continue;
        }
        let long = || failed(8, format!("{what} too long: [{}]", value.len()));
        parts.push(text(value).ok_or_else(long)?);
        flags |= flag;
    }
    let time = PATIENCE.to_be_bytes();
    packet(
        CONNECT,
        &[b"\0\x04MQTT\x04", &[flags], &time, &parts.concat()],
    )
}
fn topic(url: &Url) -> Result<Vec<u8>> {
    let path = url.path();
    let name = decode(path.strip_prefix(b"/").unwrap_or(path));
    if name.is_empty() {
        let text = "No MQTT topic found. Forgot to URL encode it?";
        return Err(failed(3, text.into()));
    }
    text(&name).ok_or_else(|| failed(3, "Too long MQTT topic".into()))
}
/// A text with its length in front (section 1.5.3).
fn text(bytes: &[u8]) -> Option<Vec<u8>> {
    let size = u16::try_from(bytes.len()).ok()?;
    Some([&size.to_be_bytes(), bytes].concat())
}
fn packet(kind: u8, parts: &[&[u8]]) -> Result<Vec<u8>> {
    const LARGEST: usize = (1 << 28) - 1;
    const LARGE: Error = (55, "An MQTT message has to be smaller than 256 MiB");
    let mut left = parts.iter().map(|part| part.len()).sum::<usize>();
    if left > LARGEST {
        return Err(LARGE);
    }
    let mut out = vec![kind];
    loop {
        let bits = (left & 0x7f) as u8;
        left >>= 7;
        if left == 0 {
            out.push(bits);
            break;
        }
        out.push(bits | 0x80);
    }
    out.extend(parts.concat());
    Ok(out)
}

#[test]
fn packets() {
    // The examples of section 2.2.3, and the first length of each size.
    for (size, want) in [
        (0, &[0][..]),
        (127, &[0x7f]),
        (128, &[0x80, 1]),
        (321, &[193, 2]),
        (16_383, &[0xff, 0x7f]),
        (16_384, &[0x80, 0x80, 1]),
    ] {
        let out = packet(PUBLISH, &[&vec![0; size]]).unwrap();
        assert_eq!((out[0], &out[1..=want.len()]), (PUBLISH, want), "{size}");
        assert_eq!(out.len(), 1 + want.len() + size);
    }
    let login = |user: &str, password: &str| {
        let login = (user.as_bytes().to_vec(), password.as_bytes().to_vec());
        connect_packet(b"id", &login)
    };
    assert_eq!(
        login("ann", "pw").unwrap(),
        b"\x10\x17\0\x04MQTT\x04\xc2\0<\0\x02id\0\x03ann\0\x02pw"
    );
    assert_eq!(
        login("", "").unwrap(),
        b"\x10\x0e\0\x04MQTT\x04\x02\0<\0\x02id"
    );
    assert_eq!(login("ann", "").unwrap()[9], 0x82);
    assert_eq!(login("a", &"p".repeat(65536)).unwrap_err().0, 8);
}
