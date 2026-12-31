//! The OpenPGP application of a card, by version 3.4.1 of "Functional Specification of the OpenPGP
//! application on ISO Smart Card Operating Systems". The sections are its own.
use super::{
    tlv, Answer, Command, Key, Pin, BLOCKED, CLASS, CODE, CONDITION, DATA, LENGTH, PLACE,
    REFERENCE, STATE, TOUCH,
};
use bu_cipher::{aes::Aes, ec, edwards, fresh, random, rsa, signature::filled, x25519::x25519};
use std::collections::BTreeMap;

/// How the names of all applications of this kind begin (section 4.2.1).
const NAME: &[u8] = &[0xd2, 0x76, 0, 1, 0x24, 1];
/// Curve25519 for signatures, and for the exchange of keys. The specification names neither; these
/// are the numbers that OpenPGP has for them (RFC 9580, section 9.2).
const ED25519: &[u8] = b"\x2b\x06\x01\x04\x01\xda\x47\x0f\x01";
const CV25519: &[u8] = b"\x2b\x06\x01\x04\x01\x97\x55\x01\x05\x01";
/// The longest object with no length of its own, the longest certificate, and the longest number of
/// GET CHALLENGE (section 4.4.3.7).
const MOST: usize = 2048;
/// The most bytes of a PIN.
const PIN: u8 = 127;

