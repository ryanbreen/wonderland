//! AES in counter mode with CBC-MAC (RFC 3610 and SP 800-38C), with nonces of 96
//! bits and tags of 16 bytes, or of 8, which are easier to forge, as TLS has it (RFC 6655).
use super::{aes::Aes, ct_eq};

pub struct Ccm {
    aes: Aes,
    /// The bytes of a tag.
    size: usize,
}
impl Ccm {
    pub fn new(aes: Aes, size: usize) -> Self {
        Self { aes, size }
    }
    /// The bytes of a tag.
    pub fn size(&self) -> usize {
        self.size
    }
    /// Encrypt one block, as QUIC does to hide a header.
    pub fn block(&self, block: &mut [u8; 16]) {
        self.aes.encrypt_block(block);
    }
    /// Encrypt less than 16 MiB of data. The result begins with the tag of that, and of the
    /// less than 65280 bytes that go with it.
    pub fn seal(&self, nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> [u8; 16] {
        let tag = self.tag(nonce, aad, data);
        self.xor(nonce, data);
        tag
    }
    /// Decrypt data that has this tag. If it has another one, nothing of it is left.
    pub fn open(&self, nonce: &[u8; 12], aad: &[u8], data: &mut [u8], tag: &[u8]) -> bool {
        self.xor(nonce, data);
        let good = ct_eq(&self.tag(nonce, aad, data)[..self.size], tag);
        if !good {
            data.fill(0);
        }
        good
    }
    /// Encrypt or decrypt, which are the same (RFC 3610 section 2.3).
    fn xor(&self, nonce: &[u8; 12], data: &mut [u8]) {
        // The first block of the stream is for the tag.
        for (at, chunk) in data.chunks_mut(256).enumerate() {
            let mut blocks = [[0; 16]; 16];
            for (own, block) in blocks.iter_mut().enumerate() {
                *block = counter(nonce, 16 * at + own + 1);
            }
            let count = chunk.len().div_ceil(16);
            self.aes.encrypt_blocks(&mut blocks[..count]);
            for (byte, key) in chunk.iter_mut().zip(blocks.as_flattened()) {
                *byte ^= key;
            }
        }
    }
    /// The first `size` bytes of the tag are the tag of that size, which it covers too
    /// (section 2.2).
    fn tag(&self, nonce: &[u8; 12], aad: &[u8], data: &[u8]) -> [u8; 16] {
        assert!(aad.len() < 0xff00 && data.len() < 1 << 24);
        let mut state = counter(nonce, data.len());
        state[0] |= (self.size as u8 - 2) / 2 << 3 | u8::from(!aad.is_empty()) << 6;
        self.aes.encrypt_block(&mut state);
        let mut head = Vec::new();
        if !aad.is_empty() {
            head.extend((aad.len() as u16).to_be_bytes());
            head.extend(aad);
        }
        for block in head.chunks(16).chain(data.chunks(16)) {
            for (byte, own) in state.iter_mut().zip(block) {
                *byte ^= own;
            }
            self.aes.encrypt_block(&mut state);
        }
        let mut first = counter(nonce, 0);
        self.aes.encrypt_block(&mut first);
        std::array::from_fn(|i| state[i] ^ first[i])
    }
}
/// A block with the nonce and a number of three bytes.
fn counter(nonce: &[u8; 12], number: usize) -> [u8; 16] {
    let mut block = [0; 16];
    block[0] = 2;
    block[1..13].copy_from_slice(nonce);
    block[13..].copy_from_slice(&(number as u32).to_be_bytes()[1..]);
    block
}

/// Example 3 of SP 800-38C, whose tag has 8 bytes.
#[test]
fn published_vector() {
    let key: Vec<u8> = (0x40..0x50).collect();
    let nonce = std::array::from_fn(|i| 0x10 + i as u8);
    let aad: Vec<u8> = (0..20).collect();
    let plain: Vec<u8> = (0x20..0x38).collect();
    for aes in [Aes::new(&key), Aes::plain(&key)] {
        let mut ccm = Ccm::new(aes, 8);
        let mut data = plain.clone();
        let tag = ccm.seal(&nonce, &aad, &mut data);
        let want = "e3b201a9f5b71a7a9b1ceaeccd97e70b6176aad9a4428aa5";
        assert_eq!(data, crate::bytes(want));
        assert_eq!(&tag[..8], crate::bytes("484392fbc1b09951"));
        assert!(ccm.open(&nonce, &aad, &mut data, &tag[..8]) && data == plain);
        ccm.size = 16;
        for size in [0, 1, 16, 255, 256, 257, 1000] {
            let mut data = vec![7; size];
            let mut tag = ccm.seal(&nonce, &aad, &mut data);
            let mut other = data.clone();
            assert!(ccm.open(&nonce, &aad, &mut data, &tag));
            assert_eq!(data, vec![7; size]);
            tag[15] ^= 1;
            assert!(!ccm.open(&nonce, &aad, &mut other, &tag));
            assert_eq!(other, vec![0; size]);
        }
    }
}
