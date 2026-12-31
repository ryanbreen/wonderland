//! The application for OpenPGP, by version 3.4.1 of "Functional Specification of the OpenPGP
//! application on ISO Smart Card Operating Systems". The sections are its own.
use super::{
    command::{fault, Card},
    tlv::{find, head, inside, value, Objects},
    Fault, Result,
};
use bu_secret::Secret;

/// How the names of all applications of this kind begin (section 4.2.1).
const NAME: &[u8] = &[0xd2, 0x76, 0, 1, 0x24, 1];

/// One of the three keys, with the number and the names that it has in commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Sign,
    Open,
    Login,
}
impl Slot {
    pub const ALL: [Self; 3] = [Self::Sign, Self::Open, Self::Login];
    pub fn of(number: usize) -> Option<Self> {
        Self::ALL.get(number.checked_sub(1)?).copied()
    }
    pub fn at(self) -> usize {
        self as usize
    }
    /// The tag of its control reference template.
    fn tag(self) -> u32 {
        [0xb6, 0xb8, 0xa4][self.at()]
    }
}
/// A PIN: the holder's for signatures and for the rest, which are one word, and the
/// administrator's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pin {
    Sign,
    Other,
    Admin,
}
impl Pin {
    fn number(self) -> u8 {
        0x81 + self as u8
    }
    /// The fewest bytes of it (section 4.3.1).
    pub fn least(self) -> usize {
        if self == Self::Admin {
            8
        } else {
            6
        }
    }
}

/// What a key is (section 4.4.3.9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Rsa {
        bits: u16,
        /// The bits of the public exponent, and the parts of a key that comes from outside.
        exponent: u16,
        form: u8,
    },
    Curve {
        /// The number that RFC 9580 has for the algorithm, or had.
        algorithm: u8,
        oid: Vec<u8>,
        /// Whether a key from outside has its public key with it.
        public: bool,
    },
}
impl Kind {
    pub fn read(raw: &[u8]) -> Option<Self> {
        match raw {
            [1, a, b, c, d, rest @ ..] => Some(Self::Rsa {
                bits: u16::from_be_bytes([*a, *b]),
                exponent: u16::from_be_bytes([*c, *d]),
                form: rest.first().copied().unwrap_or(0),
            }),
            [algorithm @ (0x12 | 0x13 | 0x16), rest @ ..] if !rest.is_empty() => {
                let public = rest.last() == Some(&0xff);
                let oid = rest[..rest.len() - usize::from(public)].to_vec();
                Some(Self::Curve {
                    algorithm: *algorithm,
                    oid,
                    public,
                })
            }
            _ => None,
        }
    }
    pub fn raw(&self) -> Vec<u8> {
        match self {
            Self::Rsa {
                bits,
                exponent,
                form,
            } => [
                &[1],
                &bits.to_be_bytes()[..],
                &exponent.to_be_bytes(),
                &[*form],
            ]
            .concat(),
            Self::Curve {
                algorithm,
                oid,
                public,
            } => {
                let last: &[u8] = if *public { &[0xff] } else { &[] };
                [&[*algorithm][..], oid, last].concat()
            }
        }
    }
}
/// A public key as the card has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Public {
    Rsa { n: Vec<u8>, e: Vec<u8> },
    Point(Vec<u8>),
}
/// A private key for the card, as big-endian numbers.
pub enum Private<'a> {
    Rsa {
        n: &'a [u8],
        e: &'a [u8],
        p: &'a [u8],
        q: &'a [u8],
        /// The inverse of q modulo p, and the private exponent modulo what is one less than each.
        qi: &'a [u8],
        dp: &'a [u8],
        dq: &'a [u8],
    },
    Curve {
        secret: &'a [u8],
        public: &'a [u8],
    },
}

