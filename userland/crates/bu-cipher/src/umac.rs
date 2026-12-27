//! UMAC, the message authentication code of RFC 4418, with tags of 8 and 16 bytes. The names of
//! the layers are the RFC's.
use super::aes::Aes;

/// The bytes of a message that the first layer turns into eight.
const CHUNK: usize = 1024;
/// The most bytes of a message here. RFC 4418 has another polynomial for the ones above it.
const MOST: usize = 1 << 24;
/// The primes 2^64 - 59 and 2^36 - 5.
const P64: u64 = u64::MAX - 58;
const P36: u64 = (1 << 36) - 5;

pub struct Umac {
    /// How many times the message is hashed: once for each 4 bytes of the tag.
    times: usize,
    pad: Aes,
    first: Vec<u32>,
    second: Vec<u64>,
    third: Vec<u64>,
    last: Vec<u32>,
}
impl Drop for Umac {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.first);
        bu_sys::wipe(&mut self.second);
        bu_sys::wipe(&mut self.third);
        bu_sys::wipe(&mut self.last);
    }
}
impl Umac {
    /// `size` is that of a tag: 8 or 16.
    pub fn new(key: &[u8; 16], size: usize) -> Self {
        let (times, aes) = (size / 4, Aes::new(key));
        // Section 3.2.1: more keys from the one.
        let bytes = |index: u64, count: usize| {
            let mut out = Vec::with_capacity(count.next_multiple_of(16));
            for i in 1..=count.div_ceil(16) as u64 {
                let mut block = [0; 16];
                block[..8].copy_from_slice(&index.to_be_bytes());
                block[8..].copy_from_slice(&i.to_be_bytes());
                aes.encrypt_block(&mut block);
                out.extend(block);
            }
            out.truncate(count);
            out
        };
        let words = |index, count| {
            let mut from = bytes(index, count);
            let out: Vec<u32> = from
                .as_chunks()
                .0
                .iter()
                .map(|x| u32::from_be_bytes(*x))
                .collect();
            bu_sys::wipe(&mut from);
            out
        };
        let longs = |index, count| {
            let mut from = bytes(index, count);
            let out: Vec<u64> = from
                .as_chunks()
                .0
                .iter()
                .map(|x| u64::from_be_bytes(*x))
                .collect();
            bu_sys::wipe(&mut from);
            out
        };
        let mut pad = bytes(0, 16);
        let out = Self {
            times,
            pad: Aes::new(&pad),
            first: words(1, CHUNK + 16 * (times - 1)),
            second: longs(2, 24 * times),
            third: longs(3, 64 * times).into_iter().map(|x| x % P36).collect(),
            last: words(4, 4 * times),
        };
        bu_sys::wipe(&mut pad);
        out
    }
    /// The tag of a message, which has to have a nonce of its own.
    pub fn tag(&self, nonce: u64, message: &[u8]) -> Vec<u8> {
        assert!(message.len() <= MOST);
        let size = 4 * self.times;
        // Section 3.3: two tags of 8 bytes share a block of the cipher.
        let half = if size == 8 { nonce & 1 } else { 0 };
        let mut pad = [0; 16];
        pad[..8].copy_from_slice(&(nonce ^ half).to_be_bytes());
        self.pad.encrypt_block(&mut pad);
        let pad = pad[half as usize * 8..].as_chunks().0;
        let one = |(i, pad): (usize, &[u8; 4])| (self.hash(i, message) ^ u32::from_be_bytes(*pad));
        let all = pad.iter().take(self.times).enumerate();
        all.map(one).flat_map(u32::to_be_bytes).collect()
    }
    fn hash(&self, time: usize, message: &[u8]) -> u32 {
        let first = &self.first[4 * time..];
        let short = match message.len() {
            ..=CHUNK => reduce(first, message),
            _ => {
                let key = self.second[3 * time] & 0x01ff_ffff_01ff_ffff;
                message
                    .chunks(CHUNK)
                    .fold(1, |sum, x| poly(key, sum, reduce(first, x)))
            }
        };
        // Section 5.4. The other 8 of its 16 bytes are zeros.
        let keys = &self.third[8 * time + 4..][..4];
        let part = |(i, key): (usize, &u64)| (short >> (48 - 16 * i) & 0xffff) * key;
        let sum: u64 = keys.iter().enumerate().map(part).sum();
        (sum % P36) as u32 ^ self.last[time]
    }
}
/// Section 5.2: NH of a chunk, and its length in bits.
fn reduce(key: &[u32], chunk: &[u8]) -> u64 {
    let block = |key: &[u32], block: &[u8; 32]| {
        let words = block.as_chunks::<4>().0;
        let word = |i: usize| u64::from(u32::from_le_bytes(words[i]).wrapping_add(key[i]));
        (0..4).fold(0u64, |sum, i| {
            sum.wrapping_add(word(i).wrapping_mul(word(i + 4)))
        })
    };
    let (blocks, rest) = chunk.as_chunks::<32>();
    let mut sum = 8 * chunk.len() as u64;
    for (key, one) in key.chunks_exact(8).zip(blocks) {
        sum = sum.wrapping_add(block(key, one));
    }
    if !rest.is_empty() {
        let mut last = [0; 32];
        last[..rest.len()].copy_from_slice(rest);
        sum = sum.wrapping_add(block(&key[8 * blocks.len()..], &last));
    } else if chunk.is_empty() {
        sum = block(key, &[0; 32]);
    }
    sum
}
/// Section 5.3: one step of the polynomial. A word that the prime cannot hold takes two.
fn poly(key: u64, sum: u64, word: u64) -> u64 {
    let step = |sum: u64, word: u64| {
        ((u128::from(sum) * u128::from(key) + u128::from(word)) % u128::from(P64)) as u64
    };
    match word >= u64::MAX - u64::from(u32::MAX) {
        true => step(step(sum, P64 - 1), word - 59),
        false => step(sum, word),
    }
}

/// The appendix of RFC 4418, and its errata. Its tags of 12 bytes start those of 16.
#[test]
fn the_tags_of_the_rfc() {
    let nonce = u64::from_be_bytes(*b"bcdefghi");
    let a = |count: usize| vec![b'a'; count];
    let hex = |bytes: &[u8]| bytes.iter().map(|x| format!("{x:02X}")).collect::<String>();
    for (message, eight, twelve) in [
        (a(0), "6E155FAD26900BE1", "32FEDB100C79AD58F07FF764"),
        (a(3), "44B5CB542F220104", "185E4FE905CBA7BD85E4C2DC"),
        (a(1 << 10), "26BF2F5D60118BD9", "7A54ABE04AF82D60FB298C3C"),
        (a(1 << 15), "27F8EF643B0D118D", "7B136BD911E4B734286EF2BE"),
        (a(1 << 20), "A4477E87E9F55853", "F8ACFA3AC31CFEEA047F7B11"),
        (
            b"abc".to_vec(),
            "D4D7B9F6BD4FBFCF",
            "883C3D4B97A61976FFCF2323",
        ),
        (
            b"abc".repeat(500),
            "D4CF26DDEFD5C01A",
            "8824A260C53C66A36C9260A6",
        ),
    ] {
        let of = |size| Umac::new(b"abcdefghijklmnop", size).tag(nonce, &message);
        assert_eq!(hex(&of(8)), eight);
        assert_eq!(hex(&of(16)[..12]), twelve);
    }
}
