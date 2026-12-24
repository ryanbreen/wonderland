//! The record layers of TLS 1.3 (RFC 8446 sections 5 and 7) and of TLS 1.2
//! with AEAD ciphers (RFC 5246 section 6.2.3.3, RFC 5288, and RFC 7905) or CBC.
//! The inputs are at most one TLS record.
use super::cbc::Cbc;
use super::*;

/// A cipher and a hash. TLS 1.3 names the two alone, and TLS 1.2 also names
/// the key exchange and the kind of certificate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Suite {
    pub(super) id: u16,
    pub(super) kind: Kind,
    /// The bits of the SHA-2 hash that keys come from.
    pub(super) bits: usize,
    /// The bits of the hash of each record's HMAC, or 0 with an AEAD.
    pub(super) mac: usize,
    pub(super) by: By,
}
/// How two sides come to a secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum By {
    /// Extensions of TLS 1.3 tell that.
    Apart,
    /// On a curve, signed with a key on a curve or with RSA (RFC 8422).
    Ecdsa,
    Curve,
    /// In a field that the server chooses, signed with RSA.
    Field,
    /// The client chooses it, and encrypts it with the server's key.
    Rsa,
    /// Both know a password (RFC 5054). A certificate comes with it or not.
    PasswordRsa,
    Password,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Aes128,
    Aes256,
    ChaCha,
}
impl Kind {
    fn key(self) -> usize {
        if self == Self::Aes128 {
            16
        } else {
            32
        }
    }
    /// The part of the nonce that comes from the keys in TLS 1.2. The rest
    /// is in each record.
    fn salt(self) -> usize {
        if self == Self::ChaCha {
            12
        } else {
            4
        }
    }
}
const fn suite(id: u16, kind: Kind, bits: usize) -> Suite {
    aead(id, kind, bits, By::Apart)
}
const fn aead(id: u16, kind: Kind, bits: usize, by: By) -> Suite {
    Suite {
        id,
        kind,
        bits,
        mac: 0,
        by,
    }
}
/// With CBC, and with this HMAC.
const fn cbc(id: u16, kind: Kind, mac: usize, by: By) -> Suite {
    Suite {
        id,
        kind,
        bits: if mac == 384 { 384 } else { 256 },
        mac,
        by,
    }
}
pub(super) const AES: Suite = suite(0x1301, Kind::Aes128, 256);
/// The TLS 1.3 suites (RFC 8446 appendix B.4), in the order of preference.
pub(super) const MODERN: [Suite; 3] = [
    suite(0x1303, Kind::ChaCha, 256),
    AES,
    suite(0x1302, Kind::Aes256, 384),
];
/// The TLS 1.2 suites (RFC 5246 appendix A.5, RFC 5288, RFC 5289, RFC 7905, and
/// RFC 8422 section 6). ChaCha20 comes first, as it is the fastest here, then
/// what keeps past connections closed, and then CBC and the server's own key.
pub(super) const OLDER: [Suite; 31] = [
    aead(0xcca9, Kind::ChaCha, 256, By::Ecdsa),
    aead(0xcca8, Kind::ChaCha, 256, By::Curve),
    aead(0xccaa, Kind::ChaCha, 256, By::Field),
    aead(0xc02c, Kind::Aes256, 384, By::Ecdsa),
    aead(0xc030, Kind::Aes256, 384, By::Curve),
    aead(0x009f, Kind::Aes256, 384, By::Field),
    aead(0xc02b, Kind::Aes128, 256, By::Ecdsa),
    aead(0xc02f, Kind::Aes128, 256, By::Curve),
    aead(0x009e, Kind::Aes128, 256, By::Field),
    cbc(0xc024, Kind::Aes256, 384, By::Ecdsa),
    cbc(0xc028, Kind::Aes256, 384, By::Curve),
    cbc(0x006b, Kind::Aes256, 256, By::Field),
    cbc(0xc023, Kind::Aes128, 256, By::Ecdsa),
    cbc(0xc027, Kind::Aes128, 256, By::Curve),
    cbc(0x0067, Kind::Aes128, 256, By::Field),
    cbc(0xc00a, Kind::Aes256, 160, By::Ecdsa),
    cbc(0xc014, Kind::Aes256, 160, By::Curve),
    cbc(0x0039, Kind::Aes256, 160, By::Field),
    cbc(0xc009, Kind::Aes128, 160, By::Ecdsa),
    cbc(0xc013, Kind::Aes128, 160, By::Curve),
    cbc(0x0033, Kind::Aes128, 160, By::Field),
    aead(0x009d, Kind::Aes256, 384, By::Rsa),
    aead(0x009c, Kind::Aes128, 256, By::Rsa),
    cbc(0x003d, Kind::Aes256, 256, By::Rsa),
    cbc(0x003c, Kind::Aes128, 256, By::Rsa),
    cbc(0x0035, Kind::Aes256, 160, By::Rsa),
    cbc(0x002f, Kind::Aes128, 160, By::Rsa),
    cbc(0xc021, Kind::Aes256, 160, By::PasswordRsa),
    cbc(0xc020, Kind::Aes256, 160, By::Password),
    cbc(0xc01e, Kind::Aes128, 160, By::PasswordRsa),
    cbc(0xc01d, Kind::Aes128, 160, By::Password),
];

