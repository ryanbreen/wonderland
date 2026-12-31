//! Commands to a card and their answers (ISO 7816-4, section 5.1).
use super::{atr::Atr, block::MOST, tlv, Fault, Result};
use bu_secret::Secret;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak};

/// A way to one card.
pub trait Link: Send {
    /// Reset the card. What was right before counts no more.
    fn start(&mut self) -> Result<Atr>;
    fn stop(&mut self);
    /// Whether the card is still there, and still knows what it was told.
    fn holds(&mut self) -> Result<bool>;
    /// Whether commands with lengths of two bytes get through.
    fn long(&self) -> bool;
    /// Whether that is not sure, so that parts are better where the card takes them.
    fn doubts(&self) -> bool {
        false
    }
    fn exchange(&mut self, command: &[u8]) -> Result<Secret>;
}

/// The way, for whoever has the card and for those who ask whether it is there.
type Shared = Mutex<Box<dyn Link>>;

/// Asks for a card that somebody else has.
#[derive(Clone)]
pub struct Watch(Weak<Shared>);
impl Watch {
    /// Whether the card is still in its reader, and the same as before. One that works on a command
    /// is, and nobody waits for that.
    pub fn holds(&self) -> bool {
        let Some(link) = self.0.upgrade() else {
            return false;
        };
        let holds = match link.try_lock() {
            Ok(mut own) => own.holds().unwrap_or(false),
            Err(TryLockError::WouldBlock) => true,
            Err(TryLockError::Poisoned(own)) => own.into_inner().holds().unwrap_or(false),
        };
        holds
    }
}
impl PartialEq for Watch {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

/// The four bytes that begin a command.
pub type Head = [u8; 4];

/// A card that has power.
pub struct Card {
    link: Arc<Shared>,
    /// The name of its reader.
    pub reader: String,
    pub atr: Vec<u8>,
    /// The most bytes of a command and of an answer with long lengths, if the card has these.
    long: Option<[usize; 2]>,
    /// Whether it takes a command in parts.
    parts: bool,
}
impl Card {
    pub fn start(mut link: Box<dyn Link>, reader: String) -> Result<Self> {
        let atr = link.start()?;
        let mut own = Self {
            link: Arc::new(Mutex::new(link)),
            reader,
            long: None,
            parts: true,
            atr: Vec::new(),
        };
        own.knows(atr.history(), None);
        own.atr = atr.raw;
        Ok(own)
    }
    fn link(&self) -> MutexGuard<'_, Box<dyn Link>> {
        self.link.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn watch(&self) -> Watch {
        Watch(Arc::downgrade(&self.link))
    }
    /// What the historical bytes say about lengths: a list of a nibble for the kind and one for the
    /// length, where 73 has three bytes, and the last of these is about commands.
    pub fn knows(&mut self, history: &[u8], room: Option<&[u8]>) {
        let [0 | 0x10 | 0x80, rest @ ..] = history else {
            return;
        };
        // The state of the card has no head before it if the first byte is 0.
        let end = if history[0] == 0 { 3 } else { 0 };
        let mut rest = &rest[..rest.len().saturating_sub(end)];
        while let Some((head, own)) = rest.split_first() {
            let Some((data, own)) = own.split_at_checked(usize::from(head & 15)) else {
                return;
            };
            if let (7, Some(able)) = (head >> 4, data.get(2)) {
                self.parts = able & 0x80 != 0;
                if able & 0x40 != 0 && self.link().long() {
                    self.long = Some(room.and_then(lengths).unwrap_or([2048, 2048]));
                }
            }
            rest = own;
        }
    }
    /// Whether the card is the same as before, and has its power still.
    pub fn holds(&mut self) -> bool {
        self.link().holds().unwrap_or(false)
    }
    pub fn stop(&mut self) {
        self.link().stop();
    }
    /// Begin again.
    pub fn restart(&mut self) -> Result<()> {
        let own = self.link().start()?;
        self.atr = own.raw;
        Ok(())
    }
    /// The longest answer without a second command for more of it.
    pub fn room(&self) -> usize {
        self.long.map_or(256, |own| own[1])
    }