struct Own {
    key: Key,
    /// 1 for a key that the card made, and 2 for one from outside.
    from: u8,
}
pub struct OpenPgp {
    /// The maker of the card, and its number.
    pub number: [u8; 6],
    /// Whether an exchange of keys gives the whole point, or its first coordinate.
    pub whole: bool,
    /// Whether it says that it knows AES, and a function that derives PINs.
    pub more: bool,
    /// Whether TERMINATE DF ended it.
    pub ended: bool,
    objects: BTreeMap<u16, Vec<u8>>,
    /// Of the keys for authentication, decryption, and signatures.
    certificates: [Vec<u8>; 3],
    certificate: usize,
    keys: [Option<Own>; 3],
    aes: Vec<u8>,
    user: Pin,
    code: Pin,
    admin: Pin,
    /// Whether the PIN was right for signatures, and for the rest.
    signs: bool,
    opens: bool,
    count: u32,
    /// The keys for PSO: DECIPHER and for INTERNAL AUTHENTICATE.
    bound: [usize; 2],
}
impl OpenPgp {
    pub fn new() -> Self {
        let mut own = Self {
            number: [0xff, 0xfe, 0, 0, 0x04, 0x71],
            whole: true,
            more: true,
            ended: false,
            objects: BTreeMap::new(),
            certificates: Default::default(),
            certificate: 0,
            keys: [None, None, None],
            aes: Vec::new(),
            user: Pin::new(b"123456", 3),
            code: Pin::new(b"", 3),
            admin: Pin::new(b"12345678", 3),
            signs: false,
            opens: false,
            count: 0,
            bound: [1, 2],
        };
        own.renew();
        own
    }
    /// What the card is when it is new.
    fn renew(&mut self) {
        self.ended = false;
        self.objects = (0xc1..=0xc3)
            .map(|tag| (tag, vec![1, 8, 0, 0, 32, 0]))
            .collect();
        for tag in 0xd6..=0xd8 {
            self.objects.insert(tag, vec![0, 0x20]);
        }
        self.objects.insert(0xc4, vec![0]);
        self.objects.insert(0xf9, tlv::value(0x81, &[0]));
        self.certificates = Default::default();
        self.keys = [None, None, None];
        self.aes.clear();
        self.user = Pin::new(b"123456", 3);
        self.code = Pin::new(b"", 3);
        self.code.left = 0;
        self.admin = Pin::new(b"12345678", 3);
        self.count = 0;
        self.forget();
    }
    pub(super) fn is(&self, name: &[u8]) -> bool {
        name.len() >= NAME.len() && self.name().starts_with(name)
    }
    fn name(&self) -> Vec<u8> {
        [NAME, &[3, 4], &self.number, &[0, 0]].concat()
    }
    /// After a reset or a choice no PIN counts any more.
    pub(super) fn forget(&mut self) {
        self.admin.right = false;
        self.signs = false;
        self.opens = false;
        self.certificate = 0;
        self.bound = [1, 2];
    }
    pub(super) fn serve(
        &mut self,
        command: &Command,
        history: Vec<u8>,
        long: bool,
        touched: bool,
    ) -> Answer {
        let data = &command.data[..];
        if self.ended && command.code != 0x44 {
            return Err(0x6285);
        }
        match (command.code, command.first, command.second) {
            (0xa5, at @ 0..=2, 4) => {
                self.certificate = usize::from(at);
                let own = tlv::find(data, 0x60).and_then(|own| tlv::find(own, 0x5c));
                own.filter(|own| *own == b"\x7f\x21").ok_or(DATA)?;
                Ok(Vec::new())
            }
            (0xca, ..) => self.object(command.place(), history, long),
            (0xcc, 0x7f, 0x21) => {
                self.certificate += 1;
                let own = self.certificates.get(self.certificate);
                own.cloned().ok_or(REFERENCE)
            }
            (0x20, 0xff, which) if data.is_empty() => {
                self.closed(which)?;
                Ok(Vec::new())
            }
            (0x20, 0, which) => self.verify(which, data),
            (0x24, 0, 0x81) => {
                let size = self.user.word.len();
                let (old, new) = data.split_at_checked(size).ok_or(LENGTH)?;
                let (signs, opens) = (self.signs, self.opens);
                self.user.right = false;
                wrong(self.user.check(old))?;
                sized(new, 6)?;
                self.user.set(new);
                (self.signs, self.opens) = (signs, opens);
                Ok(Vec::new())
            }
            (0x24, 0, 0x83) => {
                let size = self.admin.word.len();
                let (old, new) = data.split_at_checked(size).ok_or(LENGTH)?;
                wrong(self.admin.check(old))?;
                sized(new, 8)?;
                self.admin.set(new);
                self.admin.right = true;
                Ok(Vec::new())
            }
            (0x2c, 0, 0x81) => {
                let size = self.code.word.len();
                let (code, new) = data.split_at_checked(size).ok_or(LENGTH)?;
                if size == 0 {
                    return Err(BLOCKED);
                }
                wrong(self.code.check(code))?;
                sized(new, 6)?;
                self.user.set(new);
                Ok(Vec::new())
            }
            (0x2c, 2, 0x81) => {
                self.admin()?;
                sized(data, 6)?;
                self.user.set(data);
                Ok(Vec::new())
            }
            (0xda, ..) => self.put(command.place(), data),
            (0xdb, 0x3f, 0xff) => self.import(data),
            (0x47, first @ (0x80 | 0x81), 0) => {
                let at = which(data).ok_or(DATA)?;
                if first == 0x80 {
                    self.admin()?;
                    let key = self.make(at)?;
                    self.keys[at] = Some(Own { key, from: 1 });
                    if at == 0 {
                        self.count = 0;
                    }
                }
                let own = self.keys[at].as_ref().ok_or(REFERENCE)?;
                Ok(tlv::value(0x7f49, &own.key.public()))
            }
            (0x2a, 0x9e, 0x9a) => {
                if !self.signs {
                    return Err(STATE);
                }
                self.asks(0xd6, touched)?;
                let own = self.sign(0, data)?;
                self.count += 1;
                // The first byte of these says whether the PIN counts again.
                self.signs = self.objects[&0xc4] != [0];
                Ok(own)
            }
            (0x88, 0, 0) => {
                if !self.opens {
                    return Err(STATE);
                }
                self.asks(0xd8, touched)?;
                self.sign(self.bound[1], data)
            }
            (0x2a, 0x80, 0x86) => {
                if !self.opens {
                    return Err(STATE);
                }
                self.asks(0xd7, touched)?;
                self.open(data)
            }
            (0x2a, 0x86, 0x80) => {
                if !self.opens {
                    return Err(STATE);
                }
                let sealed = self.chain(data, true)?;
                Ok([&[2][..], &sealed].concat())
            }
            (0x22, 0x41, own @ (0xb8 | 0xa4)) => {
                let key = match data {
                    [0x83, 1, key @ (2 | 3)] => usize::from(*key) - 1,
                    _ => return Err(DATA),
                };
                self.bound[usize::from(own == 0xa4)] = key;
                Ok(Vec::new())
            }
            (0x84, 0, 0) => {
                let mut out = Vec::new();
                if command.most > MOST {
                    return Err(LENGTH);
                }
                while out.len() < command.most {
                    out.extend(random::<32>().map_err(|_| CONDITION)?);
                }
                out.truncate(command.most);
                Ok(out)
            }
            (0xe6, 0, 0) => {
                if self.admin.left > 0 {
                    self.admin()?;
                }
                self.ended = true;
                Ok(Vec::new())
            }
            (0x44, 0, 0) => {
                if self.ended {
                    self.renew();
                }
                Ok(Vec::new())
            }
            (0xa5 | 0xcc | 0x20 | 0x24 | 0x2c | 0xdb | 0x47 | 0x2a | 0x88 | 0x22, ..) => Err(PLACE),
            (0x44 | 0xe6 | 0x84, ..) => Err(PLACE),
            _ => Err(if command.class == 0 { CODE } else { CLASS }),
        }
    }
    fn admin(&self) -> Result<(), u16> {
        self.admin.right.then_some(()).ok_or(STATE)
    }
    fn closed(&mut self, which: u8) -> Result<(), u16> {
        match which {
            0x81 => self.signs = false,
            0x82 => self.opens = false,
            0x83 => self.admin.right = false,
            _ => return Err(REFERENCE),
        }
        Ok(())
    }
    fn verify(&mut self, which: u8, word: &[u8]) -> Answer {
        match which {
            0x81 | 0x82 => {
                let own = if which == 0x81 {
                    &mut self.signs
                } else {
                    &mut self.opens
                };
                self.user.right = *own;
                *own = false;
                let left = self.user.check(word);
                *own = self.user.right;
                if word.is_empty() {
                    return left;
                }
                wrong(left)
            }
            0x83 if word.is_empty() => self.admin.check(word),
            0x83 => wrong(self.admin.check(word)),
            _ => Err(REFERENCE),
        }
    }
    /// Whether someone has to touch the card for this, and does.
    fn asks(&self, tag: u16, touched: bool) -> Result<(), u16> {
        let asks = self.objects[&tag][0] != 0;
        (!asks || touched).then_some(()).ok_or(TOUCH)
    }

