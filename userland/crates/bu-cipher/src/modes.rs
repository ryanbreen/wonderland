//! Block ciphers in the modes of NIST SP 800-38A, and ChaCha20, over a text that comes in pieces.
use super::{aes::Aes, camellia::Camellia, cast5::Cast5, chacha::chacha20_xor, des::Triple};

/// How the blocks go together (SP 800-38A section 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Ecb,
    Cbc,
    /// Feedback of so many bits: a whole block, 8, or 1.
    Cfb(u8),
    Ofb,
    Ctr,
}
/// A block cipher, and the bytes of its key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Block {
    Aes(usize),
    Camellia(usize),
    /// With three keys, or with two, the first of which is the third as well.
    Des3(usize),
    Cast5,
}
/// A cipher that takes a text of any length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suite {
    Blocks(Block, Mode),
    /// The vector has a counter, the lowest byte first, before a nonce. They have four bytes and
    /// twelve in RFC 8439, whose text can have no more than 256 GiB. A longer one carries over
    /// into the next four bytes, so that no block of the key stream is there twice.
    ChaCha20,
}
impl Suite {
    /// The bytes of the key.
    pub fn key(self) -> usize {
        match self {
            Self::Blocks(Block::Aes(size) | Block::Camellia(size) | Block::Des3(size), _) => size,
            Self::Blocks(Block::Cast5, _) => 16,
            Self::ChaCha20 => 32,
        }
    }
    /// The bytes of the initial vector.
    pub fn iv(self) -> usize {
        match self {
            Self::Blocks(_, Mode::Ecb) => 0,
            Self::Blocks(Block::Des3(_) | Block::Cast5, _) => 8,
            _ => 16,
        }
    }
    /// The bytes that a text has to be a multiple of, or 1.
    pub fn block(self) -> usize {
        match self {
            Self::Blocks(block, Mode::Ecb | Mode::Cbc) => match block {
                Block::Des3(_) | Block::Cast5 => 8,
                _ => 16,
            },
            _ => 1,
        }
    }
}

enum Core {
    Aes(Aes),
    Camellia(Box<Camellia>),
    Des3(Box<Triple>),
    Cast5(Box<Cast5>),
    ChaCha20([u8; 32], [u8; 12]),
}
impl Core {
    /// Encrypt or decrypt independent blocks of 16 or 8 bytes.
    fn blocks(&self, encrypt: bool, data: &mut [u8]) {
        let wide = data.as_chunks_mut::<16>().0;
        match (self, encrypt) {
            (Self::Aes(own), true) => own.encrypt_blocks(wide),
            (Self::Aes(own), false) => own.decrypt_blocks(wide),
            (Self::Camellia(own), true) => wide.iter_mut().for_each(|one| own.encrypt_block(one)),
            (Self::Camellia(own), false) => own.decrypt_blocks(wide),
            (Self::Des3(own), true) => data.chunks_exact_mut(8).for_each(|one| own.encrypt(one)),
            (Self::Des3(own), false) => data.chunks_exact_mut(8).for_each(|one| own.decrypt(one)),
            (Self::Cast5(own), true) => data.chunks_exact_mut(8).for_each(|one| own.encrypt(one)),
            (Self::Cast5(own), false) => data.chunks_exact_mut(8).for_each(|one| own.decrypt(one)),
            (Self::ChaCha20(..), _) => {}
        }
    }
}

