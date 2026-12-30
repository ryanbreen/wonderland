//! Authenticated encryption in OCB mode (RFC 7253) with a nonce of up to 15 bytes and a tag of 16,
//! over any cipher with blocks of 16 bytes. No nonce may be there twice with one key.
use super::{aes::Aes, camellia::Camellia, ct_eq};
use std::{num::NonZero, thread};

type Block = [u8; 16];
/// How many blocks go through the cipher at once.
const MANY: usize = 32;
/// The fewest blocks for which a thread is worth its while.
const PART: usize = 1 << 13;

/// A cipher that this mode can use.
pub enum Core {
    Aes(Aes),
    Camellia(Box<Camellia>),
}
impl Core {
    fn encrypt(&self, blocks: &mut [Block]) {
        match self {
            Self::Aes(own) => own.encrypt_blocks(blocks),
            Self::Camellia(own) => blocks.iter_mut().for_each(|one| own.encrypt_block(one)),
        }
    }
    fn decrypt(&self, blocks: &mut [Block]) {
        match self {
            Self::Aes(own) => own.decrypt_blocks(blocks),
            Self::Camellia(own) => own.decrypt_blocks(blocks),
        }
    }
}
pub struct Ocb {
    core: Core,
    /// For what is less than a block, for the tag, and for each count of zeros at the end of the
    /// number of a block.
    rest: u128,
    tag: u128,
    steps: [u128; 40],
}
impl Drop for Ocb {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.steps);
        bu_sys::wipe(std::slice::from_mut(&mut self.rest));
        bu_sys::wipe(std::slice::from_mut(&mut self.tag));
    }
}
/// Twice a number in the field of 2^128 elements (section 2).
fn double(own: u128) -> u128 {
    own << 1 ^ (own >> 127) * 0x87
}
/// Less than a block, with a one behind it.
fn padded(rest: &[u8]) -> u128 {
    let mut own = [0; 16];
    own[..rest.len()].copy_from_slice(rest);
    own[rest.len()] = 128;
    u128::from_be_bytes(own)
}
impl Ocb {
    pub fn new(core: Core) -> Self {
        let mut own = [[0; 16]];
        core.encrypt(&mut own);
        let rest = u128::from_be_bytes(own[0]);
        let tag = double(rest);
        let mut step = tag;
        let steps = std::array::from_fn(|_| {
            step = double(step);
            step
        });
        Self {
            core,
            rest,
            tag,
            steps,
        }
    }
    fn one(&self, own: u128) -> u128 {
        let mut own = [own.to_be_bytes()];
        self.core.encrypt(&mut own);
        u128::from_be_bytes(own[0])
    }
    /// The offset in front of the first block (section 4.2).
    fn start(&self, nonce: &[u8]) -> u128 {
        let mut own = [0; 16];
        own[16 - nonce.len()..].copy_from_slice(nonce);
        own[15 - nonce.len()] = 1;
        let own = u128::from_be_bytes(own);
        let top = self.one(own & !63);
        let more = (top >> 64) as u64 ^ (top >> 56) as u64;
        match (own & 63) as u32 {
            0 => top,
            bottom => top << bottom | u128::from(more) >> (64 - bottom),
        }
    }
    /// Section 4.1.
    fn hash(&self, about: &[u8]) -> u128 {
        let (blocks, rest) = about.as_chunks::<16>();
        let (mut sum, mut offset) = (0, 0);
        for (n, block) in (1u64..).zip(blocks) {
            offset ^= self.steps[n.trailing_zeros() as usize];
            sum ^= self.one(u128::from_be_bytes(*block) ^ offset);
        }
        if !rest.is_empty() {
            sum ^= self.one(padded(rest) ^ offset ^ self.rest);
        }
        sum
    }
    /// The data in place, and its tag.
    fn run(&self, nonce: &[u8], about: &[u8], data: &mut [u8], seals: bool) -> Block {
        let start = self.start(nonce);
        let (blocks, rest) = data.as_chunks_mut::<16>();
        let count = blocks.len() as u64;
        let threads = match blocks.len() < 2 * PART {
            true => 1,
            false => thread::available_parallelism().map_or(1, NonZero::get),
        };
        let mut sum = match threads {
            1 => self.blocks(start, 0, blocks, seals),
            _ => thread::scope(|scope| {
                let size = blocks.len().div_ceil(threads.min(4)).max(PART);
                let all = blocks.chunks_mut(size).enumerate().map(|(at, own)| {
                    let before = (at * size) as u64;
                    scope.spawn(move || self.blocks(start, before, own, seals))
                });
                let all: Vec<_> = all.collect();
                // Without all of them the tag is not the one of the data.
                all.into_iter()
                    .fold(0, |sum, own| sum ^ own.join().unwrap_or(1))
            }),
        };
        let mut offset = self.offset(start, count);
        if !rest.is_empty() {
            offset ^= self.rest;
            let pad = self.one(offset).to_be_bytes();
            if seals {
                sum ^= padded(rest);
            }
            rest.iter_mut().zip(pad).for_each(|(own, pad)| *own ^= pad);
            if !seals {
                sum ^= padded(rest);
            }
        }
        (self.one(sum ^ offset ^ self.tag) ^ self.hash(about)).to_be_bytes()
    }
    /// The offset of block `n`: each step is in it as often as a number up to `n` ends in so many
    /// zeros, and twice is not at all.
    fn offset(&self, start: u128, n: u64) -> u128 {
        let odd = n ^ n >> 1;
        let steps = self.steps.iter().enumerate();
        let own = steps.filter(|(at, _)| odd >> at & 1 == 1);
        own.fold(start, |sum, (_, step)| sum ^ step)
    }
    /// The whole blocks behind the first `n` of them, and the sum of their texts.
    fn blocks(&self, start: u128, mut n: u64, blocks: &mut [Block], seals: bool) -> u128 {
        let (mut offset, mut sum) = (self.offset(start, n), 0u128);
        let mut offsets = [0u128; MANY];
        for part in blocks.chunks_mut(MANY) {
            for (block, own) in part.iter_mut().zip(&mut offsets) {
                n += 1;
                offset ^= self.steps[n.trailing_zeros() as usize];
                *own = offset;
                let text = u128::from_be_bytes(*block);
                if seals {
                    sum ^= text;
                }
                *block = (text ^ offset).to_be_bytes();
            }
            match seals {
                true => self.core.encrypt(part),
                false => self.core.decrypt(part),
            }
            for (block, own) in part.iter_mut().zip(&offsets) {
                let text = u128::from_be_bytes(*block) ^ own;
                if !seals {
                    sum ^= text;
                }
                *block = text.to_be_bytes();
            }
        }
        sum
    }
    /// Encrypt in place, and give the tag.
    pub fn seal(&self, nonce: &[u8], about: &[u8], data: &mut [u8]) -> Block {
        self.run(nonce, about, data, true)
    }
    /// Decrypt in place. Without a tag that fits, nothing of the data is left.
    pub fn open(&self, nonce: &[u8], about: &[u8], data: &mut [u8], tag: &[u8]) -> bool {
        let fits = ct_eq(&self.run(nonce, about, data, false), tag);
        if !fits {
            data.fill(0);
        }
        fits
    }
}

