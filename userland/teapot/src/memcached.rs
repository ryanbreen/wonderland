//! What memcached_pass asks memcached for, and what that answers: a get and one item, in the text
//! protocol that memcached documents.
use crate::{
    conf::{Level, Settings},
    log::shown,
    proxy::{Head, Pass, Wrong},
    serve::Exchange,
    units,
};

/// What is behind the bytes of an item.
const END: &[u8] = b"\r\nEND\r\n";

impl Exchange {
    /// The key of the item, as the command has it. The error is a code.
    pub fn memcached_key(&mut self, pass: &Pass) -> Result<Vec<u8>, u16> {
        let key = pass.key.as_ref().map(|key| self.expand(key));
        let Some(key) = key.filter(|key| !key.is_empty()) else {
            self.log(Level::Error, "the \"$memcached_key\" variable is not set");
            return Err(500);
        };
        Ok(as_word(&key))
    }
}
/// A key that cannot end its line, or begin another word on it.
fn as_word(key: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(key.len());
    for &byte in key {
        match byte {
            0..=b' ' | b'%' => out.extend(format!("%{byte:02X}").as_bytes()),
            byte => out.push(byte),
        }
    }
    out
}

impl Head {
    /// Read the first line of an answer, if all of it is there, and say how many bytes it has.
    pub fn of_item(
        input: &[u8],
        key: &[u8],
        settings: &Settings,
    ) -> Result<Option<(Self, usize)>, Wrong> {
        let Some(size) = input.iter().position(|byte| *byte == b'\n') else {
            return Ok(None);
        };
        let line = &input[..size];
        let said = shown(line.strip_suffix(b"\r").unwrap_or(line));
        let wrong = || format!("memcached sent invalid response: \"{said}\"");
        let bad = |what: &str| {
            let key = shown(key);
            format!("memcached sent invalid {what} in response \"{said}\" for key \"{key}\"")
        };
        let line = line.strip_suffix(b"\r").ok_or_else(wrong)?;
        let mut head = Self {
            status: 404,
            ..Self::default()
        };
        if line == b"END" {
            return Ok(Some((head, size + 1)));
        }
        let rest = line.strip_prefix(b"VALUE ").ok_or_else(wrong)?;
        let rest = rest.strip_prefix(key).ok_or_else(|| bad("key"))?;
        let rest = match rest.split_first() {
            Some((b' ', rest)) => rest,
            Some(_) => return Err(bad("key")),
            None => return Err(wrong()),
        };
        let end = rest.iter().position(|byte| *byte == b' ');
        let (flags, length) = rest.split_at(end.ok_or_else(wrong)?);
        if settings.memcached_gzip_flag != 0 {
            let flags = units::number(flags).ok_or_else(|| bad("flags"))?;
            if flags & settings.memcached_gzip_flag as u64 != 0 {
                head.fields = vec![(b"Content-Encoding".into(), b"gzip".into())];
            }
        }
        let length = units::number(&length[1..]).ok_or_else(|| bad("length"))?;
        (head.status, head.reason, head.length) = (200, b"OK".into(), Some(length));
        Ok(Some((head, size + 1)))
    }
}

/// What comes behind the first line of an item: its bytes, and the words that end the answer.
pub struct Item {
    /// What came and was not looked at.
    room: Vec<u8>,
    left: u64,
    /// How much of the end is here, and whether something else is.
    ended: usize,
    is_wrong: bool,
}
impl Item {
    pub fn new(length: u64, room: Vec<u8>) -> Self {
        Self {
            room,
            left: length,
            ended: 0,
            is_wrong: false,
        }
    }
    pub fn end(&mut self) -> &mut Vec<u8> {
        &mut self.room
    }
    /// Put what is here of the bytes behind those of BODY.
    pub fn take(&mut self, body: &mut Vec<u8>) {
        let size = usize::try_from(self.left).unwrap_or(usize::MAX);
        let (own, end) = self.room.split_at(size.min(self.room.len()));
        body.extend(own);
        self.left -= own.len() as u64;
        if self.left == 0 {
            self.is_wrong |= !END[self.ended..].starts_with(end);
            self.ended = (self.ended + end.len()).min(END.len());
        }
        self.room.clear();
    }
    pub fn has_all(&self) -> bool {
        self.left == 0
    }
    pub fn is_over(&self) -> bool {
        self.is_wrong || self.ended == END.len()
    }
    pub fn is_wrong(&self) -> bool {
        self.is_wrong
    }
}

#[test]
fn an_item_in_any_pieces() {
    let answer = b"hello\r\nEND\r\n";
    for cut in 0..answer.len() {
        let mut item = Item::new(5, answer[..cut].to_vec());
        let mut body = Vec::new();
        item.take(&mut body);
        assert_eq!((item.has_all(), item.is_over()), (cut >= 5, false));
        item.end().extend(&answer[cut..]);
        item.take(&mut body);
        assert_eq!((&body[..], item.is_over()), (&b"hello"[..], true));
        assert!(!item.is_wrong());
    }
    for bad in ["helloXXEND\r\n", "hello\r\nENDE", "hello\r\nEND\r\nmore"] {
        let mut item = Item::new(5, bad.into());
        let mut body = Vec::new();
        item.take(&mut body);
        assert_eq!((&body[..], item.is_wrong()), (&b"hello"[..], true));
    }
}