/// What the card says about itself (section 4.4.1, tag 6E).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// The application's name, with the number of the card.
    pub name: Vec<u8>,
    pub history: Vec<u8>,
    room: Option<Vec<u8>>,
    /// The ten bytes of section 4.4.3.7.
    pub able: [u8; 10],
    pub kinds: [Vec<u8>; 3],
    /// The seven bytes about PINs.
    pub pins: [u8; 7],
    /// Fingerprints of the keys and of others that the holder trusts, and when the keys were made.
    pub prints: [Option<[u8; 20]>; 3],
    pub trusted: [Option<[u8; 20]>; 3],
    pub times: [u32; 3],
    /// Whether each use of a key wants a touch, if the card knows such a thing.
    pub touch: [Option<[u8; 2]>; 3],
    /// Whether the card has each key, if it says so.
    pub has: Option<[u8; 3]>,
    /// Whether there is a button.
    pub button: bool,
}
impl Facts {
    fn read(raw: &[u8]) -> Self {
        let all = find(raw, 0x6e).unwrap_or(raw);
        let more = find(all, 0x73).unwrap_or(all);
        let some = |tag: u32| {
            find(more, tag)
                .or_else(|| find(all, tag))
                .unwrap_or_default()
        };
        let part = |tag: u32, at: usize, size: usize| {
            let own = some(tag);
            own.get(at * size..(at + 1) * size)
        };
        let print = |tag: u32, at: usize| {
            let own: [u8; 20] = part(tag, at, 20)?.try_into().ok()?;
            (own != [0; 20]).then_some(own)
        };
        let mut own = Self {
            name: some(0x4f).to_vec(),
            history: some(0x5f52).to_vec(),
            room: find(all, 0x7f66).map(<[u8]>::to_vec),
            kinds: [0xc1, 0xc2, 0xc3].map(|tag| some(tag).to_vec()),
            prints: [0, 1, 2].map(|at| print(0xc5, at)),
            trusted: [0, 1, 2].map(|at| print(0xc6, at)),
            times: [0, 1, 2].map(|at| {
                let own = part(0xcd, at, 4).and_then(|own| own.try_into().ok());
                own.map_or(0, u32::from_be_bytes)
            }),
            touch: [0xd6, 0xd7, 0xd8].map(|tag| some(tag).try_into().ok()),
            button: some(0x7f74).first() == Some(&0x81),
            ..Self::default()
        };
        let able = some(0xc0);
        let size = able.len().min(10);
        own.able[..size].copy_from_slice(&able[..size]);
        own.count(some(0xc4));
        if let [1, a, 2, b, 3, c, ..] = some(0xde) {
            own.has = Some([*a, *b, *c]);
        }
        own
    }
    fn count(&mut self, raw: &[u8]) {
        let size = raw.len().min(7);
        self.pins[..size].copy_from_slice(&raw[..size]);
    }
    pub fn version(&self) -> [u8; 2] {
        [6, 7].map(|at| self.name.get(at).copied().unwrap_or(0))
    }
    pub fn maker(&self) -> u16 {
        let own = self.name.get(8..10).and_then(|own| own.try_into().ok());
        own.map_or(0, u16::from_be_bytes)
    }
    pub fn number(&self) -> u32 {
        let own = self.name.get(10..14).and_then(|own| own.try_into().ok());
        own.map_or(0, u32::from_be_bytes)
    }
    pub fn kind(&self, slot: Slot) -> Option<Kind> {
        Kind::read(&self.kinds[slot.at()])
    }
    pub fn can(&self, what: Able) -> bool {
        self.able[0] & what as u8 != 0
    }
    /// Two of the ten bytes as a number.
    pub fn most(&self, at: usize) -> usize {
        usize::from(self.able[at]) << 8 | usize::from(self.able[at + 1])
    }
    /// How often someone may still be wrong about the holder's PIN, the resetting code, and the
    /// administrator's PIN.
    pub fn left(&self) -> [u8; 3] {
        [self.pins[4], self.pins[5], self.pins[6]]
    }
    /// Whether the PIN counts for more than one signature.
    pub fn keeps(&self) -> bool {
        self.pins[0] != 0
    }
    /// The state in the historical bytes (section 6): 0 if the card does not say it.
    pub fn state(&self) -> u8 {
        match self.history[..] {
            [0 | 0x10, .., state, _, _] => state,
            _ => 0,
        }
    }
}
/// What a card can do besides (the first byte of section 4.4.3.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Able {
    Secure = 0x80,
    Random = 0x40,
    Import = 0x20,
    Keeps = 0x10,
    Private = 8,
    Kinds = 4,
    Aes = 2,
    Derives = 1,
}

