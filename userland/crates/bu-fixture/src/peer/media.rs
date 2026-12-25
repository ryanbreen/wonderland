//! A server of RTMP for curl's cases, after the specification that Adobe published.
use super::mail::Link;
use bu_mac::{digest, hex};
use std::{collections::BTreeMap, io};

const HANDSHAKE: usize = 1536;
/// The size of the chunks of this side, which it tells.
const SIZE: usize = 200;

/// What the last headers of a chunk stream said, and the message that has not ended.
#[derive(Default)]
struct Head {
    time: usize,
    step: usize,
    size: usize,
    kind: u8,
    body: Vec<u8>,
}

struct Player<'a, 'b> {
    link: &'a mut Link<'b>,
    heads: BTreeMap<u8, Head>,
    /// The size of the chunks of the client.
    size: usize,
}
fn number(bytes: &[u8]) -> usize {
    bytes.iter().fold(0, |all, b| all << 8 | usize::from(*b))
}
fn text(value: &str) -> Vec<u8> {
    [&(value.len() as u16).to_be_bytes(), value.as_bytes()].concat()
}
/// A text, a number, and an object of texts, as AMF 0 has them.
fn string(value: &str) -> Vec<u8> {
    [vec![2], text(value)].concat()
}
fn amount(value: f64) -> Vec<u8> {
    [&[0], &value.to_be_bytes()[..]].concat()
}
fn object(all: &[(&str, &str)]) -> Vec<u8> {
    let fields = all
        .iter()
        .flat_map(|(name, value)| [text(name), string(value)]);
    [vec![3], fields.flatten().collect(), vec![0, 0, 9]].concat()
}
/// The texts and numbers of a command, with a space between them.
fn words(mut from: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    while let Some((&kind, rest)) = from.split_first() {
        let size = match kind {
            0 => 8,
            1 => 1,
            2 => 2 + number(&rest[..2]),
            _ => 0,
        };
        let (value, rest) = rest.split_at(size);
        out.extend(match kind {
            0 => Some(f64::from_be_bytes(value.try_into().unwrap()).to_string()),
            2 => Some(value[2..].escape_ascii().to_string()),
            _ => None,
        });
        // The names in an object have no type, and an empty one ends it.
        from = match kind {
            3 => return out.into_iter().chain(fields(rest)).collect(),
            _ => rest,
        };
    }
    out
}
fn fields(mut from: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    while from.len() > 3 {
        let (name, rest) = from[2..].split_at(number(&from[..2]));
        let size = match rest[0] {
            0 => 8,
            1 => 1,
            _ => 2 + number(&rest[1..3]),
        };
        let value = &rest[1..=size];
        if rest[0] == 2 && name != b"tcUrl" {
            let (name, value) = (name.escape_ascii(), value[2..].escape_ascii());
            out.push(format!("{name}={value}"));
        }
        from = &rest[1 + size..];
    }
    out
}

