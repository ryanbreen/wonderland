//! The application for Personal Identity Verification, by NIST SP 800-73-5 parts 1 and 2, and SP
//! 800-78-5. The sections are those of part 2 unless they say otherwise.
use super::{
    tlv, Answer, Command, Key, Pin, CLASS, CODE, CONDITION, DATA, LENGTH, PLACE, REFERENCE, STATE,
};
use bu_cipher::{
    aes::Aes,
    der::{integer, sequence, value},
    des::Triple,
    ec, hash, random,
    signature::pkcs1,
};
use std::{collections::BTreeMap, io};

/// The name of the application, and its version (part 1, section 2.2).
const NAME: &[u8] = &[0xa0, 0, 0, 3, 8, 0, 0, 0x10, 0, 1, 0];
/// The key of the card's administrator. Many cards come with this one.
const ADMIN: [u8; 24] = [
    1, 2, 3, 4, 5, 6, 7, 8, 1, 2, 3, 4, 5, 6, 7, 8, 1, 2, 3, 4, 5, 6, 7, 8,
];
/// The references of a key for signatures, whose PIN counts once, and of one that needs none.
const SIGNS: u8 = 0x9c;
const FREE: u8 = 0x9e;
const NONE: u16 = 0x6a82;
/// The size of a block and what one block comes out as, for a key of the administrator.
type Cipher = (usize, Box<dyn Fn(&[u8]) -> Vec<u8>>);