/// How a PIN becomes what the card knows (section 4.3.2).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Derived {
    bits: usize,
    count: u32,
    /// For the holder's PIN, the resetting code, and the administrator's PIN.
    salts: [Vec<u8>; 3],
}
impl Derived {
    /// The most bytes that RFC 9580 can count, section 3.7.1.3. A card that wants more is broken.
    const MOST: u32 = 65_011_712;
    fn read(raw: &[u8]) -> Result<Option<Self>> {
        let own = find(raw, 0xf9).unwrap_or(raw);
        if find(own, 0x81).is_none_or(|kind| kind != [3]) {
            return Ok(None);
        }
        let bits = match find(own, 0x82) {
            Some([8]) => 256,
            Some([10]) => 512,
            _ => return Err(Fault::Unsupported),
        };
        let count = find(own, 0x83).and_then(|own| own.try_into().ok());
        let count = count
            .map(u32::from_be_bytes)
            .filter(|own| *own <= Self::MOST);
        let user = find(own, 0x84).ok_or(Fault::Unsupported)?;
        let salt = |tag: u32| find(own, tag).unwrap_or(user).to_vec();
        Ok(Some(Self {
            bits,
            count: count.ok_or(Fault::Unsupported)?,
            salts: [salt(0x84), salt(0x85), salt(0x86)],
        }))
    }
    fn word(&self, which: usize, pin: &[u8]) -> Secret {
        let one = Secret([&self.salts[which], pin].concat());
        let mut digest = bu_hash::new("sha2", Some(self.bits)).expect("the two that `read` has");
        // Many of them at once, since each call of the hash takes some time of its own.
        let times = (4096 / one.len().max(1)).max(1);
        let many = Secret(one.repeat(times));
        let mut left = (self.count as usize).max(one.len());
        while left > 0 {
            let size = left.min(many.len());
            digest.update(&many[..size]);
            left -= size;
        }
        let word = Secret(digest.finish());
        bu_cipher::clear_stack();
        word
    }
}

