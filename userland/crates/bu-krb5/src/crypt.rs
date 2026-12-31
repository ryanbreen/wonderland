//! Encryption and checksums with AES: the frame of RFC 3961 with the ciphers of RFC
//! 3962, and those of RFC 8009. RC4 and DES are left out on purpose, as both are
//! broken.
use bu_cipher::{aes::Aes, locked::Hash, random};
use bu_mac::{hmac, same};

/// The size of a block, and of the random bytes ahead of a text.
const BLOCK: usize = 16;

/// The kinds of encryption, by their numbers in the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Aes128Sha1 = 17,
    Aes256Sha1 = 18,
    Aes128Sha2 = 19,
    Aes256Sha2 = 20,
}
impl Kind {
    /// All of them, in the order that MIT's documentation gives for a client.
    pub const ALL: [Self; 4] = [
        Self::Aes256Sha1,
        Self::Aes128Sha1,
        Self::Aes256Sha2,
        Self::Aes128Sha2,
    ];
    pub fn of(number: u32) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.number() == number)
    }
    pub fn number(self) -> u32 {
        self as u32
    }
    /// How many bytes a key has.
    pub fn size(self) -> usize {
        match self {
            Self::Aes128Sha1 | Self::Aes128Sha2 => 16,
            Self::Aes256Sha1 | Self::Aes256Sha2 => 32,
        }
    }
    /// The number of the checksum that goes with it (RFC 3962 section 7, and RFC 8009
    /// section 8).
    pub fn sum(self) -> u32 {
        match self {
            Self::Aes128Sha1 => 15,
            Self::Aes256Sha1 => 16,
            Self::Aes128Sha2 => 19,
            Self::Aes256Sha2 => 20,
        }
    }
    /// How many bytes of a checksum go out.
    fn tail(self) -> usize {
        match self {
            Self::Aes128Sha1 | Self::Aes256Sha1 => 12,
            Self::Aes128Sha2 => 16,
            Self::Aes256Sha2 => 24,
        }
    }
    fn hash(self) -> &'static str {
        match self {
            Self::Aes128Sha1 | Self::Aes256Sha1 => "sha1",
            Self::Aes128Sha2 => "sha256",
            Self::Aes256Sha2 => "sha384",
        }
    }
    /// Whether it is one of RFC 8009, which hashes what it encrypted.
    fn later(self) -> bool {
        matches!(self, Self::Aes128Sha2 | Self::Aes256Sha2)
    }
}

/// The last byte of the constant from which a key for one purpose comes (RFC 3961
/// section 5.3).
const CHECKS: u8 = 0x99;
const HIDES: u8 = 0xaa;
const PROVES: u8 = 0x55;