    fn one(&self, tag: u16) -> &[u8] {
        self.objects.get(&tag).map_or(&[], |own| own)
    }
    fn object(&self, tag: u16, history: Vec<u8>, long: bool) -> Answer {
        let with = |tag: u16| tlv::value(u32::from(tag), self.one(tag));
        let joined = |first: u16, size: usize| {
            let parts = (first..first + 3).map(|tag| {
                let mut own = self.one(tag).to_vec();
                own.resize(size, 0);
                own
            });
            parts.collect::<Vec<_>>().concat()
        };
        let room = || {
            let size = [2, 2, (MOST >> 8) as u8, 0];
            [size, size].concat()
        };
        Ok(match tag {
            0x4f => self.name(),
            0x5f52 => history,
            0x65 => [with(0x5b), with(0x5f2d), with(0x5f35)].concat(),
            0x6e => {
                let mut kinds = Vec::new();
                for (at, own) in self.keys.iter().enumerate() {
                    kinds.extend([at as u8 + 1, own.as_ref().map_or(0, |own| own.from)]);
                }
                let states = self.states();
                let inside = [
                    tlv::value(0xc0, &self.abilities()),
                    with(0xc1),
                    with(0xc2),
                    with(0xc3),
                    tlv::value(0xc4, &states),
                    tlv::value(0xc5, &joined(0xc7, 20)),
                    tlv::value(0xc6, &joined(0xca, 20)),
                    tlv::value(0xcd, &joined(0xce, 4)),
                    tlv::value(0xde, &kinds),
                    with(0xd6),
                    with(0xd7),
                    with(0xd8),
                ];
                let mut out =
                    [tlv::value(0x4f, &self.name()), tlv::value(0x5f52, &history)].concat();
                if long {
                    out.extend(tlv::value(0x7f66, &room()));
                }
                out.extend(tlv::value(0x7f74, &[0x81, 1, 0x20]));
                out.extend(tlv::value(0x73, &inside.concat()));
                out
            }
            0x7a => tlv::value(0x93, &self.count.to_be_bytes()[1..]),
            0xc4 => self.states(),
            0x7f21 => self.certificates[self.certificate].clone(),
            0x7f66 if long => room(),
            0xfa => kinds(),
            0xf9 if !self.more => return Err(REFERENCE),
            0x0103 if !self.opens => return Err(STATE),
            0x0104 if !self.admin.right => return Err(STATE),
            0x0101..=0x0104 | 0x5e | 0x5f50 | 0xf9 | 0xd6..=0xd8 => self.one(tag).to_vec(),
            0xc1..=0xc3 => self.one(tag).to_vec(),
            _ => return Err(REFERENCE),
        })
    }
    fn states(&self) -> Vec<u8> {
        let again = self.objects[&0xc4][0];
        let left = [self.user.left, self.code.left, self.admin.left];
        [&[again, PIN, PIN, PIN][..], &left].concat()
    }
    fn abilities(&self) -> [u8; 10] {
        let [a, b] = (MOST as u16).to_be_bytes();
        let first = if self.more { 0x7f } else { 0x7c };
        [first, 0, a, b, a, b, a, b, 0, 1]
    }
    fn put(&mut self, tag: u16, data: &[u8]) -> Answer {
        let size = data.len();
        // Section 5 says who may write what, and section 4.4.2 how long it is.
        match tag {
            0x0101 | 0x0103 if !self.opens => return Err(STATE),
            0x0101 | 0x0103 => {}
            _ => self.admin()?,
        }
        let right = match tag {
            0x0101..=0x0104 | 0x5e | 0x5f50 => size <= MOST,
            0x5b => size <= 39,
            0x5f2d => size <= 8 && size % 2 == 0,
            0x5f35 | 0xc4 => size == 1,
            0xc7..=0xcc => size == 20,
            0xce..=0xd0 => size == 4,
            0xd6..=0xd8 => {
                let now = self.one(tag);
                if now[0] == 2 {
                    return Err(STATE);
                }
                size == 2 && data[0] <= 2 && data[1] == 0x20
            }
            0xc1..=0xc3 => {
                if !known(tag, data) {
                    return Err(DATA);
                }
                let at = usize::from(tag - 0xc1);
                if self.one(tag) != data {
                    self.keys[at] = None;
                }
                true
            }
            0xd3 => {
                if size > 0 {
                    sized(data, 8)?;
                }
                self.code.set(data);
                self.code.left = if size > 0 { 3 } else { 0 };
                return Ok(Vec::new());
            }
            0xd5 => {
                if self.more && [0, 16, 32].contains(&size) {
                    self.aes = data.to_vec();
                    return Ok(Vec::new());
                }
                false
            }
            0x7f21 => {
                if size > MOST {
                    return Err(LENGTH);
                }
                self.certificates[self.certificate] = data.to_vec();
                return Ok(Vec::new());
            }
            0xf9 if self.more => {
                if let (Some(user), Some(admin)) = (tlv::find(data, 0x87), tlv::find(data, 0x88)) {
                    self.user.set(user);
                    self.admin.set(admin);
                } else if tlv::find(data, 0x81) == Some(&[0]) {
                    self.user.set(b"123456");
                    self.admin.set(b"12345678");
                }
                true
            }
            _ => return Err(REFERENCE),
        };
        if !right {
            return Err(LENGTH);
        }
        self.objects.insert(tag, data.to_vec());
        Ok(Vec::new())
    }