pub(super) fn hash(bits: usize, bytes: &[u8]) -> Vec<u8> {
    let (name, length) = match bits {
        160 => ("sha1", None),
        _ => ("sha2", Some(bits)),
    };
    let mut d = bu_hash::new(name, length).unwrap();
    d.update(bytes);
    d.finish()
}

/// What goes ahead of the text in the inner and the outer hash of RFC 2104.
pub(super) fn pads(bits: usize, key: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let block = if bits > 256 { 128 } else { 64 };
    // The secret of a field can be longer.
    let short;
    let key = if key.len() > block {
        short = hash(bits, key);
        &short
    } else {
        key
    };
    let mut inner = vec![0x36; block];
    let mut outer = vec![0x5c; block];
    for (i, b) in key.iter().enumerate() {
        inner[i] ^= b;
        outer[i] ^= b;
    }
    (inner, outer)
}
pub(super) fn hmac(bits: usize, key: &[u8], msg: &[u8]) -> Vec<u8> {
    let (mut inner, mut outer) = pads(bits, key);
    inner.extend(msg);
    outer.extend(hash(bits, &inner));
    hash(bits, &outer)
}

/// The proof that a side knows a secret and saw these messages (RFC 8446
/// section 4.4.4).
pub(super) fn finish(bits: usize, secret: &[u8], messages: &[u8]) -> Vec<u8> {
    let key = label(bits, secret, b"finished", &[], bits / 8);
    hmac(bits, &key, &hash(bits, messages))
}

// HKDF-Expand-Label. All requested lengths fit T(1) of RFC 5869 §2.3.
pub(super) fn label(bits: usize, key: &[u8], name: &[u8], context: &[u8], size: usize) -> Vec<u8> {
    let mut info = vec![0, size as u8, (6 + name.len()) as u8];
    info.extend(b"tls13 ");
    info.extend(name);
    info.push(context.len() as u8);
    info.extend(context);
    info.push(1);
    let mut out = hmac(bits, key, &info);
    out.truncate(size);
    out
}
pub(super) fn derive(bits: usize, key: &[u8], name: &[u8], messages: &[u8]) -> Vec<u8> {
    label(bits, key, name, &hash(bits, messages), bits / 8)
}

/// The pseudorandom function of TLS 1.2 (RFC 5246 section 5).
pub(super) fn prf(bits: usize, secret: &[u8], name: &[u8], seed: &[u8], size: usize) -> Vec<u8> {
    let seed = [name, seed].concat();
    let mut a = seed.clone();
    let mut out = Vec::new();
    while out.len() < size {
        a = hmac(bits, secret, &a);
        out.extend(hmac(bits, secret, &[&a[..], &seed].concat()));
    }
    out.truncate(size);
    out
}