/// RFC 7253 appendix A.
#[test]
fn published_vectors() {
    let bytes = super::bytes;
    let own = Ocb::new(Core::Aes(Aes::new(&bytes(
        "000102030405060708090a0b0c0d0e0f",
    ))));
    let text: Vec<u8> = (0..40).collect();
    for (nonce, about, size, want) in [
        (0x00, 0, 0, "785407bfffc8ad9edcc5520ac9111ee6"),
        (
            0x01,
            8,
            8,
            "6820b3657b6f615a5725bda0d3b4eb3a257c9af1f8f03009",
        ),
        (0x02, 8, 0, "81017f8203f081277152fade694a0a00"),
        (
            0x03,
            0,
            8,
            "45dd69f8f5aae72414054cd1f35d82760b2cd00d2f99bfa9",
        ),
        (
            0x07,
            24,
            24,
            "1ca2207308c87c010756104d8840ce1952f09673a448a122c92c62241051f57356d7f3c90bb0e07f",
        ),
        (
            0x0d,
            40,
            40,
            concat!(
                "d5ca91748410c1751ff8a2f618255b68a0a12e093ff454606e59f9c1d0ddc54b",
                "65e8628e568bad7aed07ba06a4a69483a7035490c5769e60"
            ),
        ),
    ] {
        let mut whole = bytes("bbaa99887766554433221100");
        whole[11] = nonce;
        let (about, mut data) = (&text[..about], text[..size].to_vec());
        let tag = own.seal(&whole, about, &mut data);
        assert_eq!([&data[..], &tag].concat(), bytes(want));
        assert!(own.open(&whole, about, &mut data, &tag) && data == text[..size]);
        assert!(!own.open(&whole, &text[..3], &mut data, &tag));
    }
    // The wider test there.
    for (size, want) in [
        (16, "67e944d23256c5e0b6c61fa22fdf1ea2"),
        (24, "f673f2c3e7174aae7bae986ca9f29e17"),
        (32, "d90eb8e9c977c88b79dd793d7ffa161c"),
    ] {
        let mut key = vec![0; size];
        key[size - 1] = 128;
        let own = Ocb::new(Core::Aes(Aes::new(&key)));
        let mut all = Vec::new();
        let nonce = |n: u32| [&[0; 8][..], &n.to_be_bytes()].concat();
        for i in 0..128 {
            let zeros = vec![0; i];
            for (n, about, text) in [(1, true, true), (2, false, true), (3, true, false)] {
                let mut data = if text { zeros.clone() } else { Vec::new() };
                let about = if about { &zeros[..] } else { &[] };
                let tag = own.seal(&nonce(3 * i as u32 + n), about, &mut data);
                all.extend(data);
                all.extend(tag);
            }
        }
        assert_eq!(own.seal(&nonce(385), &all, &mut [])[..], bytes(want));
    }
}