#[derive(Clone, PartialEq, Eq)]
pub struct Key {
    kind: Kind,
    bytes: Vec<u8>,
}
impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Key({:?})", self.kind)
    }
}
impl Key {
    /// A key, if it is of a kind that is here, and as long as those are.
    pub fn new(kind: u32, bytes: &[u8]) -> Option<Self> {
        let kind = Kind::of(kind).filter(|kind| kind.size() == bytes.len())?;
        Some(Self {
            kind,
            bytes: bytes.to_vec(),
        })
    }
    /// The key that comes from a password (RFC 3962 section 4, and RFC 8009 section 4). `more`
    /// has the number of rounds, if it is not the usual one.
    pub fn stretched(kind: Kind, password: &[u8], salt: &[u8], more: &[u8]) -> Option<Self> {
        /// What a realm can ask for before it is taken for an attack.
        const MOST: u32 = 1 << 21;
        let rounds = match more {
            [] if kind.later() => 32768,
            [] => 4096,
            more => u32::from_be_bytes(more.try_into().ok()?),
        };
        if rounds == 0 || rounds > MOST {
            return None;
        }
        let (hash, name) = match kind {
            Kind::Aes128Sha1 | Kind::Aes256Sha1 => (Hash::Sha1, ""),
            Kind::Aes128Sha2 => (Hash::Sha2(256), "aes128-cts-hmac-sha256-128\0"),
            Kind::Aes256Sha2 => (Hash::Sha2(384), "aes256-cts-hmac-sha384-192\0"),
        };
        let salt = [name.as_bytes(), salt].concat();
        let first = Self {
            kind,
            bytes: hash.stretch(password, &salt, rounds, kind.size()),
        };
        let bytes = first.derive(b"kerberos", kind.size());
        Some(Self { kind, bytes })
    }
    pub fn random(kind: Kind) -> std::io::Result<Self> {
        let mut bytes = random::<32>()?.to_vec();
        bytes.truncate(kind.size());
        Ok(Self { kind, bytes })
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    /// The key for one purpose of one use.
    fn part(&self, usage: u32, purpose: u8) -> Vec<u8> {
        let constant = [&usage.to_be_bytes()[..], &[purpose]].concat();
        let size = if purpose == HIDES || !self.kind.later() {
            self.kind.size()
        } else {
            self.kind.tail()
        };
        self.derive(&constant, size)
    }
    /// A key of this size from a constant.
    fn derive(&self, constant: &[u8], size: usize) -> Vec<u8> {
        if self.kind.later() {
            // KDF-HMAC-SHA2 of RFC 8009 section 3, without a context.
            let bits = (8 * size as u32).to_be_bytes();
            let parts = [&[0, 0, 0, 1][..], constant, &[0], &bits];
            let mut key = hmac(self.kind.hash(), &self.bytes, &parts);
            key.truncate(size);
            return key;
        }
        // DK of RFC 3961 section 5.1.
        let aes = Aes::new(&self.bytes);
        let mut block: [u8; BLOCK] = fold(constant);
        let mut key = Vec::new();
        while key.len() < size {
            aes.encrypt_block(&mut block);
            key.extend(block);
        }
        key
    }
    /// Encrypt a text with random bytes in front.
    pub fn seal(&self, usage: u32, text: &[u8]) -> std::io::Result<Vec<u8>> {
        Ok(self.seal_with(usage, text, random()?))
    }
    fn seal_with(&self, usage: u32, text: &[u8], front: [u8; BLOCK]) -> Vec<u8> {
        let hides = Aes::new(&self.part(usage, HIDES));
        let proves = self.part(usage, PROVES);
        let mut out = [&front[..], text].concat();
        let sum = |parts: &[&[u8]]| hmac(self.kind.hash(), &proves, parts);
        let mut sum = if self.kind.later() {
            lock(&hides, &mut out);
            sum(&[&[0; BLOCK], &out])
        } else {
            let sum = sum(&[&out]);
            lock(&hides, &mut out);
            sum
        };
        sum.truncate(self.kind.tail());
        out.extend(sum);
        out
    }
    /// The text in what `seal` makes, if no one changed it.
    pub fn open(&self, usage: u32, sealed: &[u8]) -> Option<Vec<u8>> {
        let size = sealed.len().checked_sub(self.kind.tail());
        let (body, tail) = sealed.split_at(size.filter(|size| *size >= BLOCK)?);
        let proves = self.part(usage, PROVES);
        let good = |parts: &[&[u8]]| {
            let sum = hmac(self.kind.hash(), &proves, parts);
            same(&sum[..tail.len()], tail)
        };
        if self.kind.later() && !good(&[&[0; BLOCK], body]) {
            return None;
        }
        let mut text = body.to_vec();
        unlock(&Aes::new(&self.part(usage, HIDES)), &mut text);
        if !self.kind.later() && !good(&[&text]) {
            return None;
        }
        text.drain(..BLOCK);
        Some(text)
    }
    /// A checksum that only someone with the key can make.
    pub fn sum(&self, usage: u32, parts: &[&[u8]]) -> Vec<u8> {
        let mut sum = hmac(self.kind.hash(), &self.part(usage, CHECKS), parts);
        sum.truncate(self.kind.tail());
        sum
    }
}

/// n-fold of RFC 3961 section 5.1: the bits of a text spread over N bytes. Each
/// copy of the text is turned right by 13 bits more than the one before, and the sum is
/// one of ones' complement.
fn fold<const N: usize>(text: &[u8]) -> [u8; N] {
    let mut common = N.max(text.len());
    while !common.is_multiple_of(N) || !common.is_multiple_of(text.len()) {
        common += 1;
    }
    let bits = 8 * text.len();
    let bit = |at: usize| text[at / 8] >> (7 - at % 8) & 1;
    let mut sums = [0u32; N];
    for at in 0..common {
        let turn = 13 * (at / text.len());
        let from = 8 * (at % text.len());
        let byte = (0..8).fold(0, |byte, i| {
            byte << 1 | u32::from(bit((from + i + bits * turn - turn) % bits))
        });
        sums[at % N] += byte;
    }
    let mut carry = 0;
    // What leaves at the left comes in at the right.
    while sums.iter().any(|sum| *sum > 255) || carry > 0 {
        for sum in sums.iter_mut().rev() {
            *sum += carry;
            carry = *sum >> 8;
            *sum &= 255;
        }
    }
    sums.map(|sum| sum as u8)
}

/// Encrypt in place: CBC with ciphertext stealing (RFC 3962 section 5), where the last
/// two blocks change places and the text keeps its length. It has a block at least.
fn lock(aes: &Aes, text: &mut Vec<u8>) {
    let size = text.len();
    text.resize(size.next_multiple_of(BLOCK), 0);
    let mut last = [0; BLOCK];
    for block in text.as_chunks_mut::<BLOCK>().0 {
        block.iter_mut().zip(last).for_each(|(b, l)| *b ^= l);
        aes.encrypt_block(block);
        last = *block;
    }
    swap(text);
    text.truncate(size);
}
/// Let the last two blocks change places, if there are two.
fn swap(text: &mut [u8]) {
    if let [.., one, two] = text.as_chunks_mut::<BLOCK>().0 {
        std::mem::swap(one, two);
    }
}
fn unlock(aes: &Aes, text: &mut Vec<u8>) {
    let size = text.len();
    let short = size.next_multiple_of(BLOCK) - size;
    if short > 0 {
        // What the short block lacks went into the one ahead of it.
        let from = size - (BLOCK - short) - BLOCK;
        let mut block = [0; BLOCK];
        block.copy_from_slice(&text[from..from + BLOCK]);
        aes.decrypt_blocks(std::slice::from_mut(&mut block));
        text.extend(&block[BLOCK - short..]);
    }
    swap(text);
    let mut last = [0; BLOCK];
    for block in text.as_chunks_mut::<BLOCK>().0 {
        let own = *block;
        aes.decrypt_blocks(std::slice::from_mut(block));
        block.iter_mut().zip(last).for_each(|(b, l)| *b ^= l);
        last = own;
    }
    text.truncate(size);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        let digit = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
        (0..hex.len()).step_by(2).map(digit).collect()
    }