pub(super) enum Cipher {
    Aes(aes::Aes),
    ChaCha([u8; 32]),
    /// This makes and reads whole records of TLS 1.2, and has no tags.
    Cbc(Cbc),
}
impl Cipher {
    pub(super) fn new(kind: Kind, key: &[u8]) -> Self {
        match kind {
            Kind::ChaCha => Self::ChaCha(key.try_into().unwrap()),
            _ => Self::Aes(aes::Aes::new(key)),
        }
    }
    fn xor(&self, nonce: &[u8; 12], data: &mut [u8]) {
        match self {
            Self::ChaCha(key) => chacha::chacha20_xor(key, 1, nonce, data),
            Self::Aes(c) => {
                for (i, chunk) in data.chunks_mut(64).enumerate() {
                    let mut blocks = [[0; 16]; 4];
                    for (j, b) in blocks.iter_mut().enumerate() {
                        b[..12].copy_from_slice(nonce);
                        b[12..].copy_from_slice(&((i * 4 + j + 2) as u32).to_be_bytes());
                    }
                    c.encrypt_blocks(&mut blocks);
                    for (b, k) in chunk.iter_mut().zip(blocks.into_iter().flatten()) {
                        *b ^= k
                    }
                }
            }
            Self::Cbc(_) => {}
        }
    }
    fn tag(&self, nonce: &[u8; 12], aad: &[u8], data: &[u8]) -> [u8; 16] {
        match self {
            Self::ChaCha(key) => {
                let otk = chacha::chacha20_block(key, 0, nonce);
                let mut mac = Vec::new();
                for input in [aad, data] {
                    mac.extend(input);
                    mac.resize(mac.len().next_multiple_of(16), 0);
                }
                for input in [aad, data] {
                    mac.extend((input.len() as u64).to_le_bytes())
                }
                poly1305::poly1305(otk[..32].try_into().unwrap(), &mac)
            }
            Self::Aes(c) => {
                let mut h = [0; 16];
                c.encrypt_block(&mut h);
                let mut block = [0; 16];
                block[..12].copy_from_slice(nonce);
                block[15] = 1;
                c.encrypt_block(&mut block);
                for (b, g) in block.iter_mut().zip(aes::ghash(&h, aad, data)) {
                    *b ^= g
                }
                block
            }
            Self::Cbc(_) => [0; 16],
        }
    }
    pub(super) fn seal(&self, nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> [u8; 16] {
        self.xor(nonce, data);
        self.tag(nonce, aad, data)
    }
    /// Check the tag that follows the data, and decrypt what is before it.
    fn open(&self, nonce: &[u8; 12], aad: &[u8], data: &mut Vec<u8>) -> io::Result<()> {
        let n = data
            .len()
            .checked_sub(16)
            .ok_or_else(|| invalid("short TLS record"))?;
        if !ct_eq(&self.tag(nonce, aad, &data[..n]), &data[n..]) {
            return Err(invalid("TLS authentication failed"));
        }
        data.truncate(n);
        self.xor(nonce, data);
        Ok(())
    }
}

/// RFC 8446 section 5.5 limits AES-GCM to 2^24.5 full records.
const WORN: u64 = 1 << 24;

/// One direction of a connection.
pub(super) struct Traffic {
    pub(super) suite: Suite,
    /// What the next keys come from. TLS 1.2 has none, and keeps its keys.
    pub(super) secret: Option<Vec<u8>>,
    iv: Vec<u8>,
    cipher: Cipher,
    seq: u64,
    /// Who hears what goes through.
    pub(super) watch: Option<Arc<dyn Watch>>,
}
/// Read a record, whose header `heard` gets first.
pub(super) fn frame(
    r: &mut impl Read,
    heard: impl FnOnce(&[u8]),
) -> io::Result<([u8; 5], Vec<u8>)> {
    let mut header = [0; 5];
    r.read_exact(&mut header)?;
    heard(&header);
    // Something else than TLS answers, whose length would mean nothing. It can
    // go silent after a greeting that this would take for the length of a record.
    if !(20..=24).contains(&header[0]) || header[1] != 3 {
        return Err(Fault::Foreign.into());
    }
    let len = u16::from_be_bytes([header[3], header[4]]) as usize;
    // TLS 1.2 allows the most (RFC 5246 section 6.2.3).
    ensure(len <= 18432 && len > 0)?;
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    Ok((header, body))
}
impl Traffic {
    pub(super) fn new(suite: Suite, secret: Vec<u8>) -> Self {
        let bits = suite.bits;
        let key = label(bits, &secret, b"key", &[], suite.kind.key());
        Self {
            suite,
            iv: label(bits, &secret, b"iv", &[], 12),
            cipher: Cipher::new(suite.kind, &key),
            secret: Some(secret),
            seq: 0,
            watch: None,
        }
    }
    /// The same keys, whose records this one hears of.
    pub(super) fn heard(mut self, watch: &Option<Arc<dyn Watch>>) -> Self {
        self.watch.clone_from(watch);
        self
    }
    /// The client's and the server's keys of TLS 1.2 (RFC 5246 section 6.3).
    /// `outside` is whether an HMAC is over what is encrypted (RFC 7366).
    pub(super) fn older(
        suite: Suite,
        master: &[u8],
        randoms: &[u8],
        outside: bool,
    ) -> (Self, Self) {
        let (key, mac) = (suite.kind.key(), suite.mac / 8);
        let salt = if mac > 0 { 0 } else { suite.kind.salt() };
        let size = 2 * (mac + key + salt);
        let block = prf(suite.bits, master, b"key expansion", randoms, size);
        let (macs, keys) = block.split_at(2 * mac);
        let (keys, salts) = keys.split_at(2 * key);
        let side = |n: usize| {
            let (mac, key) = (&macs[n * mac..][..mac], &keys[n * key..][..key]);
            let cipher = match suite.mac {
                0 => Cipher::new(suite.kind, key),
                bits => Cipher::Cbc(Cbc::new(key, mac, bits, outside)),
            };
            Self {
                suite,
                secret: None,
                iv: salts[n * salt..][..salt].to_vec(),
                cipher,
                seq: 0,
                watch: None,
            }
        };
        (side(0), side(1))
    }
    pub(super) fn update(&mut self) {
        if let Some(secret) = &self.secret {
            let bits = self.suite.bits;
            let next = label(bits, secret, b"traffic upd", &[], bits / 8);
            *self = Self::new(self.suite, next).heard(&self.watch)
        }
    }
    pub(super) fn tell(&self, out: bool, piece: Piece, data: &[u8]) {
        let modern = self.secret.is_some();
        let version = if modern {
            Version::Tls13
        } else {
            Version::Tls12
        };
        if let Some(watch) = &self.watch {
            watch.piece(out, version, piece, data);
        }
    }
    /// Send a handshake message, in records of its own.
    pub(super) fn say(&mut self, w: &mut impl Write, message: &[u8]) -> io::Result<()> {
        for part in message.chunks(16384) {
            self.send(w, 22, part)?;
        }
        self.tell(true, Piece::Message, message);
        Ok(())
    }
    /// Whether a record with this header can be one of the server's, sealed
    /// with these keys (RFC 8446 section 5.2, and RFC 5246 section 6.2.3).
    pub(super) fn fits(&self, header: &[u8]) -> bool {
        let size = usize::from(u16::from_be_bytes([header[3], header[4]]));
        if self.secret.is_some() {
            return header[..3] == [23, 3, 3] && (17..=16401).contains(&size);
        }
        if let Cipher::Cbc(cbc) = &self.cipher {
            return header[1..3] == [3, 3] && cbc.fits(size);
        }
        let front = self.explicit();
        header[1..3] == [3, 3] && (front + 16..=front + 16400).contains(&size)
    }
    /// Whether these keys have sealed enough records.
    pub(super) fn worn(&self) -> bool {
        self.seq >= WORN
    }
    pub(super) fn finished(&self, messages: &[u8]) -> Vec<u8> {
        let secret = self.secret.as_deref().unwrap_or_default();
        finish(self.suite.bits, secret, messages)
    }
    /// The nonce of the next record, and what precedes its data in TLS 1.2.
    fn nonce(&mut self) -> io::Result<([u8; 12], [u8; 8])> {
        let count = self.seq.to_be_bytes();
        let mut nonce = [0; 12];
        nonce[..self.iv.len()].copy_from_slice(&self.iv);
        for (b, n) in nonce[4..].iter_mut().zip(count) {
            *b ^= n;
        }
        self.seq = self
            .seq
            .checked_add(1)
            .ok_or_else(|| invalid("too many TLS records"))?;
        Ok((nonce, count))
    }
    /// The bytes at the front of a TLS 1.2 record that hold part of a nonce.
    fn explicit(&self) -> usize {
        12 - self.iv.len()
    }
    pub(super) fn send(&mut self, w: &mut impl Write, kind: u8, plain: &[u8]) -> io::Result<()> {
        // The last record under worn keys asks for new ones, which TLS 1.2
        // cannot do.
        ensure(plain.len() <= 16384 && self.seq <= WORN)?;
        let (nonce, count) = self.nonce()?;
        let mut data = plain.to_vec();
        let mut out;
        if self.secret.is_some() {
            data.push(kind);
            out = vec![23, 3, 3];
            out.extend(((data.len() + 16) as u16).to_be_bytes());
            let tag = self.cipher.seal(&nonce, &out, &mut data);
            out.extend(&data);
            out.extend(tag);
        } else if let Cipher::Cbc(cbc) = &self.cipher {
            let data = cbc.seal(count, kind, plain)?;
            out = vec![kind, 3, 3];
            out.extend(sized(2, &data));
        } else {
            let tag = self
                .cipher
                .seal(&nonce, &associated(count, kind, data.len()), &mut data);
            let front = &count[..self.explicit()];
            out = vec![kind, 3, 3];
            out.extend(((front.len() + data.len() + 16) as u16).to_be_bytes());
            out.extend(front);
            out.extend(&data);
            out.extend(tag);
        }
        self.tell(true, Piece::Header, &out[..5]);
        if self.secret.is_some() {
            self.tell(true, Piece::Kind, &[kind]);
        }
        if kind == 21 {
            self.tell(true, Piece::Alert, plain);
        }
        // One write for each record, so none waits for an acknowledgment.
        w.write_all(&out)?;
        w.flush()
    }
    pub(super) fn recv(&mut self, r: &mut impl Read, handshake: bool) -> io::Result<(u8, Vec<u8>)> {
        let (kind, data) = self.receive(r, handshake)?;
        if kind == 21 {
            self.tell(false, Piece::Alert, &data);
        }
        Ok((kind, data))
    }
    fn receive(&mut self, r: &mut impl Read, handshake: bool) -> io::Result<(u8, Vec<u8>)> {
        loop {
            let (hdr, mut data) = frame(r, |own| self.tell(false, Piece::Header, own))?;
            if self.secret.is_none() {
                return self.recv_older(hdr, data);
            }
            if handshake && hdr[0] == 20 && data == [1] {
                self.tell(false, Piece::Change, &data);
                continue;
            }
            // A server that gives up before it has keys sends a plain alert.
            if handshake && hdr[0] == 21 && data.len() == 2 {
                return Ok((21, data));
            }
            ensure(self.fits(&hdr))?;
            let (nonce, _) = self.nonce()?;
            self.cipher.open(&nonce, &hdr, &mut data)?;
            while data.last() == Some(&0) {
                data.pop();
            }
            let kind = data
                .pop()
                .ok_or_else(|| invalid("missing TLS content type"))?;
            self.tell(false, Piece::Kind, &[kind]);
            return Ok((kind, data));
        }
    }
    fn recv_older(&mut self, hdr: [u8; 5], mut data: Vec<u8>) -> io::Result<(u8, Vec<u8>)> {
        let front = self.explicit();
        ensure(self.fits(&hdr))?;
        let (mut nonce, count) = self.nonce()?;
        if let Cipher::Cbc(cbc) = &self.cipher {
            let data = cbc.open(count, hdr[0], data)?;
            ensure(data.len() <= 16384)?;
            return Ok((hdr[0], data));
        }
        if front > 0 {
            // The server chooses this part (RFC 5288 section 3).
            nonce[4..].copy_from_slice(&data[..front]);
            data.drain(..front);
        }
        let aad = associated(count, hdr[0], data.len() - 16);
        self.cipher.open(&nonce, &aad, &mut data)?;
        Ok((hdr[0], data))
    }
}
/// The associated data of a TLS 1.2 record (RFC 5246 section 6.2.3.3).
pub(super) fn associated(count: [u8; 8], kind: u8, size: usize) -> Vec<u8> {
    let mut out = count.to_vec();
    out.extend([kind, 3, 3]);
    out.extend((size as u16).to_be_bytes());
    out
}
