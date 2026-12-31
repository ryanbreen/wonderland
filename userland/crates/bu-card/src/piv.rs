//! The application for Personal Identity Verification, by NIST SP 800-73-5 parts 1 and 2, and SP
//! 800-78-5. The sections are those of part 2 unless they say otherwise.
use super::{
    command::Card,
    tlv::{find, inside, value},
    Fault, Result,
};
use bu_cipher::der::Der;
use bu_secret::Secret;
use std::sync::atomic::{AtomicU64, Ordering};

/// The name of the application without its version (part 1, section 2.2).
const NAME: &[u8] = &[0xa0, 0, 0, 3, 8, 0, 0, 0x10, 0];

/// The number of a key (part 1, section 5.1, and SP 800-78-5, table 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Slot(pub u8);
impl Slot {
    /// The keys for a login, for signatures, for the exchange of keys, and for doors, and then the
    /// ones that were for the exchange of keys before.
    pub fn all() -> impl Iterator<Item = Self> {
        [0x9a, 0x9c, 0x9d, 0x9e]
            .into_iter()
            .chain(0x82..=0x95)
            .map(Self)
    }
    /// The object with the certificate of the key (part 1, table 3).
    fn object(self) -> [u8; 3] {
        let last = match self.0 {
            0x9a => 5,
            0x9c => 0x0a,
            0x9d => 0x0b,
            0x9e => 1,
            old => old.wrapping_sub(0x82).wrapping_add(0x0d),
        };
        [0x5f, 0xc1, last]
    }
    pub fn title(self) -> String {
        match self.0 {
            0x9a => "PIV AUTH pubkey".into(),
            0x9c => "SIGN pubkey".into(),
            0x9d => "KEY MAN pubkey".into(),
            0x9e => "CARD AUTH pubkey".into(),
            old => format!("Retired KEY MAN {}", old - 0x81),
        }
    }
}

/// A public key of a card, from its certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Public {
    Rsa { n: Vec<u8>, e: Vec<u8> },
    P256(Vec<u8>),
    P384(Vec<u8>),
}
impl Public {
    /// The number of its algorithm in commands (SP 800-78-5, table 6), and the length of what it
    /// signs.
    fn algorithm(&self) -> Option<(u8, usize)> {
        Some(match self {
            Self::Rsa { n, .. } => match n.len() {
                128 => (6, 128),
                256 => (7, 256),
                384 => (5, 384),
                _ => return None,
            },
            Self::P256(_) => (0x11, 32),
            Self::P384(_) => (0x14, 48),
        })
    }
    /// The key in a certificate (RFC 5280, section 4.1).
    pub fn read(certificate: &[u8]) -> Option<Self> {
        const RSA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01";
        const EC: &[u8] = b"\x2a\x86\x48\xce\x3d\x02\x01";
        const P256: &[u8] = b"\x2a\x86\x48\xce\x3d\x03\x01\x07";
        const P384: &[u8] = b"\x2b\x81\x04\x00\x22";
        let mut body = Der(certificate).seq()?.seq()?;
        if body.peek() == Some(0xa0) {
            body.read(0xa0)?;
        }
        // The number, the algorithm, who made it, for how long, and for whom.
        for tag in [2, 48, 48, 48, 48] {
            body.read(tag)?;
        }
        let mut info = body.seq()?;
        let mut kind = info.seq()?;
        let key = info.read(3)?.strip_prefix(&[0])?;
        let number = |own: &[u8]| {
            let zeros = own.iter().take_while(|b| **b == 0).count();
            own[zeros..].to_vec()
        };
        match (kind.read(6)?, kind.peek()) {
            (RSA, _) => {
                let mut own = Der(key).seq()?;
                let (n, e) = (number(own.read(2)?), number(own.read(2)?));
                Some(Self::Rsa { n, e })
            }
            (EC, Some(6)) => match (kind.read(6)?, key) {
                (P256, [4, rest @ ..]) if rest.len() == 64 => Some(Self::P256(key.to_vec())),
                (P384, [4, rest @ ..]) if rest.len() == 96 => Some(Self::P384(key.to_vec())),
                _ => None,
            },
            _ => None,
        }
    }
}

/// Which card it is: its number, which its holder's object has (part 1, section 3.1.2). One without
/// a number is the same as no other one, and as itself only until it starts again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Which {
    number: Vec<u8>,
    /// Which start of all it was, for one without a number.
    start: Option<u64>,
}
impl Which {
    fn new(number: Vec<u8>) -> Self {
        static STARTS: AtomicU64 = AtomicU64::new(0);
        let is_nameless = number.is_empty();
        let start = is_nameless.then(|| STARTS.fetch_add(1, Ordering::Relaxed));
        Self { number, start }
    }
}

