//! The records of TLS 1.2 with AES in CBC mode and an HMAC (RFC 5246 section
//! 6.2.3.2), or with the HMAC over what is encrypted (RFC 7366).
use super::*;

/// The keys of one direction.
pub(super) struct Cbc {
    aes: aes::Aes,
    mac: Vec<u8>,
    /// The bits of the hash.
    bits: usize,
    /// Whether the HMAC is over what is encrypted, and follows it.
    outside: bool,
}
impl Cbc {
    pub(super) fn new(key: &[u8], mac: &[u8], bits: usize, outside: bool) -> Self {
        Self {
            aes: aes::Aes::new(key),
            mac: mac.to_vec(),
            bits,
            outside,
        }
    }
    /// The first vector, and then the data, encrypted.
    pub(super) fn seal(&self, count: [u8; 8], kind: u8, plain: &[u8]) -> io::Result<Vec<u8>> {
        let mut last = random::<16>()?;
        let mut data = plain.to_vec();
        if !self.outside {
            let head = associated(count, kind, plain.len());
            data.extend(hmac(self.bits, &self.mac, &[&head[..], plain].concat()));
        }
        let pad = 15 - data.len() % 16;
        data.extend(vec![pad as u8; pad + 1]);
        let mut out = last.to_vec();
        for block in data.as_chunks::<16>().0 {
            for (byte, own) in last.iter_mut().zip(block) {
                *byte ^= own;
            }
            self.aes.encrypt_block(&mut last);
            out.extend(last);
        }
        if self.outside {
            let head = associated(count, kind, out.len());
            out.extend(hmac(self.bits, &self.mac, &[&head[..], &out].concat()));
        }
        Ok(out)
    }
    /// Whether a record of the other side can have this size.
    pub(super) fn fits(&self, size: usize) -> bool {
        let mac = self.bits / 8;
        let (inside, outside) = if self.outside { (0, mac) } else { (mac, 0) };
        let Some(body) = size.checked_sub(outside + 16) else {
            return false;
        };
        // One byte of padding at least, and 256 at most.
        body % 16 == 0 && (inside + 1..=16384 + inside + 256).contains(&body)
    }
    /// Decrypt a record whose size fits, in place. The result is the size of what it
    /// holds, which begins where the record did.
    pub(super) fn open(&self, count: [u8; 8], kind: u8, mut data: &mut [u8]) -> io::Result<usize> {
        let bad = || invalid("TLS authentication failed");
        let size = self.bits / 8;
        if self.outside {
            let mac;
            (data, mac) = data.split_at_mut(data.len() - size);
            let head = associated(count, kind, data.len());
            let own = hmac(self.bits, &self.mac, &[&head[..], data].concat());
            if !ct_eq(&own, mac) {
                return Err(bad());
            }
        }
        let end = data.len() - 16;
        // Each block goes over the one before it, which is what it is combined with.
        const STEP: usize = 64;
        let mut some = [[0; 16]; STEP];
        for at in (0..end).step_by(16 * STEP) {
            let blocks = data[at + 16..].as_chunks::<16>().0;
            let count = blocks.len().min(STEP);
            some[..count].copy_from_slice(&blocks[..count]);
            self.aes.decrypt_blocks(&mut some[..count]);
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
        let mut head = count.to_vec();
        head.extend([kind, 3, 3]);
        head.extend((end as u16).to_be_bytes());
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

    fn records(bits: usize, outside: bool) -> Cbc {
        Cbc::new(&[1; 32], &[2; 48][..bits / 8], bits, outside)
    }
    #[test]
    fn sealed_and_opened() {
        for (bits, outside) in [160, 256, 384]
            .into_iter()
            .flat_map(|b| [(b, false), (b, true)])
        {
            let own = records(bits, outside);
            let open = |count, kind, mut data: Vec<u8>| {
                let size = own.open(count, kind, &mut data)?;
                data.truncate(size);
                io::Result::Ok(data)
            };
            for size in [0, 1, 15, 16, 47, 200, 255, 256, 300, 1000, 16384] {
                let plain: Vec<u8> = (0..size).map(|i| i as u8).collect();
                let sealed = own.seal([3; 8], 23, &plain).unwrap();
                assert!(own.fits(sealed.len()));
                assert_eq!(open([3; 8], 23, sealed.clone()).unwrap(), plain);
                assert!(open([4; 8], 23, sealed.clone()).is_err());
                assert!(open([3; 8], 22, sealed.clone()).is_err());
                for at in [0, 16, sealed.len() / 2, sealed.len() - 17, sealed.len() - 1] {
                    let mut other = sealed.clone();
                    other[at] ^= 1;
                    assert!(open([3; 8], 23, other).is_err(), "{bits} {size} {at}");
                }
            }
            for size in [0, 16, 31, 33, 16384 + 1000] {
                assert!(!own.fits(size));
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