    /// RFC 3961 appendix A.1.
    #[test]
    fn folds() {
        fn is<const N: usize>(text: &str, want: &str) {
            assert_eq!(fold::<N>(text.as_bytes())[..], bytes(want), "{text}");
        }
        is::<8>("012345", "be072631276b1955");
        is::<7>("password", "78a07b6caf85fa");
        is::<8>("Rough Consensus, and Running Code", "bb6ed30870b7f0e0");
        is::<21>("password", "59e4a8ca7c0385c3c37b3f6d2000247cb6e6bd5b3e");
        is::<24>(
            "MASSACHVSETTS INSTITVTE OF TECHNOLOGY",
            "db3b0d8f0b061e603282b308a50841229ad798fab9540c1b",
        );
        is::<21>("Q", "518a54a215a8452a518a54a215a8452a518a54a215");
        is::<21>("ba", "fb25d531ae8974499f52fd92ea9857c4ba24cf297e");
        is::<16>("kerberos", "6b65726265726f737b9b5b2b93132b93");
        is::<32>(
            "kerberos",
            "6b65726265726f737b9b5b2b93132b935c9bdcdad95c9899c4cae4dee6d6cae4",
        );
    }

    /// RFC 3962 appendix B.
    #[test]
    fn stealing() {
        let aes = Aes::new(b"chicken teriyaki");
        let text = b"I would like the General Gau's Chicken, please, and wonton soup.";
        for (size, want) in [
            (17, "c6353568f2bf8cb4d8a580362da7ff7f97"),
            (
                31,
                "fc00783e0efdb2c1d445d4c8eff7ed2297687268d6ecccc0c07b25e25ecfe5",
            ),
            (
                32,
                "39312523a78662d5be7fcbcc98ebf5a897687268d6ecccc0c07b25e25ecfe584",
            ),
            (
                47,
                "97687268d6ecccc0c07b25e25ecfe584b3fffd940c16a18c1b5549d2f838029e\
                 39312523a78662d5be7fcbcc98ebf5",
            ),
            (
                48,
                "97687268d6ecccc0c07b25e25ecfe5849dad8bbb96c4cdc03bc103e1a194bbd8\
                 39312523a78662d5be7fcbcc98ebf5a8",
            ),
            (
                64,
                "97687268d6ecccc0c07b25e25ecfe58439312523a78662d5be7fcbcc98ebf5a8\
                 4807efe836ee89a526730dbc2f7bc8409dad8bbb96c4cdc03bc103e1a194bbd8",
            ),
        ] {
            let mut all = text[..size].to_vec();
            lock(&aes, &mut all);
            assert_eq!(all, bytes(want), "{size}");
            unlock(&aes, &mut all);
            assert_eq!(all, text[..size]);
        }
    }

    /// RFC 3962 appendix B, and RFC 8009 appendix A.
    #[test]
    fn passwords() {
        let salt = b"ATHENA.MIT.EDUraeburn";
        let front = bytes("10df9dd783e5bc8acea1730e74355f61");
        let later = [&front[..], salt].concat();
        let few = 1200u32.to_be_bytes();
        for (kind, salt, more, want) in [
            (
                Kind::Aes128Sha1,
                &salt[..],
                &few[..],
                "4c01cd46d632d01e6dbe230a01ed642a",
            ),
            (
                Kind::Aes256Sha1,
                salt,
                &few,
                "55a6ac740ad17b4846941051e1e8b0a7548d93b0ab30a8bc3ff16280382b8c2a",
            ),
            (
                Kind::Aes128Sha2,
                &later,
                b"",
                "089bca48b105ea6ea77ca5d2f39dc5e7",
            ),
            (
                Kind::Aes256Sha2,
                &later,
                b"",
                "45bd806dbf6a833a9cffc1c94589a222367a79bc21c413718906e9f578a78467",
            ),
        ] {
            let key = Key::stretched(kind, b"password", salt, more).unwrap();
            assert_eq!(key.bytes(), bytes(want), "{kind:?}");
            assert!(Key::stretched(kind, b"password", salt, &[255; 4]).is_none());
        }
    }