/// The chosen application of a card.
pub struct OpenPgp {
    pub card: Card,
    pub facts: Facts,
    derived: Option<Derived>,
    /// The PINs that were right since the card began.
    right: [bool; 3],
    /// The public keys, as far as someone asked for them.
    keys: [Option<Public>; 3],
}
const GET: u8 = 0xca;
const PUT: u8 = 0xda;
fn place(code: u8, tag: u16) -> [u8; 4] {
    let [a, b] = tag.to_be_bytes();
    [0, code, a, b]
}
impl OpenPgp {
    pub fn choose(mut card: Card) -> std::result::Result<Self, (Card, Fault)> {
        match Self::begin(&mut card) {
            Ok((facts, derived)) => Ok(Self {
                card,
                facts,
                derived,
                right: [false; 3],
                keys: [None, None, None],
            }),
            Err(fault) => Err((card, fault)),
        }
    }
    fn begin(card: &mut Card) -> Result<(Facts, Option<Derived>)> {
        const ENDED: u16 = 0x6285;
        const ENDED_BEFORE: u16 = 0x6985;
        match card.choose(NAME, 0) {
            // Someone reset it, and did not finish. It is good again after this.
            Err(Fault::Status(ENDED | ENDED_BEFORE)) => {
                card.send([0, 0x44, 0, 0], &[], 0)?;
                card.choose(NAME, 0)?;
            }
            done => {
                done?;
            }
        }
        let raw = card.send(place(GET, 0x6e), &[], card.room())?;
        let facts = Facts::read(&raw);
        if facts.name.len() != 16 || !facts.name.starts_with(NAME) {
            return Err(Fault::Broken("the card does not say which one it is"));
        }
        card.knows(&facts.history, facts.room.as_deref());
        let derived = match facts.can(Able::Derives) {
            true => Derived::read(&card.send(place(GET, 0xf9), &[], card.room())?)?,
            false => None,
        };
        Ok((facts, derived))
    }
    /// Read what the card says about itself again. The keys are asked for again after this, too.
    pub fn renew(&mut self) -> Result<()> {
        self.facts = self.now()?;
        self.keys = [None, None, None];
        Ok(())
    }
    /// What the card says about itself, if it is still the one that was chosen.
    fn now(&mut self) -> Result<Facts> {
        let room = self.card.room();
        let own = Facts::read(&self.card.send(place(GET, 0x6e), &[], room)?);
        if own.name != self.facts.name {
            self.forget();
            return Err(Fault::Gone);
        }
        Ok(own)
    }
    /// The counters, before something secret goes to the card. None goes to another one.
    fn before(&mut self) -> Result<[u8; 3]> {
        self.facts.pins = self.now()?.pins;
        Ok(self.facts.left())
    }
    /// The counters alone.
    pub fn count(&mut self) -> Result<[u8; 3]> {
        let raw = self.card.send(place(GET, 0xc4), &[], 256)?;
        self.facts.count(&raw);
        Ok(self.facts.left())
    }
    /// How many signatures the key made (tag 93 in 7A).
    pub fn signatures(&mut self) -> Result<u32> {
        let raw = self.card.send(place(GET, 0x7a), &[], 256)?;
        let own = inside(&raw, &[0x7a, 0x93]).or_else(|| find(&raw, 0x93));
        Ok(own.map_or(0, |own| {
            own.iter().take(4).fold(0, |n, b| n << 8 | u32::from(*b))
        }))
    }
    /// The holder's name, languages, and sex (tag 65).
    pub fn holder(&mut self) -> Result<[Vec<u8>; 3]> {
        let raw = self.card.send(place(GET, 0x65), &[], 256)?;
        let all = find(&raw, 0x65).unwrap_or(&raw);
        Ok([0x5b, 0x5f2d, 0x5f35].map(|tag| find(all, tag).unwrap_or_default().to_vec()))
    }
    /// The value of an object that has one.
    pub fn get(&mut self, tag: u16) -> Result<Secret> {
        let room = self.card.room();
        let own = self.card.send(place(GET, tag), &[], room);
        self.watch(own)
    }
    /// The certificate of a key (section 7.2.5): they lie in the opposite order.
    pub fn certificate(&mut self, slot: Slot) -> Result<Secret> {
        self.point(slot)?;
        self.get(0x7f21)
    }
    pub fn set_certificate(&mut self, slot: Slot, raw: &[u8]) -> Result<()> {
        self.point(slot)?;
        self.put(0x7f21, raw)
    }
    fn point(&mut self, slot: Slot) -> Result<()> {
        let at = 2 - slot.at() as u8;
        let list = value(0x60, &value(0x5c, &[0x7f, 0x21]));
        match self.card.send([0, 0xa5, at, 4], &list, 256) {
            Ok(_) => Ok(()),
            // An older card has the one of the last key alone.
            Err(_) if at == 0 => Ok(()),
            Err(fault) => Err(fault),
        }
    }
    pub fn put(&mut self, tag: u16, data: &[u8]) -> Result<()> {
        let own = self.card.send(place(PUT, tag), data, 0);
        self.watch(own).map(drop)
    }
    /// A card that forgot a PIN wants it again.
    fn watch<T>(&mut self, own: Result<T>) -> Result<T> {
        if matches!(own, Err(Fault::Locked)) {
            self.right = [false; 3];
        }
        own
    }