/// A cipher at work.
pub struct Run {
    core: Core,
    mode: Mode,
    encrypt: bool,
    /// The vector, and then what the mode carries on from block to block.
    last: Vec<u8>,
    counter: u128,
}
impl Drop for Run {
    fn drop(&mut self) {
        if let Core::ChaCha20(key, _) = &mut self.core {
            bu_sys::wipe(key);
        }
        bu_sys::wipe(&mut self.last);
    }
}
fn exclusive(own: &mut [u8], other: &[u8]) {
    own.iter_mut().zip(other).for_each(|(a, b)| *a ^= b);
}
impl Run {
    /// None if the key or the vector has another length than the suite wants.
    pub fn new(suite: Suite, key: &[u8], iv: &[u8], encrypt: bool) -> Option<Self> {
        if key.len() != suite.key() || iv.len() != suite.iv() {
            return None;
        }
        let mut counter = iv.iter().fold(0, |n, b| n << 8 | u128::from(*b));
        let (core, mode) = match suite {
            Suite::Blocks(Block::Aes(_), mode) => (Core::Aes(Aes::new(key)), mode),
            Suite::Blocks(Block::Camellia(_), mode) => {
                (Core::Camellia(Box::new(Camellia::new(key))), mode)
            }
            Suite::Blocks(Block::Des3(_), mode) => {
                let mut whole = [key, &key[..24 - key.len()]].concat();
                let own = Triple::new(&whole);
                bu_sys::wipe(&mut whole);
                (Core::Des3(Box::new(own)), mode)
            }
            Suite::Blocks(Block::Cast5, mode) => (
                Core::Cast5(Box::new(Cast5::new(key.try_into().ok()?))),
                mode,
            ),
            Suite::ChaCha20 => {
                let (count, _) = iv.split_first_chunk::<8>()?;
                counter = u64::from_le_bytes(*count).into();
                let core = Core::ChaCha20(key.try_into().ok()?, iv[4..].try_into().ok()?);
                (core, Mode::Ctr)
            }
        };
        Some(Self {
            core,
            mode,
            encrypt,
            last: iv.to_vec(),
            counter,
        })
    }
    /// Encrypt or decrypt the next piece in place. Each piece but the last one is a multiple of 64
    /// bytes, and the last one is a multiple of `Suite::block`.
    pub fn run(&mut self, data: &mut [u8]) {
        let size = self.last.len();
        match self.mode {
            Mode::Ecb => self.core.blocks(self.encrypt, data),
            Mode::Cbc if self.encrypt => {
                if let (Core::Aes(own), Ok(last)) =
                    (&self.core, <&mut [u8; 16]>::try_from(&mut self.last[..]))
                {
                    return own.chain(last, data.as_chunks_mut::<16>().0);
                }
                for block in data.chunks_exact_mut(size) {
                    exclusive(block, &self.last);
                    self.core.blocks(true, block);
                    self.last.copy_from_slice(block);
                }
            }
            Mode::Cbc => {
                let mut before = [0; 1024];
                for part in data.chunks_mut(before.len()) {
                    let before = &mut before[..part.len()];
                    before.copy_from_slice(part);
                    self.core.blocks(false, part);
                    exclusive(&mut part[..size], &self.last);
                    exclusive(&mut part[size..], before);
                    self.last.copy_from_slice(&before[before.len() - size..]);
                }
            }
            Mode::Cfb(8) => self.eighths(data),
            Mode::Cfb(1) => self.bits(data),
            Mode::Cfb(_) if !self.encrypt && size == 16 => self.unfed(data),
            Mode::Cfb(_) if matches!(self.core, Core::Aes(_)) => self.fed(data),
            Mode::Cfb(_) => {
                for block in data.chunks_mut(size) {
                    let mut key = self.last.clone();
                    self.core.blocks(true, &mut key);
                    let taken = (!self.encrypt).then(|| block.to_vec());
                    exclusive(block, &key);
                    let fed = taken.as_deref().unwrap_or(block);
                    self.last[..fed.len()].copy_from_slice(fed);
                }
            }
            Mode::Ofb => {
                for block in data.chunks_mut(size) {
                    self.core.blocks(true, &mut self.last);
                    exclusive(block, &self.last);
                }
            }
            Mode::Ctr => self.count(data),
        }
    }
    fn count(&mut self, data: &mut [u8]) {
        match &mut self.core {
            Core::Aes(own) => own.count(&mut self.counter, data),
            Core::ChaCha20(key, nonce) => {
                let mut rest = data;
                while !rest.is_empty() {
                    let low = self.counter as u32;
                    // As far as the lower half of the counter goes.
                    let blocks = u64::from(u32::MAX - low) + 1;
                    let end = rest.len().min((blocks * 64) as usize);
                    let (part, more) = rest.split_at_mut(end);
                    nonce[..4].copy_from_slice(&((self.counter >> 32) as u32).to_le_bytes());
                    chacha20_xor(key, low, nonce, part);
                    self.counter += end.div_ceil(64) as u128;
                    rest = more;
                }
            }
            _ => {
                let size = self.last.len();
                for block in data.chunks_mut(size) {
                    let mut key = self.counter.to_be_bytes();
                    let key = &mut key[16 - size..];
                    self.core.blocks(true, key);
                    exclusive(block, key);
                    self.counter = self.counter.wrapping_add(1);
                }
            }
        }
    }
    /// Encrypt with feedback of whole blocks of AES. What each block is encrypted with is a block of
    /// the same text in CBC mode, whose vector is the first of them. That has instructions of its
    /// own.
    fn fed(&mut self, data: &mut [u8]) {
        let Core::Aes(own) = &self.core else { return };
        let mut key = [0; 16];
        key.copy_from_slice(&self.last);
        own.encrypt_block(&mut key);
        let mut keys = [[0; 16]; 64];
        for part in data.chunks_mut(1024) {
            let (blocks, rest) = part.as_chunks_mut::<16>();
            let keys = &mut keys[..blocks.len()];
            keys.copy_from_slice(blocks);
            let first = key;
            own.chain(&mut key, keys);
            for (block, key) in blocks.iter_mut().zip([first].iter().chain(&*keys)) {
                exclusive(block, key);
            }
            if let Some(end) = blocks.last() {
                self.last.copy_from_slice(end);
            }
            exclusive(rest, &key);
        }
        bu_sys::wipe(&mut key);
        bu_sys::wipe(&mut keys);
    }
    /// Decrypt with feedback of whole blocks of 16 bytes, many at once.
    fn unfed(&mut self, data: &mut [u8]) {
        let mut keys = [0; 1024 + 16];
        for part in data.chunks_mut(1024) {
            let end = 16 + part.len();
            keys[..16].copy_from_slice(&self.last);
            keys[16..end].copy_from_slice(part);
            self.last.copy_from_slice(&keys[end - 16..end]);
            self.core.blocks(true, &mut keys[..part.len().div_ceil(16) * 16]);
            exclusive(part, &keys);
        }
    }
    /// Feedback of one byte.
    fn eighths(&mut self, data: &mut [u8]) {
        let size = self.last.len();
        for byte in data {
            let mut key = self.last.clone();
            self.core.blocks(true, &mut key);
            let taken = *byte;
            *byte ^= key[0];
            self.last.copy_within(1.., 0);
            self.last[size - 1] = if self.encrypt { *byte } else { taken };
        }
    }
    /// Feedback of one bit, the highest one of a byte first.
    fn bits(&mut self, data: &mut [u8]) {
        for byte in data {
            let taken = *byte;
            *byte = 0;
            for at in (0..8).rev() {
                let mut key = self.last.clone();
                self.core.blocks(true, &mut key);
                let bit = (taken >> at & 1) ^ (key[0] >> 7);
                *byte |= bit << at;
                let mut carry = if self.encrypt { bit } else { taken >> at & 1 };
                for own in self.last.iter_mut().rev() {
                    (*own, carry) = (*own << 1 | carry, *own >> 7);
                }
            }
        }
    }
}

