//! The ciphers by their numbers (RFC 9580, 9.3), and the key that a passphrase stands for (3.7).
use crate::{algorithm::Hash, packet::Bytes, say::Result};
use bu_cipher::{
    aes::Aes,
    camellia::Camellia,
    modes::{Block, Mode, Run, Suite},
    ocb::{Core, Ocb},
};
use bu_secret::Secret;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cipher(pub u8);
/// The number of each cipher, its name, and what does it, where that is here.
const CIPHERS: [(u8, &str, Option<Block>); 11] = [
    (1, "IDEA", None),
    (2, "3DES", Some(Block::Des3(24))),
    (3, "CAST5", Some(Block::Cast5)),
    (4, "BLOWFISH", None),
    (7, "AES", Some(Block::Aes(16))),
    (8, "AES192", Some(Block::Aes(24))),
    (9, "AES256", Some(Block::Aes(32))),
    (10, "TWOFISH", None),
    (11, "CAMELLIA128", Some(Block::Camellia(16))),
    (12, "CAMELLIA192", Some(Block::Camellia(24))),
    (13, "CAMELLIA256", Some(Block::Camellia(32))),
];
impl Cipher {
    pub const DES3: Self = Self(2);
    pub const AES: Self = Self(7);
    pub const AES192: Self = Self(8);
    pub const AES256: Self = Self(9);

    fn row(self) -> Option<&'static (u8, &'static str, Option<Block>)> {
        CIPHERS.iter().find(|own| own.0 == self.0)
    }
    /// One by its name, or as `S9`.
    pub fn named(text: &[u8]) -> Option<Self> {
        let text = if text.eq_ignore_ascii_case(b"AES128") {
            b"AES"
        } else {
            text
        };
        let own = |row: &&(u8, &str, Option<Block>)| row.1.as_bytes().eq_ignore_ascii_case(text);
        if let Some(own) = CIPHERS.iter().find(own) {
            return Some(Self(own.0));
        }
        let number = text.strip_prefix(b"S").or(text.strip_prefix(b"s"))?;
        let number = std::str::from_utf8(number).ok()?.parse().ok()?;
        Self(number).row().map(|own| Self(own.0))
    }
    pub fn name(self) -> &'static str {
        self.row().map_or("?", |own| own.1)
    }
    fn suite(self) -> Option<Suite> {
        let mode = Mode::Cfb(if self.is_old() { 64 } else { 128 });
        Some(Suite::Blocks(self.row()?.2?, mode))
    }
    /// The bytes of its key. None for a cipher that is not here.
    pub fn key(self) -> Option<usize> {
        self.suite().map(Suite::key)
    }
    /// Whether its blocks have 8 bytes, which is too few for many data.
    pub fn is_old(self) -> bool {
        self.0 < 7
    }
    pub fn block(self) -> usize {
        if self.is_old() {
            8
        } else {
            16
        }
    }
    /// The cipher with feedback, as messages have it. Each piece but the last one is a multiple of
    /// 64 bytes.
    pub fn stream(self, key: &[u8], iv: &[u8], encrypt: bool) -> Option<Run> {
        Run::new(self.suite()?, key, iv, encrypt)
    }
    pub fn ocb(self, key: &[u8]) -> Option<Ocb> {
        if self.key()? != key.len() {
            return None;
        }
        Some(Ocb::new(match self.row()?.2? {
            Block::Aes(_) => Core::Aes(Aes::new(key)),
            Block::Camellia(_) => Core::Camellia(Box::new(Camellia::new(key))),
            _ => return None,
        }))
    }
}

/// How a passphrase becomes a key.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    /// 0 for the hash alone, 1 with a salt, and 3 with the two many times.
    pub mode: u8,
    pub hash: Hash,
    pub salt: [u8; 8],
    /// How many bytes are hashed, in the form of the packets.
    pub count: u8,
}
/// The number of bytes that a count stands for.
pub const fn bytes(count: u8) -> u32 {
    (16 + (count & 15) as u32) << ((count >> 4) as u32 + 6)
}
/// The smallest count for so many bytes.
pub fn count(size: u32) -> u8 {
    (0..=255).find(|own| bytes(*own) >= size).unwrap_or(255)
}
impl Stretch {
    pub fn new(mode: u8, hash: Hash, count: u8) -> Result<Self> {
        let salt = bu_cipher::random()?;
        Ok(Self {
            mode,
            hash,
            salt,
            count,
        })
    }
    /// The one at the front of some bytes, or why it cannot be used.
    pub fn read(raw: &mut Bytes) -> std::result::Result<Self, String> {
        let short = || String::from("too short");
        let mode = raw.byte().ok_or_else(short)?;
        if !matches!(mode, 0 | 1 | 3) {
            return Err(format!("unknown S2K mode {mode}"));
        }
        let hash = Hash(raw.byte().ok_or_else(short)?);
        let mut own = Self {
            mode,
            hash,
            salt: [0; 8],
            count: 0,
        };
        if mode > 0 {
            own.salt.copy_from_slice(raw.take(8).ok_or_else(short)?);
        }
        if mode == 3 {
            own.count = raw.byte().ok_or_else(short)?;
        }
        Ok(own)
    }
    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend([self.mode, self.hash.0]);
        if self.mode > 0 {
            out.extend(self.salt);
        }
        if self.mode == 3 {
            out.push(self.count);
        }
    }
    /// So many bytes of a key. None for a hash that is not here.
    pub fn key(&self, passphrase: &[u8], size: usize) -> Option<Secret> {
        let salt = if self.mode > 0 { &self.salt[..] } else { &[] };
        let total = if self.mode == 3 {
            bytes(self.count) as usize
        } else {
            0
        };
        stretched(self.hash, salt, passphrase, total, size)
    }
}
/// A hash over the salt and the passphrase, again and again up to so many bytes, but once at least.
pub fn stretched(
    hash: Hash,
    salt: &[u8],
    passphrase: &[u8],
    total: usize,
    size: usize,
) -> Option<Secret> {
    let once = salt.len() + passphrase.len();
    let total = total.max(once);
    let many = total.div_ceil(once.max(1)).min(1 + 16384 / once.max(1));
    let mut all = Secret(Vec::with_capacity(once * many));
    for _ in 0..many {
        all.0.extend(salt);
        all.0.extend(passphrase);
    }
    let mut key = Secret(Vec::with_capacity(size + 64));
    let mut zeros = 0;
    while key.len() < size {
        let mut digest = hash.start()?;
        digest.update(&vec![0; zeros]);
        let mut left = total;
        while left > 0 {
            let some = left.min(all.len());
            digest.update(&all[..some]);
            left -= some;
        }
        let mut own = digest.finish();
        key.0.extend(&own);
        bu_sys::wipe(&mut own);
        zeros += 1;
    }
    bu_sys::wipe(&mut key.0[size..]);
    key.0.truncate(size);
    Some(key)
}

#[test]
fn counts_of_a_passphrase() {
    assert_eq!((bytes(255), bytes(159)), (65_011_712, 1_015_808));
    assert_eq!((count(1_000_000), count(1024), count(100)), (159, 0, 0));
    let own = Stretch {
        mode: 0,
        hash: Hash::SHA1,
        salt: [0; 8],
        count: 0,
    };
    let key = own.key(b"abc", 32).unwrap();
    assert_eq!(key[..20], Hash::SHA1.of(&[b"abc"]));
    assert_eq!(key[20..], Hash::SHA1.of(&[b"\0abc"])[..12]);
}