    /// Whether the card wants this PIN before the next command that needs it.
    pub fn wants(&self, pin: Pin) -> bool {
        !self.right[pin as usize]
    }
    pub fn forget(&mut self) {
        self.right = [false; 3];
    }
    fn word(&self, pin: Pin, word: &[u8]) -> Secret {
        let at = if pin == Pin::Admin { 2 } else { 0 };
        match &self.derived {
            Some(own) => own.word(at, word),
            None => Secret(word.to_vec()),
        }
    }
    /// How many bytes a new PIN can have. One that is derived can have any number.
    pub fn longest(&self, pin: Pin) -> usize {
        let at = if pin == Pin::Admin { 3 } else { 1 };
        match self.derived {
            Some(_) => 255,
            None => usize::from(self.facts.pins[at] & 0x7f),
        }
    }
    /// Tell the card a PIN, once. A PIN that was wrong too often is not sent at all.
    pub fn verify(&mut self, pin: Pin, word: &[u8]) -> Result<()> {
        let at = if pin == Pin::Admin { 2 } else { 0 };
        self.right[pin as usize] = false;
        if self.before()?[at] == 0 {
            return Err(Fault::Blocked);
        }
        let own = self.word(pin, word);
        let sent = self.card.send([0, 0x20, 0, pin.number()], &own, 0);
        self.checked(sent, at)?;
        self.right[pin as usize] = true;
        Ok(())
    }
    /// The status that says "not allowed" elsewhere says "wrong" where a PIN was sent.
    fn checked<T>(&mut self, sent: Result<T>, at: usize) -> Result<T> {
        match sent {
            Err(Fault::Locked | Fault::Wrong(_)) => {
                let left = self.count().map(|own| own[at]);
                Err(Fault::Wrong(left.ok()))
            }
            own => own,
        }
    }
    /// Change the holder's PIN or the administrator's, with the old one.
    pub fn change(&mut self, pin: Pin, old: &[u8], new: &[u8]) -> Result<()> {
        let at = if pin == Pin::Admin { 2 } else { 0 };
        if self.before()?[at] == 0 {
            return Err(Fault::Blocked);
        }
        let number = if pin == Pin::Admin { 0x83 } else { 0x81 };
        let both = Secret([&self.word(pin, old)[..], &self.word(pin, new)].concat());
        let sent = self.card.send([0, 0x24, 0, number], &both, 0);
        self.forget();
        self.checked(sent, at).map(drop)
    }
    /// A new PIN for the holder: with the resetting code, or after the administrator's PIN.
    pub fn reset(&mut self, code: Option<&[u8]>, new: &[u8]) -> Result<()> {
        let left = self.before()?[1];
        let new = self.word(Pin::Sign, new);
        let Some(code) = code else {
            let sent = self.card.send([0, 0x2c, 2, 0x81], &new, 0);
            return self.watch(sent).map(drop);
        };
        if left == 0 {
            return Err(Fault::Blocked);
        }
        let code = match &self.derived {
            Some(own) => own.word(1, code),
            None => Secret(code.to_vec()),
        };
        let both = Secret([&code[..], &new].concat());
        let sent = self.card.send([0, 0x2c, 0, 0x81], &both, 0);
        self.checked(sent, 1).map(drop)
    }
    /// The resetting code, after the administrator's PIN. None takes it away.
    pub fn set_code(&mut self, code: &[u8]) -> Result<()> {
        self.before()?;
        let own = match &self.derived {
            Some(own) if !code.is_empty() => own.word(1, code),
            _ => Secret(code.to_vec()),
        };
        self.put(0xd3, &own)
    }
    /// Whether the card keeps what a PIN became instead of the PIN, and with how many salts.
    pub fn derives(&self) -> Option<bool> {
        let own = self.derived.as_ref()?;
        Some(own.salts[0] == own.salts[2])
    }
    /// Take PINs as they are, or as what becomes of them. Both PINs are as in a new card then.
    pub fn derive(&mut self, how: Option<[[u8; 8]; 3]>) -> Result<()> {
        self.derive_raw(&Self::derivation(how))
    }
    /// The same with the value of the object as someone else made it.
    pub fn derive_raw(&mut self, raw: &[u8]) -> Result<()> {
        let own = Derived::read(raw)?;
        self.put(0xf9, raw)?;
        self.derived = own;
        self.forget();
        Ok(())
    }
    /// What a card is told for this, with the two PINs of a new card in it.
    pub fn derivation(how: Option<[[u8; 8]; 3]>) -> Vec<u8> {
        match how {
            None => value(0x81, &[0]),
            Some(salts) => {
                let new = Derived {
                    bits: 256,
                    count: 0x0300_0000,
                    salts: salts.map(|own| own.to_vec()),
                };
                let mut parts = vec![value(0x81, &[3]), value(0x82, &[8])];
                parts.push(value(0x83, &new.count.to_be_bytes()));
                for (tag, salt) in (0x84..).zip(&new.salts) {
                    parts.push(value(tag, salt));
                }
                parts.push(value(0x87, &new.word(0, b"123456")));
                parts.push(value(0x88, &new.word(2, b"12345678")));
                parts.concat()
            }
        }
    }