    /// RFC 8009 appendix A.
    #[test]
    fn later_kinds() {
        let one = Key::new(19, &bytes("3705d96080c17728a0e800eab6e0d23c")).unwrap();
        let two = "6d404d37faf79f9df0d33568d320669800eb4836472ea8a026d16b7182460c52";
        let two = Key::new(20, &bytes(two)).unwrap();
        let text: Vec<u8> = (0..21).collect();
        for (key, size, front, want) in [
            (
                &one,
                0,
                "7e5895eaf2672435bad817f545a37148",
                "ef85fb890bb8472f4dab20394dca781dad877eda39d50c870c0d5a0a8e48c718",
            ),
            (
                &one,
                6,
                "7bca285e2fd4130fb55b1a5c83bc5b24",
                "84d7f30754ed987bab0bf3506beb09cfb55402cef7e6877ce99e247e52d16ed4421dfdf8976c",
            ),
            (
                &one,
                16,
                "56ab21713ff62c0a1457200f6fa9948f",
                "3517d640f50ddc8ad3628722b3569d2ae07493fa8263254080ea65c1008e8fc2\
                 95fb4852e7d83e1e7c48c37eebe6b0d3",
            ),
            (
                &one,
                21,
                "a7a4e29a4728ce10664fb64e49ad3fac",
                "720f73b18d9859cd6ccb4346115cd336c70f58edc0c4437c5573544c31c813bc\
                 e1e6d072c186b39a413c2f92ca9b8334a287ffcbfc",
            ),
            (
                &two,
                0,
                "f764e9fa15c276478b2c7d0c4e5f58e4",
                "41f53fa5bfe7026d91faf9be959195a058707273a96a40f0a01960621ac61274\
                 8b9bbfbe7eb4ce3c",
            ),
            (
                &two,
                6,
                "b80d3251c1f6471494256ffe712d0b9a",
                "4ed7b37c2bcac8f74f23c1cf07e62bc7b75fb3f637b9f559c7f664f69eab7b60\
                 92237526ea0d1f61cb20d69d10f2",
            ),
            (
                &two,
                16,
                "53bf8a0d105265d4e276428624ce5e63",
                "bc47ffec7998eb91e8115cf8d19dac4bbbe2e163e87dd37f49beca92027764f6\
                 8cf51f14d798c2273f35df574d1f932e40c4ff255b36a266",
            ),
            (
                &two,
                21,
                "763e65367e864f02f55153c7e3b58af1",
                "40013e2df58e8751957d2878bcd2d6fe101ccfd556cb1eae79db3c3ee86429f2\
                 b2a602ac86fef6ecb647d6295fae077a1feb517508d2c16b4192e01f62",
            ),
        ] {
            let front = bytes(front).try_into().unwrap();
            let mut sealed = key.seal_with(2, &text[..size], front);
            assert_eq!(sealed, bytes(want), "{size}");
            assert_eq!(key.open(2, &sealed).unwrap(), text[..size]);
            sealed[size / 2] ^= 1;
            assert_eq!(key.open(2, &sealed), None);
        }
        let want = "d78367186643d67b411cba9139fc1dee";
        assert_eq!(one.sum(2, &[&text]), bytes(want));
        let want = "45ee791567eefca37f4ac1e0222de80d43c3bfa06699672a";
        assert_eq!(two.sum(2, &[&text]), bytes(want));
    }

    /// No RFC has a whole message of these kinds, only the parts that the tests above check.
    #[test]
    fn first_kinds() {
        for kind in [Kind::Aes128Sha1, Kind::Aes256Sha1] {
            let key = Key::random(kind).unwrap();
            for size in [0, 1, 16, 33] {
                let text = vec![7; size];
                let mut sealed = key.seal(11, &text).unwrap();
                assert_eq!(sealed.len(), 16 + size + 12);
                assert_eq!(key.open(11, &sealed).unwrap(), text);
                assert_eq!(key.open(12, &sealed), None);
                sealed[3] ^= 1;
                assert_eq!(key.open(11, &sealed), None);
            }
            assert_eq!(key.open(11, &[0; 27]), None);
        }
        assert!(Key::new(23, &[0; 16]).is_none() && Key::new(18, &[0; 16]).is_none());
    }
}