/// The vectors of SP 800-38A appendix F for AES-128, the last block of each cut where the mode
/// lets a text end anywhere.
#[test]
fn modes_of_aes() {
    use super::bytes;
    let key = bytes("2b7e151628aed2a6abf7158809cf4f3c");
    let iv = bytes("000102030405060708090a0b0c0d0e0f");
    let text = bytes(concat!(
        "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51",
        "30c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710"
    ));
    let start = bytes("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff");
    for (mode, iv, want) in [
        (
            Mode::Ecb,
            &iv[..0],
            "3ad77bb40d7a3660a89ecaf32466ef97f5d3d58503b9699de785895a96fdbaaf",
        ),
        (
            Mode::Cbc,
            &iv,
            "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2",
        ),
        (
            Mode::Cfb(128),
            &iv,
            "3b3fd92eb72dad20333449f8e83cfb4ac8a64537a0b3a93fcde3cdad9f1ce58b",
        ),
        (Mode::Cfb(8), &iv, "3b79424c9c0dd436bace9e0ed4586a4f32b9"),
        (Mode::Cfb(1), &iv, "68b3"),
        (
            Mode::Ofb,
            &iv,
            "3b3fd92eb72dad20333449f8e83cfb4a7789508d16918f03f53c52dac54ed825",
        ),
        (
            Mode::Ctr,
            &start,
            "874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdff",
        ),
    ] {
        let suite = Suite::Blocks(Block::Aes(16), mode);
        let want = bytes(want);
        let mut own = text.clone();
        Run::new(suite, &key, iv, true).unwrap().run(&mut own);
        assert_eq!(own[..want.len()], want, "{mode:?}");
        Run::new(suite, &key, iv, false).unwrap().run(&mut own);
        assert_eq!(own, text, "{mode:?}");
        if suite.block() == 1 {
            let mut own = text[..37].to_vec();
            Run::new(suite, &key, iv, true).unwrap().run(&mut own);
            Run::new(suite, &key, iv, false).unwrap().run(&mut own);
            assert_eq!(own, text[..37], "{mode:?}");
        }
    }
}
/// The counter of ChaCha20 goes on where its first four bytes are used up.
#[test]
fn counter_of_chacha20_carries() {
    let key = [7; 32];
    let stream = |count: u64, size: usize| {
        let iv = [count.to_le_bytes(), [9; 8]].concat();
        let mut own = vec![0; size];
        Run::new(Suite::ChaCha20, &key, &iv, true).unwrap().run(&mut own);
        own
    };
    let end = u64::from(u32::MAX);
    let whole = stream(end - 1, 640);
    for at in 0..10 {
        let single = stream(end - 1 + at, 64);
        assert_eq!(whole[64 * at as usize..][..64], single, "{at}");
        assert!(at == 0 || single != whole[..64]);
    }
    assert_ne!(stream(0, 64), stream(end + 1, 64));
}
/// The other ciphers read what they wrote, in one piece or in several.
#[test]
fn pieces_of_any_cipher() {
    let text: Vec<u8> = (0..5000u32).map(|n| (n * 7 >> 3) as u8).collect();
    let modes = [
        Mode::Ecb,
        Mode::Cbc,
        Mode::Cfb(128),
        Mode::Cfb(8),
        Mode::Ofb,
        Mode::Ctr,
    ];
    let blocks = [
        Block::Aes(32),
        Block::Camellia(24),
        Block::Des3(24),
        Block::Des3(16),
        Block::Cast5,
    ];
    let all = blocks
        .iter()
        .flat_map(|own| modes.map(|mode| Suite::Blocks(*own, mode)));
    for suite in all.chain([Suite::ChaCha20]) {
        let (key, iv) = (&text[..suite.key()], &text[100..100 + suite.iv()]);
        let run = |encrypt, piece: usize, own: &mut [u8]| {
            let mut run = Run::new(suite, key, iv, encrypt).unwrap();
            own.chunks_mut(piece).for_each(|part| run.run(part));
        };
        let size = text.len() / suite.block() * suite.block();
        let (mut own, mut other) = (text[..size].to_vec(), text[..size].to_vec());
        run(true, usize::MAX, &mut own);
        run(true, 1088, &mut other);
        assert!(own == other && own != text[..size], "{suite:?}");
        run(false, 64, &mut own);
        assert!(own == text[..size], "{suite:?}");
    }
}
