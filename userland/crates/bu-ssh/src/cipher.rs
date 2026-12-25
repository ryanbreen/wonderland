//! How packets look on their way (RFC 4253 section 6): with ChaCha20 and Poly1305
//! (draft-ietf-sshm-chacha20-poly1305), AES-GCM (RFC 5647), or AES in counter mode
//! (RFC 4344) with an HMAC of SHA-2 (RFC 6668), which covers the plain packet or
//! what is encrypted.
use super::{Error, Result};
use bu_cipher::{aes::Aes, chacha, ct_eq, gcm::Gcm, poly1305::Poly1305};

/// The most that a packet can have here. Section 6.1 asks for 35000 bytes.
pub(crate) const MOST: usize = 256 * 1024;

pub const CIPHERS: [&str; 6] = [
    "chacha20-poly1305@openssh.com",
    "aes128-gcm@openssh.com",
    "aes256-gcm@openssh.com",
    "aes128-ctr",
    "aes192-ctr",
    "aes256-ctr",
];
pub const MACS: [&str; 4] = [
    "hmac-sha2-256-etm@openssh.com",
    "hmac-sha2-512-etm@openssh.com",
    "hmac-sha2-256",
    "hmac-sha2-512",
];
/// The ciphers in the order that suits this processor.
pub(crate) fn ciphers() -> Vec<&'static str> {
    let mut all = CIPHERS.to_vec();
    if bu_sys::aes::ready() {
        all.rotate_left(1);
        all[2..].rotate_right(1);
    }
    all
}

struct Mac {
    /// The hash, with the first part of the inner and the outer one.
    bits: usize,
    pads: (Vec<u8>, Vec<u8>),
    /// Whether it covers what is encrypted.
    outside: bool,
}
impl Mac {
    fn new(name: &str, key: &[u8]) -> Self {
        let bits = if name.contains("512") { 512 } else { 256 };
        Self {
            bits,
            pads: bu_cipher::pads(bits, key),
            outside: name.contains("etm"),
        }
    }
    fn tag(&self, seq: u32, packet: &[u8]) -> Vec<u8> {
        let hash = |parts: &[&[u8]]| {
            let mut hash = bu_hash::new("sha2", Some(self.bits)).expect("it exists");
            parts.iter().for_each(|part| hash.update(part));
            hash.finish()
        };
        let inner = hash(&[&self.pads.0, &seq.to_be_bytes(), packet]);
        hash(&[&self.pads.1, &inner])
    }
}

enum Way {
    Plain,
    /// The keys for the packet, and for its length.
    Chacha([u8; 32], [u8; 32]),
    /// The number at the end of the nonce counts packets.
    Gcm(Box<Gcm>, [u8; 12]),
    Counter(Box<Aes>, u128, Mac),
}
/// The keys of one direction.
pub(crate) struct Cipher {
    way: Way,
    /// The number of the next packet, and that of the first one with these keys.
    seq: u32,
    first: u32,
    /// The bytes since these keys began.
    pub(crate) spent: u64,
    /// The length of the packet that is coming, once it is known.
    coming: Option<usize>,
}

fn first<const N: usize>(bytes: &[u8]) -> [u8; N] {
    std::array::from_fn(|i| bytes[i])
}

impl Cipher {
    pub(crate) fn plain() -> Self {
        Self {
            way: Way::Plain,
            seq: 0,
            first: 0,
            spent: 0,
            coming: None,
        }
    }
    /// The way of a direction. `make` gives the bytes for a letter of RFC 4253
    /// section 7.2: 0 is the vector, 1 the key, and 2 the key of the MAC.
    pub(crate) fn new(
        name: &str,
        mac: &str,
        seq: u32,
        make: impl Fn(u8, usize) -> Vec<u8>,
    ) -> Self {
        let size = match name {
            _ if name.starts_with("aes128") => 16,
            _ if name.starts_with("aes192") => 24,
            _ => 32,
        };
        let way = if name.starts_with("chacha20") {
            let key = make(1, 64);
            Way::Chacha(first(&key), first(&key[32..]))
        } else if name.contains("gcm") {
            let aes = Aes::new(&make(1, size));
            Way::Gcm(Box::new(Gcm::new(aes)), first(&make(0, 12)))
        } else {
            let start = u128::from_be_bytes(first(&make(0, 16)));
            let bits = if mac.contains("512") { 64 } else { 32 };
            let aes = Aes::new(&make(1, size));
            Way::Counter(Box::new(aes), start, Mac::new(mac, &make(2, bits)))
        };
        Self {
            way,
            seq,
            first: seq,
            spent: 0,
            coming: None,
        }
    }
    pub(crate) fn number(&self) -> u32 {
        self.seq
    }
    /// The packets since these keys began.
    pub(crate) fn packets(&self) -> u32 {
        self.seq.wrapping_sub(self.first)
    }
    /// Whether the names say that a MAC is a part of the cipher.
    pub(crate) fn whole(name: &str) -> bool {
        !name.ends_with("-ctr")
    }
    /// The bytes of the block, and whether the length is a part of what fills
    /// the blocks.
    fn shape(&self) -> (usize, bool) {
        match &self.way {
            Way::Plain => (8, true),
            Way::Chacha(..) => (8, false),
            Way::Gcm(..) => (16, false),
            Way::Counter(.., mac) => (16, !mac.outside),
        }
    }
    fn tag(&self) -> usize {
        match &self.way {
            Way::Plain => 0,
            Way::Chacha(..) | Way::Gcm(..) => 16,
            Way::Counter(.., mac) => mac.bits / 8,
        }
    }
    /// The number of a packet that is done.
    fn count(&mut self, size: usize) -> Result<()> {
        self.spent += size as u64;
        self.seq = self.seq.wrapping_add(1);
        // Without keys, no more than a few packets are due.
        match self.way {
            Way::Plain if self.seq > 1000 => Err(Error::Wrong("too much before the keys")),
            _ => Ok(()),
        }
    }