pub struct Piv {
    objects: BTreeMap<Vec<u8>, Vec<u8>>,
    keys: BTreeMap<u8, Key>,
    pin: Pin,
    puk: Pin,
    /// The number of the administrator's algorithm.
    kind: u8,
    admin: bool,
    /// Whether the PIN came with the command before.
    fresh: bool,
    /// What the administrator's side has to give back.
    asked: Vec<u8>,
}
impl Piv {
    pub fn new() -> Self {
        let mut own = Self {
            objects: BTreeMap::new(),
            keys: BTreeMap::new(),
            pin: Pin::new(b"123456\xff\xff", 3),
            puk: Pin::new(b"12345678", 3),
            kind: 3,
            admin: false,
            fresh: false,
            asked: Vec::new(),
        };
        own.number(&std::array::from_fn(|at| 0x10 + at as u8));
        own
    }
    /// The number of the card (part 1, section 3.1.2): the form of FASC-N of a card that is no
    /// agency's, a number, the day it ends, and no signature.
    pub fn number(&mut self, number: &[u8; 16]) {
        let holder = [
            tlv::value(0x30, &[0; 25]),
            tlv::value(0x34, number),
            tlv::value(0x35, b"20991231"),
            tlv::value(0x3e, &[]),
            tlv::value(0xfe, &[]),
        ];
        self.objects
            .insert(vec![0x5f, 0xc1, 2], holder.concat());
    }
    /// A card whose maker gave it no number.
    pub fn nameless(&mut self) {
        self.objects.remove(&[0x5f, 0xc1, 2][..]);
    }
    /// Another PIN of six digits, for which nobody was wrong yet.
    pub fn pin(&mut self, digits: &[u8; 6]) {
        self.pin = Pin::new(&[&digits[..], &[0xff; 2]].concat(), 3);
    }
    /// How often someone may still be wrong about the PIN.
    pub fn left(&self) -> u8 {
        self.pin.left
    }
    /// A key that a file holds, or a new one of "rsa1024", "rsa2048", "rsa3072", "p256", or "p384",
    /// with a certificate that it signs itself.
    pub fn add(&mut self, slot: u8, kind: &str, title: &str) -> io::Result<()> {
        let key = match kind {
            "p256" => Key::curve(ec::Name::P256)?,
            "p384" => Key::curve(ec::Name::P384)?,
            "rsa1024" => Key::rsa(1024)?,
            "rsa2048" => Key::rsa(2048)?,
            "rsa3072" => Key::rsa(3072)?,
            file => Key::read(&std::fs::read(file)?).ok_or(io::ErrorKind::InvalidData)?,
        };
        let certificate = certificate(&key, title).ok_or(io::ErrorKind::InvalidData)?;
        self.keep(slot, &certificate)?;
        self.keys.insert(slot, key);
        Ok(())
    }
    /// Another certificate for a key.
    pub fn keep(&mut self, slot: u8, certificate: &[u8]) -> io::Result<()> {
        let tag = object(slot).ok_or(io::ErrorKind::InvalidInput)?;
        let own = [
            tlv::value(0x70, certificate),
            tlv::value(0x71, &[0]),
            tlv::value(0xfe, &[]),
        ];
        self.objects.insert(tag.to_vec(), own.concat());
        Ok(())
    }
    pub(super) fn is(&self, name: &[u8]) -> bool {
        name.len() >= 5 && NAME.starts_with(name)
    }
    /// Section 3.1.1.
    pub(super) fn hello(&mut self, _long: bool) -> Vec<u8> {
        self.forget();
        let inside = [
            tlv::value(0x4f, &NAME[5..]),
            tlv::value(0x79, &tlv::value(0x4f, &NAME[..5])),
            tlv::value(0x50, b"Stand-in for PIV"),
        ];
        tlv::value(0x61, &inside.concat())
    }
    pub(super) fn forget(&mut self) {
        self.pin.right = false;
        self.puk.right = false;
        self.admin = false;
        self.fresh = false;
        self.asked.clear();
    }
    pub(super) fn serve(&mut self, command: &Command, _touched: bool) -> Answer {
        let data = &command.data[..];
        let fresh = std::mem::take(&mut self.fresh);
        match (command.code, command.first, command.second) {
            (0xcb, 0x3f, 0xff) => self.object(tlv::find(data, 0x5c).ok_or(DATA)?),
            (0x20, 0xff, 0x80) if data.is_empty() => {
                self.pin.right = false;
                Ok(Vec::new())
            }
            (0x20, 0, 0x80) => {
                if !data.is_empty() {
                    padded(data)?;
                }
                let own = self.pin.check(data);
                self.fresh = own.is_ok();
                own
            }
            (0x24, 0, which @ (0x80 | 0x81)) => {
                let (old, new) = data.split_at_checked(8).ok_or(LENGTH)?;
                let own = if which == 0x80 {
                    padded(old)?;
                    padded(new)?;
                    &mut self.pin
                } else {
                    if new.len() != 8 {
                        return Err(LENGTH);
                    }
                    &mut self.puk
                };
                own.check(old)?;
                own.set(new);
                Ok(Vec::new())
            }
            (0x2c, 0, 0x80) => {
                let (puk, new) = data.split_at_checked(8).ok_or(LENGTH)?;
                padded(new)?;
                self.puk.check(puk)?;
                self.puk.right = false;
                self.pin.set(new);
                Ok(Vec::new())
            }
            (0x87, kind, 0x9b) => self.manage(kind, tlv::find(data, 0x7c).ok_or(DATA)?),
            (0x87, kind, slot) => self.act(kind, slot, tlv::find(data, 0x7c).ok_or(DATA)?, fresh),
            (0xdb, 0x3f, 0xff) => {
                if !self.admin {
                    return Err(STATE);
                }
                let tag = tlv::find(data, 0x5c).ok_or(DATA)?.to_vec();
                let own = tlv::find(data, 0x53).ok_or(DATA)?;
                if own.is_empty() {
                    self.objects.remove(&tag);
                } else {
                    self.objects.insert(tag, own.to_vec());
                }
                Ok(Vec::new())
            }
            (0x47, 0, slot) => {
                if !self.admin {
                    return Err(STATE);
                }
                let kind = tlv::find(data, 0xac).and_then(|own| tlv::find(own, 0x80));
                let key = match kind.ok_or(DATA)? {
                    [5] => Key::rsa(3072),
                    [7] => Key::rsa(2048),
                    [0x11] => Key::curve(ec::Name::P256),
                    [0x14] => Key::curve(ec::Name::P384),
                    _ => return Err(DATA),
                };
                object(slot).ok_or(PLACE)?;
                let key = key.map_err(|_| CONDITION)?;
                let public = tlv::value(0x7f49, &key.public());
                self.keys.insert(slot, key);
                Ok(public)
            }
            (0xcb | 0x20 | 0x24 | 0x2c | 0xdb, ..) => Err(PLACE),
            _ => Err(if command.class == 0 { CODE } else { CLASS }),
        }
    }
    fn object(&self, tag: &[u8]) -> Answer {
        match tag {
            // Which PINs there are (part 1, section 3.3.2).
            [0x7e] => {
                let inside = [tlv::value(0x4f, NAME), tlv::value(0x5f2f, &[0x40, 0])];
                Ok(tlv::value(0x7e, &inside.concat()))
            }
            // The holder's fingerprints, what the card shows, and the holder's face.
            [0x5f, 0xc1, 3 | 9 | 8] if !self.pin.right => Err(STATE),
            _ => {
                let own = self.objects.get(tag).ok_or(NONE)?;
                Ok(tlv::value(0x53, own))
            }
        }
    }
    /// Section 3.2.4 for the administrator, with either side first.
    fn manage(&mut self, kind: u8, inside: &[u8]) -> Answer {
        if kind != self.kind && !(kind == 0 && self.kind == 3) {
            return Err(PLACE);
        }
        let (size, seal) = self.cipher();
        let asked = std::mem::take(&mut self.asked);
        let list = tlv::all(inside).ok_or(DATA)?;
        let find = |tag: u32| list.iter().find(|own| own.0 == tag).map(|own| own.1);
        let new = || Ok::<_, u16>(random::<16>().map_err(|_| CONDITION)?[..size].to_vec());
        let one = |tag, own: &[u8]| Ok(tlv::value(0x7c, &tlv::value(tag, own)));
        match (find(0x80), find(0x81), find(0x82)) {
            (Some(&[]), None, None) => {
                self.asked = new()?;
                one(0x80, &seal(&self.asked))
            }
            (None, Some(&[]), None) => {
                self.asked = new()?;
                one(0x81, &self.asked)
            }
            (Some(own), Some(other), _) if other.len() == size => {
                self.admin = !asked.is_empty() && own == asked;
                self.admin.then_some(()).ok_or(STATE)?;
                one(0x82, &seal(other))
            }
            (None, None, Some(own)) => {
                self.admin = !asked.is_empty() && own == seal(&asked);
                self.admin.then(Vec::new).ok_or(STATE)
            }
            _ => Err(DATA),
        }
    }
    fn cipher(&self) -> Cipher {
        if self.kind == 3 {
            let own = Triple::new(&ADMIN);
            return (
                8,
                Box::new(move |block| {
                    let mut out = block.to_vec();
                    own.encrypt(&mut out);
                    out
                }),
            );
        }
        let own = Aes::new(&ADMIN);
        (
            16,
            Box::new(move |block| {
                let mut out = [0; 16];
                out.copy_from_slice(block);
                own.encrypt_block(&mut out);
                out.to_vec()
            }),
        )
    }
    /// The same section for the holder's keys.
    fn act(&mut self, kind: u8, slot: u8, inside: &[u8], fresh: bool) -> Answer {
        let key = self.keys.get(&slot).ok_or(REFERENCE)?;
        match slot {
            FREE => {}
            SIGNS if !fresh => return Err(STATE),
            _ if !self.pin.right => return Err(STATE),
            _ => {}
        }
        let own = match key {
            Key::Rsa(own) => match own.bits() {
                1024 => 6,
                2048 => 7,
                _ => 5,
            },
            Key::Curve(ec::Name::P256, _) => 0x11,
            _ => 0x14,
        };
        if own != kind {
            return Err(PLACE);
        }
        let list = tlv::all(inside).ok_or(DATA)?;
        let find = |tag: u32| list.iter().find(|own| own.0 == tag).map(|own| own.1);
        find(0x82).filter(|own| own.is_empty()).ok_or(DATA)?;
        let out = match (key, find(0x81), find(0x85)) {
            (Key::Rsa(key), Some(own), None) => {
                if own.len() != key.bits() / 8 {
                    return Err(LENGTH);
                }
                key.raw(own).ok_or(DATA)?
            }
            (Key::Curve(name, key), Some(own), None) => {
                // SP 800-78-5, table 7: SHA-256 for the one curve, and SHA-384 for the other.
                if own.len() != name.size() {
                    return Err(LENGTH);
                }
                let [r, s] = Key::pair(*name, &**key, own).ok_or(CONDITION)?;
                sequence(&[&integer(&r), &integer(&s)])
            }
            (Key::Curve(_, key), None, Some(point)) => key.shared(point).ok_or(DATA)?,
            _ => return Err(DATA),
        };
        Ok(tlv::value(0x7c, &tlv::value(0x82, &out)))
    }
}
impl Default for Piv {
    fn default() -> Self {
        Self::new()
    }
}
/// A PIN has six to eight digits, and ff fills it up (section 2.4.3).
fn padded(word: &[u8]) -> Result<(), u16> {
    let digits = word.iter().take_while(|b| b.is_ascii_digit()).count();
    let right = word.len() == 8 && digits >= 6 && word[digits..].iter().all(|b| *b == 0xff);
    right.then_some(()).ok_or(DATA)
}
/// The object with the certificate of a key (part 1, table 3 and section 5.1).
fn object(slot: u8) -> Option<[u8; 3]> {
    let last = match slot {
        0x9a => 5,
        SIGNS => 0x0a,
        0x9d => 0x0b,
        FREE => 1,
        0x82..=0x95 => slot - 0x82 + 0x0d,
        _ => return None,
    };
    Some([0x5f, 0xc1, last])
}
/// A certificate of RFC 5280, section 4.1, that a key signs for itself.
fn certificate(key: &Key, title: &str) -> Option<Vec<u8>> {
    const RSA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01";
    const RSA_SHA256: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0b";
    const EC: &[u8] = b"\x2a\x86\x48\xce\x3d\x02\x01";
    const ECDSA_SHA256: &[u8] = b"\x2a\x86\x48\xce\x3d\x04\x03\x02";
    const NAME: &[u8] = b"\x55\x04\x03";
    let bits = |own: &[u8]| value(3, &[&[0], own].concat());
    let (kind, public) = match key {
        Key::Rsa(own) => {
            let (n, e) = own.public();
            let public = sequence(&[&integer(n), &integer(&e.to_be_bytes())]);
            let info = sequence(&[&value(6, RSA), &value(5, &[])]);
            (
                sequence(&[&value(6, RSA_SHA256), &value(5, &[])]),
                sequence(&[&info, &bits(&public)]),
            )
        }
        Key::Curve(name, own) => {
            let info = sequence(&[&value(6, EC), &value(6, name.oid())]);
            (
                sequence(&[&value(6, ECDSA_SHA256)]),
                sequence(&[&info, &bits(&own.public())]),
            )
        }
        _ => return None,
    };
    let name = sequence(&[&value(
        49,
        &sequence(&[&value(6, NAME), &value(12, title.as_bytes())]),
    )]);
    let times = sequence(&[&value(23, b"260101000000Z"), &value(23, b"491231235959Z")]);
    let body = sequence(&[
        &value(0xa0, &integer(&[2])),
        &integer(&[1]),
        &kind,
        &name,
        &times,
        &name,
        &public,
    ]);
    let digest = hash(256, &body);
    let signature = match key {
        Key::Rsa(own) => own.sign(&pkcs1(256, &digest, own.bits() / 8)),
        Key::Curve(name, own) => {
            let [r, s] = Key::pair(*name, &**own, &digest)?;
            sequence(&[&integer(&r), &integer(&s)])
        }
        _ => return None,
    };
    Some(sequence(&[&body, &kind, &bits(&signature)]))
}