/// The chosen application of a card.
pub struct Piv {
    pub card: Card,
    pub which: Which,
}
impl Piv {
    pub fn choose(mut card: Card) -> std::result::Result<Self, (Card, Fault)> {
        if let Err(fault) = card.choose(NAME, 256) {
            return Err((card, fault));
        }
        let mut own = Self {
            card,
            which: Which::new(Vec::new()),
        };
        let number = own.now().unwrap_or_default();
        own.which = Which::new(number);
        Ok(own)
    }
    /// The number that the card has now. One without this object still has its keys, and zeros
    /// alone are no number.
    fn now(&mut self) -> Result<Vec<u8>> {
        match self.object(&[0x5f, 0xc1, 2]) {
            Ok(raw) => {
                let own = find(&raw, 0x34).filter(|own| own.iter().any(|b| *b != 0));
                Ok(own.unwrap_or_default().to_vec())
            }
            Err(Fault::Missing | Fault::Unsupported | Fault::Status(_) | Fault::Locked) => {
                Ok(Vec::new())
            }
            Err(fault) => Err(fault),
        }
    }
    /// The number of the card as people read it.
    pub fn serial(&self) -> String {
        self.which.number.iter().map(|b| format!("{b:02x}")).collect()
    }
    /// The value of an object (section 3.1.2).
    fn object(&mut self, tag: &[u8]) -> Result<Vec<u8>> {
        let room = self.card.room();
        let list = value(0x5c, tag);
        let raw = self.card.send([0, 0xcb, 0x3f, 0xff], &list, room)?;
        find(&raw, 0x53).map(<[u8]>::to_vec).ok_or(Fault::Missing)
    }
    /// The certificate of a key, if there is one (part 1, appendix A).
    pub fn certificate(&mut self, slot: Slot) -> Result<Vec<u8>> {
        let own = self.object(&slot.object())?;
        // The lowest bit says that gzip made it smaller.
        if find(&own, 0x71).is_some_and(|info| info.first().is_some_and(|info| info & 1 == 1)) {
            return Err(Fault::Unsupported);
        }
        let raw = find(&own, 0x70).filter(|own| !own.is_empty());
        raw.map(<[u8]>::to_vec).ok_or(Fault::Missing)
    }
    /// Each key that has a certificate that we can read.
    pub fn keys(&mut self) -> Result<Vec<(Slot, Public)>> {
        let mut out = Vec::new();
        for slot in Slot::all() {
            match self.certificate(slot) {
                Ok(raw) => out.extend(Public::read(&raw).map(|own| (slot, own))),
                Err(Fault::Missing | Fault::Unsupported | Fault::Status(_) | Fault::Locked) => {}
                Err(fault) => return Err(fault),
            }
        }
        Ok(out)
    }
    /// How often someone may still be wrong about the PIN, or None if the card has it (section
    /// 3.2.1).
    pub fn left(&mut self) -> Result<Option<u8>> {
        match self.card.ask([0, 0x20, 0, 0x80], &[], 0)?.1 {
            0x9000 => Ok(None),
            0x6983 => Ok(Some(0)),
            status @ 0x63c0..=0x63cf => Ok(Some(status as u8 & 15)),
            status => Err(super::command::fault(status)),
        }
    }
    /// Tell the card the PIN, once. A PIN that was wrong too often is not sent at all, and neither
    /// is one that no card can have (section 2.4.3): a card counts these too.
    pub fn verify(&mut self, pin: &[u8]) -> Result<()> {
        if !(6..=8).contains(&pin.len()) || !pin.iter().all(|b| (0x20..0x7f).contains(b)) {
            return Err(Fault::Broken("a PIN has six to eight digits"));
        }
        // It is for this card alone. One without a number has to be there since its start.
        let is_same = match self.now()? {
            own if own.is_empty() => self.which.number.is_empty() && self.card.holds(),
            own => own == self.which.number,
        };
        if !is_same {
            return Err(Fault::Gone);
        }
        if self.left()? == Some(0) {
            return Err(Fault::Blocked);
        }
        let mut own = Secret(vec![0xff; 8]);
        own.0[..pin.len()].copy_from_slice(pin);
        self.card.send([0, 0x20, 0, 0x80], &own, 0).map(drop)
    }
    /// Take back that the PIN was right.
    pub fn close(&mut self) {
        let _ = self.card.ask([0, 0x20, 0xff, 0x80], &[], 0);
    }
    /// A signature with a key: of a whole block with padding for RSA, and of a digest otherwise,
    /// which gives the two numbers in DER (section 3.2.4).
    pub fn sign(&mut self, slot: Slot, key: &Public, data: &[u8]) -> Result<Vec<u8>> {
        let (algorithm, size) = key.algorithm().ok_or(Fault::Unsupported)?;
        // What is longer than the order of the curve counts only from its left, and what is shorter
        // gets zeros there.
        let mut own = vec![0; size.saturating_sub(data.len())];
        own.extend(&data[..data.len().min(size)]);
        let list = [value(0x82, &[]), value(0x81, &own)].concat();
        let room = self.card.room();
        let head = [0, 0x87, algorithm, slot.0];
        let raw = self.card.send(head, &value(0x7c, &list), room)?;
        let own = inside(&raw, &[0x7c, 0x82]);
        own.map(<[u8]>::to_vec)
            .ok_or(Fault::Broken("the card's signature is none"))
    }
}