    /// Add a packet with this payload to `out`.
    pub(crate) fn seal(&mut self, payload: &[u8], out: &mut Vec<u8>) -> Result<()> {
        let (block, covers) = self.shape();
        let before = if covers { 5 } else { 1 };
        let mut pad = block - (before + payload.len()) % block;
        if pad < 4 {
            pad += block;
        }
        let start = out.len();
        out.extend((1 + payload.len() as u32 + pad as u32).to_be_bytes());
        out.push(pad as u8);
        out.extend(payload);
        out.extend(&bu_cipher::random::<32>()?[..pad]);
        let seq = self.seq;
        match &mut self.way {
            Way::Plain => {}
            Way::Chacha(key, head) => {
                let nonce = nonce(seq);
                chacha::chacha20_xor(head, 0, &nonce, &mut out[start..start + 4]);
                chacha::chacha20_xor(key, 1, &nonce, &mut out[start + 4..]);
                let tag = poly(key, &nonce, &out[start..]);
                out.extend(tag);
            }
            Way::Gcm(gcm, nonce) => {
                gcm.xor(nonce, &mut out[start + 4..]);
                let tag = gcm.tag(nonce, &out[start..start + 4], &out[start + 4..]);
                out.extend(tag);
                step(nonce);
            }
            Way::Counter(aes, counter, mac) => {
                let mut tag = Vec::new();
                let from = if mac.outside {
                    start + 4
                } else {
                    tag = mac.tag(seq, &out[start..]);
                    start
                };
                aes.count(counter, &mut out[from..]);
                if mac.outside {
                    tag = mac.tag(seq, &out[start..]);
                }
                out.extend(tag);
            }
        }
        self.count(out.len() - start)
    }

    /// How many bytes the next packet has, or how many it takes to tell.
    pub(crate) fn expects(&mut self, bytes: &mut [u8]) -> Result<(usize, bool)> {
        if let Some(size) = self.coming {
            return Ok((size, true));
        }
        let (block, covers) = self.shape();
        let head = match &self.way {
            Way::Counter(.., mac) if !mac.outside => 16,
            _ => 4,
        };
        let Some(start) = bytes.get_mut(..head) else {
            return Ok((head, false));
        };
        let length = match &mut self.way {
            Way::Chacha(_, key) => {
                let mut length = first::<4>(start);
                chacha::chacha20_xor(key, 0, &nonce(self.seq), &mut length);
                length
            }
            Way::Counter(aes, counter, _) if covers => {
                // The first block stays as it is now.
                aes.count(counter, start);
                first(start)
            }
            _ => first(start),
        };
        let length = u32::from_be_bytes(length) as usize;
        let filled = length + if covers { 4 } else { 0 };
        if !(6..=MOST).contains(&length) || filled % block != 0 || filled < block {
            // With a wrong key, the length is nonsense.
            return Err(match self.way {
                Way::Plain => Error::Wrong("a packet of a wrong length"),
                _ => Error::Altered,
            });
        }
        let size = 4 + length + self.tag();
        self.coming = Some(size);
        Ok((size, true))
    }
    /// Check a whole packet and decrypt it where it is. The result is where its
    /// payload is.
    pub(crate) fn open(&mut self, packet: &mut [u8]) -> Result<std::ops::Range<usize>> {
        self.coming = None;
        let end = packet.len() - self.tag();
        let (body, tag) = packet.split_at_mut(end);
        let seq = self.seq;
        let good = match &mut self.way {
            Way::Plain => true,
            Way::Chacha(key, _) => {
                let nonce = nonce(seq);
                let good = ct_eq(&poly(key, &nonce, body), tag);
                if good {
                    chacha::chacha20_xor(key, 1, &nonce, &mut body[4..]);
                }
                good
            }
            Way::Gcm(gcm, nonce) => {
                let (head, rest) = body.split_at_mut(4);
                let good = ct_eq(&gcm.tag(nonce, head, rest), tag);
                if good {
                    gcm.xor(nonce, rest);
                    step(nonce);
                }
                good
            }
            Way::Counter(aes, counter, mac) if mac.outside => {
                let good = ct_eq(&mac.tag(seq, body), tag);
                if good {
                    aes.count(counter, &mut body[4..]);
                }
                good
            }
            Way::Counter(aes, counter, mac) => {
                aes.count(counter, &mut body[16..]);
                ct_eq(&mac.tag(seq, body), tag)
            }
        };
        if !good {
            return Err(Error::Altered);
        }
        let pad = usize::from(body[4]);
        // One byte is the least that a payload has.
        if pad < 4 || pad + 6 > end {
            return Err(Error::Wrong("a packet with a wrong padding"));
        }
        self.count(packet.len())?;
        Ok(5..end - pad)
    }
}
fn nonce(seq: u32) -> [u8; 12] {
    let mut nonce = [0; 12];
    nonce[8..].copy_from_slice(&seq.to_be_bytes());
    nonce
}
fn poly(key: &[u8; 32], nonce: &[u8; 12], data: &[u8]) -> [u8; 16] {
    let own = chacha::chacha20_block(key, 0, nonce);
    let mut sum = Poly1305::new(&first(&own));
    sum.last(data);
    sum.finish()
}
/// The nonce of the next packet (RFC 5647 section 7.1).
fn step(nonce: &mut [u8; 12]) {
    let count = u64::from_be_bytes(first(&nonce[4..])).wrapping_add(1);
    nonce[4..].copy_from_slice(&count.to_be_bytes());
}