    /// The public key of a slot, if it has one (section 7.2.14).
    pub fn public(&mut self, slot: Slot) -> Result<Public> {
        if let Some(own) = &self.keys[slot.at()] {
            return Ok(own.clone());
        }
        self.pair(slot, 0x81)
    }
    /// Have the card make a new key, after the administrator's PIN.
    pub fn make(&mut self, slot: Slot) -> Result<Public> {
        self.keys[slot.at()] = None;
        self.pair(slot, 0x80)
    }
    fn pair(&mut self, slot: Slot, what: u8) -> Result<Public> {
        let room = self.card.room();
        let own = value(slot.tag(), &[]);
        let raw = self.card.send([0, 0x47, what, 0], &own, room);
        let raw = self.watch(raw)?;
        let all = find(&raw, 0x7f49).unwrap_or(&raw);
        let own = match (find(all, 0x81), find(all, 0x82), find(all, 0x86)) {
            (Some(n), Some(e), _) if n.len() >= 128 && !e.is_empty() => {
                let short = |own: &[u8]| {
                    let zeros = own.iter().take_while(|b| **b == 0).count();
                    own[zeros..].to_vec()
                };
                Public::Rsa {
                    n: short(n),
                    e: short(e),
                }
            }
            (_, _, Some(point)) if point.len() >= 32 => Public::Point(point.to_vec()),
            _ => return Err(Fault::Missing),
        };
        self.keys[slot.at()] = Some(own.clone());
        Ok(own)
    }
    /// Have the card take a key, after the administrator's PIN (section 4.4.3.12). Its attributes
    /// have to be those of the key already.
    pub fn import(&mut self, slot: Slot, key: &Private) -> Result<()> {
        let kind = self.facts.kind(slot).ok_or(Fault::Unsupported)?;
        let mut parts: Vec<(u32, Secret)> = Vec::new();
        let filled = |own: &[u8], size: usize| {
            let zeros = own.iter().take_while(|b| **b == 0).count();
            let own = &own[zeros..];
            let missing = size.checked_sub(own.len()).ok_or(Fault::Unsupported)?;
            Ok::<_, Fault>(Secret([&vec![0; missing][..], own].concat()))
        };
        match (key, &kind) {
            (
                Private::Rsa {
                    n,
                    e,
                    p,
                    q,
                    qi,
                    dp,
                    dq,
                },
                Kind::Rsa {
                    bits,
                    exponent,
                    form,
                },
            ) => {
                let half = usize::from(*bits) / 16;
                parts.push((0x91, filled(e, usize::from(*exponent).div_ceil(8))?));
                parts.push((0x92, filled(p, half)?));
                parts.push((0x93, filled(q, half)?));
                if form & 2 != 0 {
                    parts.push((0x94, filled(qi, half)?));
                    parts.push((0x95, filled(dp, half)?));
                    parts.push((0x96, filled(dq, half)?));
                }
                if form & 1 != 0 {
                    parts.push((0x97, filled(n, 2 * half)?));
                }
            }
            (Private::Curve { secret, public }, Kind::Curve { public: with, .. }) => {
                parts.push((0x92, Secret(secret.to_vec())));
                if *with {
                    parts.push((0x99, Secret(public.to_vec())));
                }
            }
            _ => return Err(Fault::Unsupported),
        }
        let shape: Vec<u8> = parts
            .iter()
            .flat_map(|(tag, own)| head(*tag, own.len()))
            .collect();
        let size = parts.iter().map(|own| own.1.len()).sum();
        let mut body = value(slot.tag(), &[]);
        body.extend(value(0x7f48, &shape));
        body.extend(head(0x5f48, size));
        // Nothing of the key stays behind in a buffer that was too small.
        let mut all = Secret::with_room(body.len() + size + 8);
        all.add(&head(0x4d, body.len() + size));
        all.add(&body);
        parts.iter().for_each(|own| all.add(&own.1));
        self.keys[slot.at()] = None;
        let sent = self.card.send([0, 0xdb, 0x3f, 0xff], &all, 0);
        self.watch(sent).map(drop)
    }
    /// The signature of a digest, or for RSA of a DigestInfo.
    pub fn sign(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        let room = self.card.room();
        let own = self.card.send([0, 0x2a, 0x9e, 0x9a], data, room);
        if !self.facts.keeps() {
            self.right[Pin::Sign as usize] = false;
        }
        Ok(self.watch(own)?.to_vec())
    }
    /// The same with the key for a login (section 7.2.13).
    pub fn login(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        let room = self.card.room();
        let own = self.card.send([0, 0x88, 0, 0], data, room);
        Ok(self.watch(own)?.to_vec())
    }
    /// What someone sealed with RSA for the second key (section 7.2.11).
    pub fn open(&mut self, sealed: &[u8]) -> Result<Secret> {
        self.unseal(&[&[0], sealed].concat())
    }
    /// The point that the second key and one of someone else share: its bytes as the card gives
    /// them, which can be the first coordinate alone.
    pub fn share(&mut self, point: &[u8]) -> Result<Secret> {
        self.unseal(&value(0xa6, &value(0x7f49, &value(0x86, point))))
    }
    fn unseal(&mut self, data: &[u8]) -> Result<Secret> {
        let room = self.card.room();
        let own = self.card.send([0, 0x2a, 0x80, 0x86], data, room);
        self.watch(own)
    }
    /// So many random bytes.
    pub fn random(&mut self, size: usize) -> Result<Secret> {
        if !self.facts.can(Able::Random) {
            return Err(Fault::Unsupported);
        }
        let most = self.facts.most(2).clamp(8, 256);
        let mut out = Secret::with_room(size);
        while out.len() < size {
            let own = self
                .card
                .send([0, 0x84, 0, 0], &[], most.min(size - out.len()))?;
            if own.is_empty() {
                return Err(Fault::Broken("the card gives no random bytes"));
            }
            out.add(&own);
        }
        out.cut(size);
        Ok(out)
    }
    /// The kinds of keys that the card can have, as it lists them for each slot (tag FA).
    pub fn kinds(&mut self) -> Result<Vec<(Slot, Vec<u8>)>> {
        let raw = self.get(0xfa)?;
        let own = find(&raw, 0xfa).unwrap_or(&raw);
        let slot = |tag: u32| Slot::of(tag.checked_sub(0xc0)? as usize);
        let all = Objects(own).filter_map(|(tag, own)| Some((slot(tag)?, own.to_vec())));
        Ok(all.collect())
    }
    /// Another kind of key for a slot, after the administrator's PIN. A key of another kind that
    /// was there is gone then.
    pub fn set_kind(&mut self, slot: Slot, kind: &[u8]) -> Result<()> {
        self.put(0xc1 + slot.at() as u16, kind)?;
        self.keys[slot.at()] = None;
        self.renew()
    }
    /// Make the card as it was when it was new: the application ends, and begins again. Without the
    /// administrator's PIN, that PIN has to be wrong until it is blocked.
    pub fn erase(&mut self) -> Result<()> {
        if self.facts.state() == 0 {
            return Err(Fault::Unsupported);
        }
        let own = self.card.send([0, 0xe6, 0, 0], &[], 0);
        if matches!(own, Err(Fault::Locked)) {
            for _ in 0..16 {
                // No one has this PIN, and a card has a small number of tries.
                match self.card.ask([0, 0x20, 0, 0x83], &[0x40; 8], 0)?.1 {
                    0x6983 | 0x6984 | 0x63c0 => break,
                    _ => {}
                }
            }
            self.card.send([0, 0xe6, 0, 0], &[], 0)?;
        } else {
            own?;
        }
        self.card.restart()?;
        self.forget();
        self.keys = [None, None, None];
        let (facts, derived) = Self::begin(&mut self.card)?;
        (self.facts, self.derived) = (facts, derived);
        Ok(())
    }
    /// A command as someone wrote it, with its status behind the answer.
    pub fn raw(&mut self, command: &[u8]) -> Result<Secret> {
        let (head, rest) = command.split_first_chunk::<4>().ok_or(fault(0x6700))?;
        let (data, most) = match rest {
            [] => (&[][..], 0),
            [most] => (&[][..], usize::from(*most).max(1)),
            [size, rest @ ..] => {
                let own = rest
                    .split_at_checked(usize::from(*size))
                    .ok_or(fault(0x6700))?;
                (own.0, if own.1.is_empty() { 0 } else { 256 })
            }
        };
        let (mut out, status) = self.card.ask(*head, data, most)?;
        out.add(&status.to_be_bytes());
        Ok(out)
    }
}