    fn make(&self, at: usize) -> Result<Key, u16> {
        let kind = self.one(0xc1 + at as u16);
        let fault = |_| CONDITION;
        match kind[0] {
            1 => Key::rsa(usize::from(u16::from_be_bytes([kind[1], kind[2]]))).map_err(fault),
            _ => match &kind[1..] {
                ED25519 => Ok(Key::Edwards(random::<32>().map_err(fault)?.to_vec())),
                CV25519 => Ok(Key::Exchange(random().map_err(fault)?)),
                oid => {
                    let oid = oid.strip_suffix(&[0xff]).unwrap_or(oid);
                    Key::curve(ec::Name::of(oid).ok_or(DATA)?).map_err(fault)
                }
            },
        }
    }
    /// Section 4.4.3.12.
    fn import(&mut self, data: &[u8]) -> Answer {
        self.admin()?;
        let list = tlv::find(data, 0x4d).ok_or(DATA)?;
        let at = which(list).ok_or(DATA)?;
        let shape = tlv::find(list, 0x7f48).ok_or(DATA)?;
        let mut rest = tlv::find(list, 0x5f48).ok_or(DATA)?;
        let mut parts = BTreeMap::new();
        for (tag, size) in tlv::heads(shape).ok_or(DATA)? {
            let own;
            (own, rest) = rest.split_at_checked(size).ok_or(DATA)?;
            parts.insert(tag, own);
        }
        let part = |tag: u32| parts.get(&tag).copied().ok_or(DATA);
        let kind = self.one(0xc1 + at as u16);
        let key = match kind[0] {
            1 => {
                let half = usize::from(u16::from_be_bytes([kind[1], kind[2]])) / 16;
                let (p, q) = (part(0x92)?, part(0x93)?);
                if p.len() != half || q.len() != half {
                    return Err(DATA);
                }
                rsa_of(part(0x91)?, p, q).ok_or(DATA)?
            }
            _ => {
                let own = part(0x92)?;
                match &kind[1..] {
                    ED25519 if own.len() == 32 => Key::Edwards(own.to_vec()),
                    CV25519 => {
                        // Its highest byte comes first here.
                        let mut own: [u8; 32] = own.try_into().map_err(|_| DATA)?;
                        own.reverse();
                        Key::Exchange(own)
                    }
                    oid => {
                        let oid = oid.strip_suffix(&[0xff]).unwrap_or(oid);
                        let name = ec::Name::of(oid).ok_or(DATA)?;
                        if own.len() != name.size() {
                            return Err(DATA);
                        }
                        Key::Curve(name, name.key(own).ok_or(DATA)?)
                    }
                }
            }
        };
        self.keys[at] = Some(Own { key, from: 2 });
        if at == 0 {
            self.count = 0;
        }
        Ok(Vec::new())
    }
    /// Sections 7.2.10 and 7.2.13: a DigestInfo for RSA, and otherwise a digest.
    fn sign(&self, at: usize, data: &[u8]) -> Answer {
        let own = self.keys[at].as_ref().ok_or(REFERENCE)?;
        match &own.key {
            Key::Rsa(key) => {
                let size = key.bits() / 8;
                // The data have at most four tenths of the length.
                if data.is_empty() || data.len() * 10 > size * 4 {
                    return Err(LENGTH);
                }
                Ok(key.sign(&filled(data, size)))
            }
            Key::Curve(name, key) => {
                if data.len() < 20 || data.len() > name.size().max(64) {
                    return Err(LENGTH);
                }
                let pair = Key::pair(*name, &**key, data).ok_or(CONDITION)?;
                Ok(pair.concat())
            }
            Key::Edwards(seed) => Ok(edwards::Name::Ed25519.sign(seed, data)),
            Key::Exchange(_) => Err(CONDITION),
        }
    }
    /// Section 7.2.11.
    fn open(&self, data: &[u8]) -> Answer {
        let (first, rest) = data.split_first().ok_or(LENGTH)?;
        if *first == 2 {
            return self.chain(rest, false);
        }
        let own = self.keys[self.bound[0]].as_ref().ok_or(REFERENCE)?;
        let point = || {
            let own = tlv::find(data, 0xa6).and_then(|own| tlv::find(own, 0x7f49));
            own.and_then(|own| tlv::find(own, 0x86)).ok_or(DATA)
        };
        match (&own.key, first) {
            (Key::Rsa(key), 0) => {
                if rest.len() != key.bits() / 8 {
                    return Err(LENGTH);
                }
                key.decrypt(rest).ok_or(DATA)
            }
            (Key::Curve(_, key), 0xa6) => {
                let mut out = key.product(point()?).ok_or(DATA)?;
                if !self.whole {
                    out = out[1..out.len().div_ceil(2)].to_vec();
                }
                Ok(out)
            }
            (Key::Exchange(key), 0xa6) => {
                let point = point()?;
                let own = match point {
                    [0x40, rest @ ..] if rest.len() == 32 => rest,
                    own => own,
                };
                Ok(x25519(key, own.try_into().map_err(|_| DATA)?).to_vec())
            }
            _ => Err(DATA),
        }
    }
    /// AES with chained blocks, and an initial value of zeros.
    fn chain(&self, data: &[u8], seal: bool) -> Answer {
        if self.aes.is_empty() {
            return Err(REFERENCE);
        }
        if data.is_empty() || data.len() % 16 != 0 {
            return Err(LENGTH);
        }
        let aes = Aes::new(&self.aes);
        let mut last = [0; 16];
        let mut out = Vec::new();
        for block in data.chunks(16) {
            let mut own = [0; 16];
            own.copy_from_slice(block);
            if seal {
                own.iter_mut().zip(last).for_each(|(a, b)| *a ^= b);
                aes.encrypt_block(&mut own);
                last = own;
            } else {
                let mut one = [own];
                aes.decrypt_blocks(&mut one);
                one[0].iter_mut().zip(last).for_each(|(a, b)| *a ^= b);
                last = own;
                own = one[0];
            }
            out.extend(own);
        }
        Ok(out)
    }
}
impl Default for OpenPgp {
    fn default() -> Self {
        Self::new()
    }
}
/// A PIN that is wrong has a status of its own here (section 7.9).
fn wrong(own: Answer) -> Answer {
    own.map_err(|status| if status >> 4 == 0x63c { STATE } else { status })
}
fn sized(word: &[u8], least: usize) -> Result<(), u16> {
    let fits = (least..=usize::from(PIN)).contains(&word.len());
    fits.then_some(()).ok_or(DATA)
}
/// The key that a control reference template names, short or with a number.
fn which(raw: &[u8]) -> Option<usize> {
    let (tag, own) = *tlv::all(raw)?.first()?;
    let at = match tag {
        0xb6 => 0,
        0xb8 => 1,
        0xa4 => 2,
        _ => return None,
    };
    let number = tlv::find(own, 0x84);
    (own.is_empty() || number == Some(&[at as u8 + 1])).then_some(at)
}
/// The attributes that the keys can have, as the object FA lists them.
fn kinds() -> Vec<u8> {
    let mut out = Vec::new();
    for tag in 0xc1..=0xc3u32 {
        for bits in [2048u16, 3072, 4096] {
            let [a, b] = bits.to_be_bytes();
            out.extend(tlv::value(tag, &[1, a, b, 0, 32, 0]));
        }
        let first = if tag == 0xc2 { 0x12 } else { 0x13 };
        for name in CURVES {
            out.extend(tlv::value(tag, &[&[first], name.oid()].concat()));
        }
        let last = match tag {
            0xc2 => [&[0x12][..], CV25519].concat(),
            _ => [&[0x16][..], ED25519].concat(),
        };
        out.extend(tlv::value(tag, &last));
    }
    out
}
const CURVES: [ec::Name; 6] = [
    ec::Name::P256,
    ec::Name::P384,
    ec::Name::P521,
    ec::Name::Brainpool256,
    ec::Name::Brainpool384,
    ec::Name::Brainpool512,
];
/// Whether these are attributes that a key can have. The length of the public exponent, and the
/// last byte that says how a key comes in, may differ from what the list has.
fn known(tag: u16, data: &[u8]) -> bool {
    let list = kinds();
    let mut own = tlv::all(&list).into_iter().flatten();
    own.any(|(kind, own)| {
        let same = match (own[0], data) {
            (1, [1, a, b, 0, 17..=32, 0]) => own[1..3] == [*a, *b],
            (1, _) => false,
            _ => own == data.strip_suffix(&[0xff]).unwrap_or(data),
        };
        kind == u32::from(tag) && same
    })
}
/// A key of RSA from its public exponent and its primes. The rest follows from them.
fn rsa_of(e: &[u8], p: &[u8], q: &[u8]) -> Option<Key> {
    let e = e
        .iter()
        .try_fold(0u32, |n, b| n.checked_mul(256).map(|n| n | u32::from(*b)))?;
    let own = fresh::Rsa::from_primes(e, p, q)?;
    let key = rsa::Private::new(&own.n, e, &own.d)?;
    Some(Key::Rsa(key.with(&own.p, &own.q, &own.qi)))
}