impl Player<'_, '_> {
    /// The next message: its type, its time, and its bytes.
    fn next(&mut self) -> io::Result<(u8, usize, Vec<u8>)> {
        loop {
            let first = self.link.take(1)?[0];
            let id = first & 63;
            super::check(id > 1)?;
            let head = self.heads.entry(id).or_default();
            let form = first >> 6;
            if form < 3 {
                head.step = number(&self.link.take(3)?);
            }
            if form < 2 {
                head.size = number(&self.link.take(3)?);
                head.kind = self.link.take(1)?[0];
            }
            if form < 1 {
                self.link.take(4)?;
                head.time = 0;
            }
            if head.body.is_empty() {
                head.time += head.step;
            }
            let left = head.size - head.body.len();
            head.body.extend(self.link.take(left.min(self.size))?);
            if head.body.len() == head.size {
                return Ok((head.kind, head.time, std::mem::take(&mut head.body)));
            }
        }
    }
    /// Send a message with a whole header.
    fn send(&mut self, id: u8, kind: u8, time: u32, body: &[u8]) -> io::Result<()> {
        let mut out = vec![id];
        out.extend(&time.to_be_bytes()[1..]);
        out.extend(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend([kind, u8::from(id > 3), 0, 0, 0]);
        self.rest(id, out, body)
    }
    fn rest(&mut self, id: u8, mut out: Vec<u8>, body: &[u8]) -> io::Result<()> {
        for (place, piece) in body.chunks(SIZE).enumerate() {
            if place > 0 {
                out.push(0xc0 | id);
            }
            out.extend(piece);
        }
        self.link.give(&out)
    }
    fn status(&mut self, level: &str, code: &str) -> io::Result<()> {
        let parts = [
            string("onStatus"),
            amount(0.0),
            vec![5],
            object(&[("level", level), ("code", code), ("description", "x")]),
        ];
        self.send(5, 20, 0, &parts.concat())
    }
    fn play(&mut self, name: &str) -> io::Result<()> {
        if name == "no" {
            return self.status("error", "NetStream.Play.StreamNotFound");
        }
        self.status("status", "NetStream.Play.Reset")?;
        self.status("status", "NetStream.Play.Start")?;
        // Only a player needs this.
        self.send(
            5,
            18,
            0,
            &[string("|RtmpSampleAccess"), vec![1, 1]].concat(),
        )?;
        // A list of tags in one message.
        let tag = |kind: u8, time: u8, body: &[u8]| {
            let size = body.len() as u32;
            let mut head = size.to_be_bytes().to_vec();
            head[0] = kind;
            head.extend([0, 0, time, 0, 0, 0, 0]);
            [&head[..], body, &(11 + size).to_be_bytes()].concat()
        };
        match name {
            "told" => {
                let told = format!("\n{}\n", self.link.told().join("\n"));
                let all = [tag(8, 5, told.as_bytes()), tag(9, 9, b"\x27\x01end")];
                self.send(6, 22, 1, &all.concat())?;
            }
            "tags" => {
                // Their times start anywhere.
                let all = [tag(8, 7, b"\xaf\x01ab"), tag(9, 17, b"\x27\x01cde")];
                self.send(6, 22, 1000, &all.concat())?;
            }
            _ => {
                let codecs = [("audiocodecid", 10.0), ("videocodecid", 7.0)];
                let codecs = codecs.map(|(name, value)| [text(name), amount(value)].concat());
                let mut facts = [string("onMetaData"), object(&[("encoder", "none")])].concat();
                facts.splice(facts.len() - 3..facts.len() - 3, codecs.concat());
                self.send(5, 18, 0, &facts)?;
                let video: Vec<u8> = (0..450_u32).map(|n| (n % 251) as u8).collect();
                self.send(7, 9, 40, &video)?;
                self.send(6, 8, 40, b"\xaf\x01one")?;
                // A question about the connection, between two chunks of a message.
                self.send(2, 4, 0, b"\0\x06\x01\x02\x03\x04")?;
                let (kind, _, pong) = loop {
                    let message = self.next()?;
                    if message.0 == 4 && message.2.starts_with(b"\0\x07") {
                        break message;
                    }
                };
                super::check(kind == 4 && pong == b"\0\x07\x01\x02\x03\x04")?;
                // The same header but for the time, and then the same step again.
                self.rest(6, vec![0x86, 0, 0, 23], b"\xaf\x01two")?;
                self.rest(6, vec![0xc6], b"\xaf\x01six")?;
                // A time that needs a longer field.
                let long = b"\x07\xff\xff\xff\0\0\x08\x09\x01\0\0\0\x01\x02\x03\x04\x27\x01abcdef";
                self.link.give(long)?;
            }
        }
        if name == "cut" {
            return self.link.give(b"\x06\0\0\0\0\0\x09\x08\x01\0\0\0abc");
        }
        self.status("status", "NetStream.Play.Stop")
    }
}

/// The name of a stream says what the server does.
pub(super) fn rtmp(link: &mut Link, _: &str) -> io::Result<()> {
    let hello = link.take(1 + HANDSHAKE)?;
    super::check(hello[0] == 3)?;
    let own: Vec<u8> = (0..HANDSHAKE).map(|n| (n * 7) as u8).collect();
    link.give(&[&[3], &own[..], &hello[1..]].concat())?;
    super::check(link.take(HANDSHAKE)? == own)?;
    let mut player = Player {
        link,
        heads: BTreeMap::new(),
        size: 128,
    };
    player.send(2, 5, 0, &5_000_000_u32.to_be_bytes())?;
    player.send(2, 1, 0, &(SIZE as u32).to_be_bytes())?;
    loop {
        let (kind, time, body) = player.next()?;
        match kind {
            1 => player.size = number(&body),
            3..=6 => {}
            8 | 9 | 18 => {
                let sum = hex(&digest("md5", &[&body]));
                let size = body.len();
                player
                    .link
                    .note(format!("type {kind} at {time}: {size} bytes, {sum}"));
            }
            20 => {
                let words = words(&body);
                let (name, id) = (&words[0][..], words[1].parse().unwrap_or(0.0));
                let more = words[2..].join(" ");
                let good = [string("_result"), amount(id), vec![5]].concat();
                match name {
                    "connect" => {
                        // What a client says about itself differs, and matters to nobody.
                        let app = words.iter().find(|word| word.starts_with("app="));
                        let app = app.cloned().unwrap_or_default();
                        player.link.note(format!("connect {app}"));
                        if app == "app=no" {
                            let facts = [
                                ("level", "error"),
                                ("code", "NetConnection.Connect.Rejected"),
                            ];
                            let parts = [string("_error"), amount(id), vec![5], object(&facts)];
                            return player.send(3, 20, 0, &parts.concat());
                        }
                        let facts = [
                            ("level", "status"),
                            ("code", "NetConnection.Connect.Success"),
                        ];
                        player.send(3, 20, 0, &[good, object(&facts)].concat())?;
                    }
                    "createStream" => {
                        player.send(3, 20, 0, &[good, amount(1.0)].concat())?;
                    }
                    "play" => {
                        // The original adds a start.
                        let name = words[2].clone();
                        player.link.note(format!("play {name}"));
                        player.play(&name)?;
                        if name == "cut" {
                            return Ok(());
                        }
                    }
                    "publish" => {
                        player.link.note(format!("publish {more}"));
                        if words[2] == "no" {
                            return player.status("error", "NetStream.Publish.BadName");
                        } else {
                            player.status("status", "NetStream.Publish.Start")?;
                        }
                    }
                    "deleteStream" => {
                        player.link.note("delete".into());
                        return player.status("status", "NetStream.Unpublish.Success");
                    }
                    _ => {}
                }
            }
            other => return Err(io::Error::other(format!("a message of type {other}"))),
        }
    }
}
