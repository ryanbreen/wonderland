//! AES in a mode that needs no number used once (RFC 5297): what comes out gives away only
//! whether the same data was sealed before. It builds on CMAC (RFC 4493), which is here too.
use super::{aes::Aes, ct_eq};

/// The bytes that a sealed text has more than its plain text, which it begins with.
pub const TAG: usize = 16;

/// The keyed hash of RFC 4493.
pub struct Cmac {
    aes: Aes,
    /// The keys for a last block that is whole, and for one that is not.
    last: [[u8; 16]; 2],
}
impl Cmac {
    pub fn new(key: &[u8]) -> Self {
        let aes = Aes::new(key);
        let mut zero = [0; 16];
        aes.encrypt_block(&mut zero);
        let whole = double(zero);
        let last = [whole, double(whole)];
        Self { aes, last }
    }
    pub fn hash(&self, text: &[u8]) -> [u8; 16] {
        self.hash_with(text, &[0; 16])
    }
    /// The hash of a text whose last 16 bytes, if it has as many, are combined with `end`.
    fn hash_with(&self, text: &[u8], end: &[u8; 16]) -> [u8; 16] {
        let from = text.len().wrapping_sub(16);
        let mut state = [0; 16];
        let blocks = text.len().div_ceil(16).max(1);
        for index in 0..blocks {
            let at = index * 16;
            let part = &text[at..text.len().min(at + 16)];
            for (place, byte) in part.iter().enumerate() {
                state[place] ^= byte;
                if let Some(own) = (at + place).checked_sub(from).filter(|_| text.len() >= 16) {
                    state[place] ^= end[own];
                }
            }
            if index + 1 == blocks {
                let whole = part.len() == 16;
                if !whole {
                    state[part.len()] ^= 0x80;
                }
                mix(&mut state, &self.last[usize::from(!whole)]);
            }
            self.aes.encrypt_block(&mut state);
        }
        state
    }
}
fn mix(to: &mut [u8; 16], from: &[u8; 16]) {
    to.iter_mut().zip(from).for_each(|(to, from)| *to ^= from);
}
/// Twice a number of the field of 2^128 elements.
fn double(block: [u8; 16]) -> [u8; 16] {
    let value = u128::from_be_bytes(block);
    ((value << 1) ^ ((value >> 127) * 0x87)).to_be_bytes()
}

pub struct Siv {
    mac: Cmac,
    aes: Aes,
}
impl Siv {
    /// A key of 32, 48, or 64 bytes.
    pub fn new(key: &[u8]) -> Self {
        let (mac, aes) = key.split_at(key.len() / 2);
        Self {
            mac: Cmac::new(mac),
            aes: Aes::new(aes),
        }
    }
    /// The tag, and the encrypted text. The parts of `aad` are kept apart, and a nonce is the last
    /// of them (section 3).
    pub fn seal(&self, aad: &[&[u8]], text: &[u8]) -> Vec<u8> {
        let tag = self.tag(aad, text);
        let mut out = tag.to_vec();
        out.extend(text);
        self.count(tag, &mut out[TAG..]);
        out
    }
    /// The text, if nobody changed it or its parts of `aad`.
    pub fn open(&self, aad: &[&[u8]], sealed: &[u8]) -> Option<Vec<u8>> {
        let (tag, text) = sealed.split_first_chunk()?;
        let mut out = text.to_vec();
        self.count(*tag, &mut out);
        ct_eq(&self.tag(aad, &out), tag).then_some(out)
    }
    /// Section 2.4.
    fn tag(&self, aad: &[&[u8]], text: &[u8]) -> [u8; 16] {
        let mut state = self.mac.hash(&[0; 16]);
        for part in aad {
            state = double(state);
            mix(&mut state, &self.mac.hash(part));
        }
        if text.len() >= 16 {
            return self.mac.hash_with(text, &state);
        }
        state = double(state);
        let mut last = [0; 16];
        last[..text.len()].copy_from_slice(text);
        last[text.len()] = 0x80;
        mix(&mut state, &last);
        self.mac.hash(&state)
    }
    /// Counter mode, in which two bits of the first counter are always 0 (section 2.5).
    fn count(&self, tag: [u8; 16], text: &mut [u8]) {
        let mut counter = u128::from_be_bytes(tag) & !(1 << 63 | 1 << 31);
        self.aes.count(&mut counter, text);
    }
}

/// The examples of RFC 5297, appendix A.
#[test]
fn siv_of_rfc_5297() {
    let bytes = crate::bytes;
    let aes = Siv::new(&bytes(
        "fffefdfcfbfaf9f8f7f6f5f4f3f2f1f0f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
    ));
    let aad = bytes("101112131415161718191a1b1c1d1e1f2021222324252627");
    let text = bytes("112233445566778899aabbccddee");
    let sealed = aes.seal(&[&aad], &text);
    let want = "85632d07c6e8f37f950acd320a2ecc9340c02b9690c4dc04daef7f6afe5c";
    assert_eq!(sealed, bytes(want));
    assert_eq!(aes.open(&[&aad], &sealed), Some(text));

    let aes = Siv::new(&bytes(
        "7f7e7d7c7b7a79787776757473727170404142434445464748494a4b4c4d4e4f",
    ));
    let first = bytes(concat!(
        "00112233445566778899aabbccddeeffdeaddadadeaddadaffeeddccbbaa9988",
        "7766554433221100",
    ));
    let second = bytes("102030405060708090a0");
    let nonce = bytes("09f911029d74e35bd84156c5635688c0");
    let text = b"this is some plaintext to encrypt using SIV-AES";
    let aad: [&[u8]; 3] = [&first, &second, &nonce];
    let want = concat!(
        "7bdb6e3b432667eb06f4d14bff2fbd0fcb900f2fddbe404326601965c889bf17",
        "dba77ceb094fa663b7a3f748ba8af829ea64ad544a272e9c485b62a3fd5c0d",
    );
    assert_eq!(aes.seal(&aad, text), bytes(want));
    // Of any size, it opens again, and not with one bit changed anywhere.
    for (key, size) in [(32, 0), (48, 1), (64, 15), (32, 16), (48, 17), (64, 1000)] {
        let aes = Siv::new(&vec![7; key]);
        let text = vec![5; size];
        let sealed = aes.seal(&[b"a", b""], &text);
        assert_eq!(aes.open(&[b"a", b""], &sealed), Some(text));
        assert_eq!(aes.open(&[b"a"], &sealed), None);
        for at in 0..sealed.len() {
            let mut other = sealed.clone();
            other[at] ^= 1;
            assert_eq!(aes.open(&[b"a", b""], &other), None);
        }
    }
    assert_eq!(aes.open(&[], &[0; 15]), None);
}
/// The examples of RFC 4493, section 4.
#[test]
fn cmac_of_rfc_4493() {
    let bytes = crate::bytes;
    let mac = Cmac::new(&bytes("2b7e151628aed2a6abf7158809cf4f3c"));
    let text = bytes(concat!(
        "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51",
        "30c81c46a35ce411",
    ));
    for (size, want) in [
        (0, "bb1d6929e95937287fa37d129b756746"),
        (16, "070a16b46b4d4144f79bdd9dd04a287c"),
        (40, "dfa66747de9ae63030ca32611497c827"),
    ] {
        assert_eq!(mac.hash(&text[..size]).to_vec(), bytes(want));
    }
}
