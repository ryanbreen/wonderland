//! What the other side may still send: the windows of all channels (RFC 4254 section 5.2), by the
//! messages that open them, make them larger, use them, and close them. And what it sent that has to
//! wait here.
use super::{
    channel::{CLOSE, DATA, MORE_DATA, OPEN, OPENED, OPEN_NO, WINDOW},
    wire::Fields,
    Error, Result,
};
use std::{
    collections::{BTreeMap, VecDeque},
    slice::from_mut,
};

pub(crate) const TOO_MUCH: Error = Error::Wrong("more than its windows allow");
/// What is held at most, whatever is open.
pub(crate) const ALL: usize = 256 << 20;

/// A channel that the other side has not closed.
struct Channel {
    /// Its number on the other side, once that is known.
    theirs: Option<u32>,
    /// The bytes that may still come.
    left: usize,
    /// Whether this side has closed it. Nobody wants the data that still comes then.
    shut: bool,
}
/// These channels, by their numbers here, and all that may still come on them.
#[derive(Default)]
pub(crate) struct Windows(BTreeMap<u32, Channel>, usize);
impl Windows {
    /// All that may still come.
    pub(crate) fn sum(&self) -> usize {
        self.1
    }
    /// Take note of a message that goes out.
    pub(crate) fn say(&mut self, message: &[u8]) {
        let mut fields = Fields(&message[1..]);
        let _ = match message[0] {
            OPEN => fields.string().and_then(|_| self.open(None, fields)),
            OPENED => fields
                .number()
                .and_then(|theirs| self.open(Some(theirs), fields)),
            WINDOW => self.grow(fields),
            CLOSE => self.shut(fields),
            _ => Ok(()),
        };
    }
    fn open(&mut self, theirs: Option<u32>, mut fields: Fields) -> Result<()> {
        let (own, left) = (fields.number()?, fields.number()? as usize);
        self.remove(own);
        let shut = false;
        self.0.insert(own, Channel { theirs, left, shut });
        self.1 += left;
        Ok(())
    }
    fn remove(&mut self, own: u32) {
        self.1 -= self.0.remove(&own).map_or(0, |channel| channel.left);
    }
    /// The channel that is open here and has this number on the other side.
    fn named(&mut self, theirs: u32) -> Option<&mut Channel> {
        let mut all = self.0.values_mut();
        all.find(|channel| channel.theirs == Some(theirs) && !channel.shut)
    }
    fn grow(&mut self, mut fields: Fields) -> Result<()> {
        let (theirs, more) = (fields.number()?, fields.number()? as usize);
        if let Some(channel) = self.named(theirs) {
            channel.left += more;
            self.1 += more;
        }
        Ok(())
    }
    fn shut(&mut self, mut fields: Fields) -> Result<()> {
        if let Some(channel) = self.named(fields.number()?) {
            channel.shut = true;
            self.1 -= std::mem::take(&mut channel.left);
        }
        Ok(())
    }
    /// Take note of a message that came. The answer is whether it is of use: data for a channel that
    /// is closed here is not. More data than what was allowed is an error; whatever else is wrong
    /// with a message is for those who take it.
    pub(crate) fn hear(&mut self, message: &[u8]) -> Result<bool> {
        let mut fields = Fields(&message[1..]);
        if !matches!(message[0], OPENED | OPEN_NO | DATA | MORE_DATA | CLOSE) {
            return Ok(true);
        }
        let Ok(own) = fields.number() else {
            return Ok(true);
        };
        if matches!(message[0], OPEN_NO | CLOSE) {
            self.remove(own);
            return Ok(true);
        }
        let Some(channel) = self.0.get_mut(&own) else {
            return Ok(true);
        };
        if message[0] == OPENED {
            channel.theirs = fields.number().ok();
            return Ok(true);
        }
        if channel.shut {
            return Ok(false);
        }
        let size = size(message);
        channel.left = channel.left.checked_sub(size).ok_or(TOO_MUCH)?;
        self.1 -= size;
        Ok(true)
    }
    /// How much of a window a message used that came just now.
    pub(crate) fn used(&self, message: &[u8]) -> usize {
        let own = Fields(&message[1..]).number();
        let known = own.is_ok_and(|own| self.0.contains_key(&own));
        if known {
            size(message)
        } else {
            0
        }
    }
}
/// The bytes of data in a message.
fn size(message: &[u8]) -> usize {
    let mut fields = Fields(&message[1..]);
    let ahead = match message[0] {
        DATA => 1,
        MORE_DATA => 2,
        _ => return 0,
    };
    for _ in 0..ahead {
        let _ = fields.number();
    }
    fields.string().map_or(0, <[u8]>::len)
}