    /// The data that answer a command. Any status but the good one is a fault. `most` is how many
    /// bytes the answer has at most, and 0 is for a command that has none.
    pub fn send(&mut self, head: Head, data: &[u8], most: usize) -> Result<Secret> {
        match self.ask(head, data, most)? {
            (out, 0x9000) => Ok(out),
            (_, status) => Err(fault(status)),
        }
    }
    /// The same with the status as it is.
    pub fn ask(&mut self, head: Head, data: &[u8], most: usize) -> Result<(Secret, u16)> {
        let long = self.long;
        let fits = data.len() <= 255 && most <= 256;
        // An answer that is longer than a short command can have comes in several.
        match long {
            Some([command, answer])
                if !fits && data.len() + 9 <= command && !(self.parts && self.link().doubts()) =>
            {
                self.whole(head, data, most.min(answer), true)
            }
            _ if data.len() <= 255 => self.whole(head, data, most.min(256), false),
            _ if !self.parts => Err(Fault::Unsupported),
            _ => {
                let mut rest = data;
                while rest.len() > 255 {
                    let part;
                    (part, rest) = rest.split_at(255);
                    let [class, code, a, b] = head;
                    let (_, status) = self.whole([class | 0x10, code, a, b], part, 0, false)?;
                    if status != 0x9000 {
                        return Ok((Secret::default(), status));
                    }
                }
                self.whole(head, rest, most.min(256), false)
            }
        }
    }
    fn whole(&mut self, head: Head, data: &[u8], most: usize, long: bool) -> Result<(Secret, u16)> {
        let (mut out, mut status) = self.one(head, data, most, long)?;
        // 6c has the length that is right, and 61 how much more there is.
        if status >> 8 == 0x6c {
            (out, status) = self.one(head, data, size(status), false)?;
        }
        while status >> 8 == 0x61 {
            let (more, next) = self.one([0, 0xc0, 0, 0], &[], size(status), false)?;
            if more.is_empty() && next >> 8 == 0x61 || out.len() > MOST {
                return Err(Fault::Broken("the card's answer has no end"));
            }
            out.add(&more);
            status = next;
        }
        Ok((out, status))
    }
    fn one(&mut self, head: Head, data: &[u8], most: usize, long: bool) -> Result<(Secret, u16)> {
        let mut out = Secret::with_room(data.len() + 9);
        out.add(&head);
        let two = |own: usize| (own as u16).to_be_bytes();
        // The highest length is written as zero.
        match (long, data.len()) {
            (true, size) => {
                out.add(&[0]);
                if size > 0 {
                    out.add(&two(size));
                    out.add(data);
                }
                if most > 0 {
                    out.add(&two(most));
                }
            }
            (false, size) => {
                if size > 0 {
                    out.add(&[size as u8]);
                    out.add(data);
                }
                if most > 0 {
                    out.add(&[most as u8]);
                }
            }
        }
        let mut answer = self.link().exchange(&out)?;
        let Some((rest, status)) = answer.split_last_chunk::<2>() else {
            return Err(Fault::Broken("the card's answer has no status"));
        };
        let (size, status) = (rest.len(), u16::from_be_bytes(*status));
        answer.cut(size);
        Ok((answer, status))
    }
    /// Choose an application by its name.
    pub fn choose(&mut self, name: &[u8], most: usize) -> Result<Secret> {
        match self.ask([0, 0xa4, 4, 0], name, most)? {
            (out, 0x9000) => Ok(out),
            (_, 0x6a82 | 0x6a81 | 0x6d00 | 0x6e00 | 0x6999) => Err(Fault::NoApplication),
            (_, status) => Err(fault(status)),
        }
    }
}
/// How many bytes a status names.
fn size(status: u16) -> usize {
    match status & 255 {
        0 => 256,
        own => own.into(),
    }
}
/// The object with the longest command and the longest answer (section 4.1.3.1 of the OpenPGP
/// specification).
fn lengths(raw: &[u8]) -> Option<[usize; 2]> {
    let mut all = tlv::Objects(raw).filter(|own| own.0 == 2);
    let mut next = || {
        let (_, own) = all.next()?;
        let size = own
            .iter()
            .try_fold(0usize, |n, b| Some(n.checked_mul(256)? | usize::from(*b)))?;
        Some(size.clamp(256, 65535))
    };
    Some([next()?, next()?])
}
/// What a status means (ISO 7816-4, section 5.1.3).
pub fn fault(status: u16) -> Fault {
    match status {
        0x63c0..=0x63cf => Fault::Wrong(Some(status as u8 & 15)),
        0x6300 => Fault::Wrong(None),
        0x6600 | 0x6601 => Fault::Untouched,
        0x6982 => Fault::Locked,
        0x6983 | 0x6984 => Fault::Blocked,
        0x6a82 | 0x6a83 | 0x6a88 => Fault::Missing,
        0x6a81 | 0x6881 | 0x6882 | 0x6884 | 0x6d00 | 0x6e00 => Fault::Unsupported,
        status => Fault::Status(status),
    }
}
impl Drop for Card {
    fn drop(&mut self) {
        self.link().stop();
    }
}
