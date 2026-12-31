//! The records of TLS up to 1.2 with AES or Camellia in CBC mode and an HMAC (RFC 5246
//! section 6.2.3.2), or with the HMAC over what is encrypted (RFC 7366).
use super::*;

/// What encrypts a block.
enum Block {
    Aes(aes::Aes),
    Camellia(camellia::Camellia),
}
impl Block {
    fn encrypt(&self, block: &mut [u8; 16]) {
        match self {
            Self::Aes(own) => own.encrypt_block(block),
            Self::Camellia(own) => own.encrypt_block(block),
        }
    }
    fn decrypt(&self, blocks: &mut [[u8; 16]]) {
        match self {
            Self::Aes(own) => own.decrypt_blocks(blocks),
            Self::Camellia(own) => own.decrypt_blocks(blocks),
        }
    }
}

/// The keys of one direction.
pub(super) struct Cbc {
    block: Block,
    mac: Vec<u8>,
    /// The bits of the hash.
    bits: usize,
    /// Whether the HMAC is over what is encrypted, and follows it.
    outside: bool,
    /// The version in the header of a record.
    pub(super) wire: [u8; 2],
    /// The end of the last record, or the vector from the keys, which TLS 1.0 combines the next
    /// record with (RFC 2246 section 6.2.3.2). Later versions send a new vector with each.
    chain: Option<[u8; 16]>,
}
impl Cbc {
    /// `iv` is what the keys have for a first vector.
    pub(super) fn new(suite: Suite, key: &[u8], mac: &[u8], iv: &[u8], outside: bool) -> Self {
        Self {
            block: match suite.kind.camellia() {
                true => Block::Camellia(camellia::Camellia::new(key)),
                false => Block::Aes(aes::Aes::new(key)),
            },
            mac: mac.to_vec(),
            bits: suite.mac,
            outside,
            wire: [3, suite.version.minor()],
            chain: iv.try_into().ok(),
        }
    }
    /// The size of the vector in a record.
    fn front(&self) -> usize {
        if self.chain.is_some() {
            0
        } else {
            16
        }
    }
    /// The first vector, where a record has one, and then the data, encrypted.
    pub(super) fn seal(&mut self, count: [u8; 8], kind: u8, plain: &[u8]) -> io::Result<Vec<u8>> {
        let mut last = match self.chain {
            Some(chain) => chain,
            None => random::<16>()?,
        };
        let head = [kind, self.wire[0], self.wire[1]];
        let mut data = Vec::with_capacity(plain.len() + 96);
        data.extend(plain);
        if !self.outside {
            let head = associated(count, head, plain.len());
            let mut own = [&head[..], plain].concat();
            data.extend(hmac(self.bits, &self.mac, &own));
            bu_sys::wipe(&mut own);
        }
        let pad = 15 - data.len() % 16;
        data.extend(vec![pad as u8; pad + 1]);
        let mut out = last[..self.front()].to_vec();
        for block in data.as_chunks::<16>().0 {
            for (byte, own) in last.iter_mut().zip(block) {
                *byte ^= own;
            }
            self.block.encrypt(&mut last);
            out.extend(last);
        }
        bu_sys::wipe(&mut data);
        self.chain = self.chain.map(|_| last);
        if self.outside {
            let head = associated(count, head, out.len());
            out.extend(hmac(self.bits, &self.mac, &[&head[..], &out].concat()));
        }
        Ok(out)
    }
    /// Whether a record of the other side can have this size.
    pub(super) fn fits(&self, size: usize) -> bool {
        let mac = self.bits / 8;
        let (inside, outside) = if self.outside { (0, mac) } else { (mac, 0) };
        let Some(body) = size.checked_sub(outside + self.front()) else {
            return false;
        };
        // One byte of padding at least, and 256 at most.
        body % 16 == 0 && (inside + 1..=16384 + inside + 256).contains(&body)
    }
    /// Decrypt a record whose size fits, in place. The result is the size of what it
    /// holds, which begins where the record did.
    pub(super) fn open(
        &mut self,
        count: [u8; 8],
        kind: u8,
        mut data: &mut [u8],
    ) -> io::Result<usize> {
        let bad = || invalid("TLS authentication failed");
        let size = self.bits / 8;
        let head = [kind, self.wire[0], self.wire[1]];
        if self.outside {
            let mac;
            (data, mac) = data.split_at_mut(data.len() - size);
            let head = associated(count, head, data.len());
            let own = hmac(self.bits, &self.mac, &[&head[..], data].concat());
            if !ct_eq(&own, mac) {
                return Err(bad());
            }
        }
        let Some(first) = self.chain else {
            return self.plain(count, head, data);
        };
        self.chain = data.last_chunk().copied();
        // The same as with a vector in front.
        let mut whole = [&first[..], data].concat();
        let end = self.plain(count, head, &mut whole)?;
        data[..end].copy_from_slice(&whole[..end]);
        Ok(end)
    }
    /// Decrypt what follows a vector, put it where that is, and check it.
    fn plain(&self, count: [u8; 8], head: [u8; 3], data: &mut [u8]) -> io::Result<usize> {
        let bad = || invalid("TLS authentication failed");
        let size = self.bits / 8;
        let end = data.len() - 16;
        // Each block goes over the one before it, which is what it is combined with.
        const STEP: usize = 64;
        let mut some = [[0; 16]; STEP];
        for at in (0..end).step_by(16 * STEP) {
            let blocks = data[at + 16..].as_chunks::<16>().0;
            let count = blocks.len().min(STEP);
            some[..count].copy_from_slice(&blocks[..count]);
            self.block.decrypt(&mut some[..count]);
            let before = data[at..].as_chunks_mut::<16>().0;
            for (before, own) in before.iter_mut().zip(&some[..count]) {
                let both = u128::from_ne_bytes(*before) ^ u128::from_ne_bytes(*own);
                *before = both.to_ne_bytes();
            }
        }
        let plain = &data[..end];
        let inside = if self.outside { 0 } else { size };
        // Whether the padding or the HMAC is wrong, and where, must not show in how
        // long this takes (section 6.2.3.2, and Lucky Thirteen).
        let (good, end) = unpadded(plain, inside);
        if self.outside {
            if good == 0 {
                return Err(bad());
            }
            return Ok(end);
        }
        let most = plain.len() - size - 1;
        // The HMAC starts here at the earliest.
        let least = plain.len().saturating_sub(size + 256);
        let head = associated(count, head, end);
        let (inner, outer) = pads(self.bits, &self.mac);
        let prefix = [&inner[..], &head, &plain[..least]];
        let digest = bu_hash::hidden(self.bits, &prefix, &plain[least..most], end - least);
        let own = hash(self.bits, &[&outer[..], &digest].concat());
        let mut mac = vec![0; size];
        for (at, window) in plain[least..].windows(size).enumerate() {
            let here = same(at, end - least);
            for (byte, own) in mac.iter_mut().zip(window) {
                *byte |= own & here;
            }
        }
        if good & u8::from(ct_eq(&own, &mac)) == 0 {
            return Err(bad());
        }
        Ok(end)
    }
}
/// All ones if a is less than b, both of which are small.
fn below(a: usize, b: usize) -> u8 {
    std::hint::black_box(((a as u64).wrapping_sub(b as u64) >> 63) as u8).wrapping_neg()
}
fn same(a: usize, b: usize) -> u8 {
    !(below(a, b) | below(b, a))
}
/// Whether the padding is right (1 or 0), and the size without it and without the
/// `inside` bytes before it. A wrong one counts as no padding.
fn unpadded(plain: &[u8], inside: usize) -> (u8, usize) {
    let last = plain[plain.len() - 1];
    let pad = usize::from(last);
    let mut wrong = !below(pad + inside, plain.len());
    for (at, byte) in plain.iter().rev().take(256).enumerate() {
        wrong |= below(at, pad + 1) & (byte ^ last);
    }
    let good = same(usize::from(wrong), 0);
    let pad = usize::from(last & good);
    (good & 1, plain.len() - inside - 1 - pad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_and_opened() {
        // With SHA-1 and AES, and with each other hash and Camellia.
        for (id, version) in [
            (0xc00a, Version::Tls12),
            (0xc077, Version::Tls12),
            (0x00c0, Version::Tls12),
            (0xc00a, Version::Tls10),
        ] {
            for outside in [false, true] {
                let suite = OLDER.into_iter().find(|suite| suite.id == id);
                let suite = suite.unwrap().under(version).unwrap();
                let iv: &[u8] = if version == Version::Tls10 {
                    &[5; 16]
                } else {
                    &[]
                };
                let new = || Cbc::new(suite, &[1; 32], &[2; 48][..suite.mac / 8], iv, outside);
                let open = |own: &mut Cbc, count, kind, mut data: Vec<u8>| {
                    let size = own.open(count, kind, &mut data)?;
                    data.truncate(size);
                    io::Result::Ok(data)
                };
                // Each record of TLS 1.0 goes on from the one before it.
                let (mut out, mut back) = (new(), new());
                for size in [0, 1, 15, 16, 47, 200, 255, 256, 300, 1000, 16384] {
                    let plain: Vec<u8> = (0..size).map(|i| i as u8).collect();
                    let sealed = out.seal([3; 8], 23, &plain).unwrap();
                    assert!(out.fits(sealed.len()));
                    let chain = back.chain;
                    let mut fails = |count, kind, data: Vec<u8>| {
                        back.chain = chain;
                        open(&mut back, count, kind, data).is_err()
                    };
                    assert!(fails([4; 8], 23, sealed.clone()));
                    assert!(fails([3; 8], 22, sealed.clone()));
                    for at in [0, 16, sealed.len() / 2, sealed.len() - 17, sealed.len() - 1] {
                        let mut other = sealed.clone();
                        other[at] ^= 1;
                        assert!(fails([3; 8], 23, other), "{id:x} {size} {at}");
                    }
                    back.chain = chain;
                    assert_eq!(open(&mut back, [3; 8], 23, sealed).unwrap(), plain);
                }
                for size in [0, 15, 31, 33, 16384 + 1000] {
                    assert!(!out.fits(size));
                }
            }
        }
    }
    #[test]
    fn padding() {
        let text = |body: &[u8], pad: u8, count: usize| [body, &vec![pad; count]].concat();
        // The padding can be longer than it has to be.
        for (raw, inside, want) in [
            (text(b"text", 0, 1), 0, (1, 4)),
            (text(b"text", 3, 4), 0, (1, 4)),
            (text(b"text", 255, 256), 0, (1, 4)),
            (text(b"text", 3, 4), 4, (1, 0)),
            (text(b"text", 3, 4), 5, (0, 2)),
            (text(b"text", 4, 4), 0, (0, 7)),
            (text(b"", 200, 100), 0, (0, 99)),
            (text(b"", 15, 16), 0, (1, 0)),
        ] {
            assert_eq!(unpadded(&raw, inside), want, "{raw:?}");
        }
    }
}