/// The names of makers that the specification does not list are no part of this. A number that
/// nobody has to ask for is for tests.
pub fn is_unmanaged(maker: u16) -> bool {
    (0xff00..=0xfffe).contains(&maker)
}

#[test]
fn the_example_of_a_derived_pin() {
    let hex = |text: &str| -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        let pair = |own: &[u8]| u8::from_str_radix(std::str::from_utf8(own).unwrap(), 16).unwrap();
        digits.chunks(2).map(pair).collect()
    };
    // Section 4.3.2.
    let raw = [
        value(0x81, &[3]),
        value(0x82, &[8]),
        value(0x83, &100_000u32.to_be_bytes()),
        value(0x84, b"01234567"),
        value(0x85, &hex("1011121314151617")),
        value(0x86, b"ABCDEFGH"),
    ];
    let own = Derived::read(&raw.concat()).unwrap().unwrap();
    let user = hex("773784A602B6C81E3F092F4D7D00E17CC822D88F7360FCF2D2EF2D9D901F44B6");
    let admin = hex("2675D6164A0D4827D1D00C7EEA620D015C00030A1CAB38B4D0DD600B27DC9630");
    assert_eq!(own.word(0, b"123456")[..], user);
    assert_eq!(own.word(2, b"12345678")[..], admin);
    assert_eq!(Derived::read(&value(0x81, &[0])).unwrap(), None);
    // A count that takes for ever is refused.
    let mut much = raw.concat();
    much[8] = 0xff;
    assert!(Derived::read(&much).is_err());
}