/// Messages that came and have to wait, one behind the other, each after its length.
#[derive(Default)]
pub(crate) struct Held {
    bytes: VecDeque<u8>,
    /// How much of the windows they used.
    pub(crate) used: usize,
}
impl Held {
    const HEAD: usize = 4;
    /// The room at the start, which is enough for all that waits before a login. So no password
    /// stays behind in a smaller one.
    const ROOM: usize = 512 << 10;

    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }
    /// The length with one message more.
    pub(crate) fn with(&self, message: &[u8]) -> usize {
        self.len() + Self::HEAD + message.len()
    }
    pub(crate) fn push(&mut self, message: &[u8]) {
        let size = self.with(message);
        if size > self.bytes.capacity() {
            let room = (2 * self.bytes.capacity()).clamp(Self::ROOM, ALL);
            self.bytes.reserve_exact(room.max(size) - self.len());
        }
        self.bytes.extend(&(message.len() as u32).to_be_bytes());
        self.bytes.extend(message);
    }
    /// Take the first message, of which there is one, into this memory. `secret` leaves nothing of it
    /// here.
    pub(crate) fn pop(&mut self, message: &mut Vec<u8>, secret: bool) {
        let head = self.bytes.drain(..Self::HEAD);
        let size = head.fold(0, |size, byte| size << 8 | usize::from(byte));
        message.clear();
        message.extend(self.bytes.range(..size));
        if secret {
            let old = self.bytes.range_mut(..size);
            old.for_each(|byte| bu_sys::wipe(from_mut(byte)));
        }
        self.bytes.drain(..size);
        // Data for a channel that nobody knows was not counted.
        self.used = self.used.saturating_sub(self::size(message));
        if self.bytes.is_empty() {
            *self = Self::default();
        }
    }
}

#[test]
fn a_window_is_open_until_the_other_side_closes_its_channel() {
    use super::wire::Put;
    let message = |number: u8, numbers: &[u32]| {
        let mut message = vec![number];
        numbers.iter().for_each(|own| message.number(*own));
        message
    };
    let mut windows = Windows::default();
    let mut open = vec![OPEN];
    open.string(b"session");
    [7, 1000, 100].iter().for_each(|own| open.number(*own));
    windows.say(&open);
    windows.say(&message(OPENED, &[40, 8, 500, 100]));
    assert_eq!(windows.sum(), 1500);
    // The other side has not said its number for the first one yet.
    windows.say(&message(WINDOW, &[41, 30]));
    assert_eq!(windows.sum(), 1500);
    windows.hear(&message(OPENED, &[7, 41, 9, 9])).unwrap();
    windows.say(&message(WINDOW, &[41, 30]));
    windows.say(&message(WINDOW, &[40, 5]));
    assert_eq!(windows.sum(), 1535);
    let mut data = message(DATA, &[8]);
    data.string(&[0; 500]);
    windows.hear(&data).unwrap();
    assert_eq!(windows.sum(), 1035);
    let mut data = message(MORE_DATA, &[8, 1]);
    data.string(&[0; 6]);
    assert!(windows.hear(&data).is_err());
    windows.hear(&message(CLOSE, &[8])).unwrap();
    windows.hear(&message(OPEN_NO, &[7, 1])).unwrap();
    assert_eq!(windows.sum(), 0);
}

#[test]
fn a_channel_that_is_closed_here_counts_nothing() {
    use super::wire::Put;
    let message = |number: u8, numbers: &[u32]| {
        let mut message = vec![number];
        numbers.iter().for_each(|own| message.number(*own));
        message
    };
    let mut windows = Windows::default();
    windows.say(&message(OPENED, &[40, 8, 500, 100]));
    windows.say(&message(OPENED, &[41, 9, 70, 100]));
    windows.say(&message(CLOSE, &[40]));
    windows.say(&message(WINDOW, &[40, 30]));
    assert_eq!(windows.sum(), 70);
    // Its data is of no use, however much it is. The rest still is, until the other side closes too.
    for (number, numbers) in [(DATA, &[8][..]), (MORE_DATA, &[8, 1])] {
        let mut data = message(number, numbers);
        data.string(&[0; 600]);
        assert!(!windows.hear(&data).unwrap());
    }
    assert!(windows.hear(&message(super::channel::EOF, &[8])).unwrap());
    assert!(windows.hear(&message(CLOSE, &[8])).unwrap());
    assert_eq!(windows.sum(), 70);
    // The number can come again.
    windows.say(&message(OPENED, &[40, 8, 500, 100]));
    assert_eq!(windows.sum(), 570);
}

#[test]
fn what_is_held_comes_back_in_order() {
    let mut held = Held::default();
    let message = |at: usize| vec![at as u8; at % 3000 + 1];
    let (mut first, mut own) = (0, Vec::new());
    for at in 0..2000 {
        held.push(&message(at));
        if at % 3 == 0 {
            held.pop(&mut own, at % 2 == 0);
            assert_eq!(own, message(first));
            first += 1;
        }
    }
    for at in first..2000 {
        held.pop(&mut own, false);
        assert_eq!(own, message(at));
    }
    assert_eq!(held.len(), 0);
}
