//! The record layers of TLS 1.3 (RFC 8446 sections 5 and 7) and of TLS 1.2
//! with AEAD ciphers (RFC 5246 section 6.2.3.3, RFC 5288, and RFC 7905) or CBC, and
//! those of TLS 1.1 and 1.0, which have CBC alone (RFC 4346 and RFC 2246).
//! The inputs are at most one TLS record.
use super::cbc::Cbc;
use super::wait::fill;
use super::*;
use std::ops::Range;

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
    pub(super) version: Version,
}
impl Suite {
    /// The same as this version of TLS has it, if it does. Those before 1.2 have only the suites
    /// with SHA-1, and the same two hashes for all that has to do with keys.
    pub(super) fn under(self, version: Version) -> Option<Self> {
        if version == self.version {
            return Some(self);
        }
        let fits = version < Version::Tls12 && self.mac == 160;
        fits.then_some(Self {
            version,
            bits: PAIR,
            ..self
        })
    }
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
    /// AES again, in the mode of RFC 6655.
    Ccm128,
    Ccm256,
    /// The same with tags of 8 bytes. These and Camellia go out only by name.
    Short128,
    Short256,
    Camellia128,
    Camellia256,
}
impl Kind {
    pub(super) fn key(self) -> usize {
        match self {
            Self::Aes128 | Self::Ccm128 | Self::Short128 | Self::Camellia128 => 16,
            _ => 32,
        }
    }
    pub(super) fn ccm(self) -> bool {
        matches!(self, Self::Ccm128 | Self::Ccm256) || self.tag() == 8
    }
    pub(super) fn camellia(self) -> bool {
        matches!(self, Self::Camellia128 | Self::Camellia256)
    }
    /// The bytes of the tag of a record, with an AEAD.
    pub(super) fn tag(self) -> usize {
        match self {
            Self::Short128 | Self::Short256 => 8,
            _ => 16,
        }
    }
    /// Whether it is for a user who names it, and never for one who names a group of ciphers.
    pub(super) fn rare(self) -> bool {
        self.camellia() || self.tag() == 8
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
    let own = aead(id, kind, bits, By::Apart);
    Suite {
        version: Version::Tls13,
        ..own
    }
}
const fn aead(id: u16, kind: Kind, bits: usize, by: By) -> Suite {
    Suite {
        id,
        kind,
        bits,
        mac: 0,
        by,
        version: Version::Tls12,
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
        version: Version::Tls12,
    }
}
pub(super) const AES: Suite = suite(0x1301, Kind::Aes128, 256);
/// The TLS 1.3 suites (RFC 8446 appendix B.4), in the order of preference.
pub(super) const MODERN: [Suite; 5] = [
    suite(0x1302, Kind::Aes256, 384),
    suite(0x1303, Kind::ChaCha, 256),
    AES,
    suite(0x1304, Kind::Ccm128, 256),
    suite(0x1305, Kind::Short128, 256),
];
/// The TLS 1.2 suites (RFC 5246 appendix A.5, RFC 5288, RFC 5289, RFC 6655, RFC 7251,
/// RFC 7905, and RFC 8422 section 6). First comes what keeps past connections closed, and then
/// CBC and the server's own key. At the end are those that only a user who names them gets, with
/// short tags and with Camellia (RFC 5932 and RFC 6367).
pub(super) const OLDER: [Suite; 55] = [
    aead(0xc02c, Kind::Aes256, 384, By::Ecdsa),
    aead(0xc030, Kind::Aes256, 384, By::Curve),
    aead(0x009f, Kind::Aes256, 384, By::Field),
    aead(0xcca9, Kind::ChaCha, 256, By::Ecdsa),
    aead(0xcca8, Kind::ChaCha, 256, By::Curve),
    aead(0xccaa, Kind::ChaCha, 256, By::Field),
    aead(0xc02b, Kind::Aes128, 256, By::Ecdsa),
    aead(0xc02f, Kind::Aes128, 256, By::Curve),
    aead(0x009e, Kind::Aes128, 256, By::Field),
    aead(0xc0ad, Kind::Ccm256, 256, By::Ecdsa),
    aead(0xc09f, Kind::Ccm256, 256, By::Field),
    aead(0xc0ac, Kind::Ccm128, 256, By::Ecdsa),
    aead(0xc09e, Kind::Ccm128, 256, By::Field),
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
    aead(0xc09d, Kind::Ccm256, 256, By::Rsa),
    aead(0xc09c, Kind::Ccm128, 256, By::Rsa),
    cbc(0x003d, Kind::Aes256, 256, By::Rsa),
    cbc(0x003c, Kind::Aes128, 256, By::Rsa),
    cbc(0x0035, Kind::Aes256, 160, By::Rsa),
    cbc(0x002f, Kind::Aes128, 160, By::Rsa),
    cbc(0xc021, Kind::Aes256, 160, By::PasswordRsa),
    cbc(0xc020, Kind::Aes256, 160, By::Password),
    cbc(0xc01e, Kind::Aes128, 160, By::PasswordRsa),
    cbc(0xc01d, Kind::Aes128, 160, By::Password),
    aead(0xc0af, Kind::Short256, 256, By::Ecdsa),
    aead(0xc0ae, Kind::Short128, 256, By::Ecdsa),
    aead(0xc0a3, Kind::Short256, 256, By::Field),
    aead(0xc0a2, Kind::Short128, 256, By::Field),
    aead(0xc0a1, Kind::Short256, 256, By::Rsa),
    aead(0xc0a0, Kind::Short128, 256, By::Rsa),
    cbc(0xc073, Kind::Camellia256, 384, By::Ecdsa),
    cbc(0xc077, Kind::Camellia256, 384, By::Curve),
    cbc(0x00c4, Kind::Camellia256, 256, By::Field),
    cbc(0xc072, Kind::Camellia128, 256, By::Ecdsa),
    cbc(0xc076, Kind::Camellia128, 256, By::Curve),
    cbc(0x00be, Kind::Camellia128, 256, By::Field),
    cbc(0x0088, Kind::Camellia256, 160, By::Field),
    cbc(0x0045, Kind::Camellia128, 160, By::Field),
    cbc(0x00c0, Kind::Camellia256, 256, By::Rsa),
    cbc(0x00ba, Kind::Camellia128, 256, By::Rsa),
    cbc(0x0084, Kind::Camellia256, 160, By::Rsa),
    cbc(0x0041, Kind::Camellia128, 160, By::Rsa),
];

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

/// The pseudorandom function of TLS 1.2 (RFC 5246 section 5), or the older one, which combines
/// one of MD5 with one of SHA-1, each with a half of the secret (RFC 2246 section 5).
pub(super) fn prf(bits: usize, secret: &[u8], name: &[u8], seed: &[u8], size: usize) -> Vec<u8> {
    if bits == PAIR {
        // With an odd size, both have the byte in the middle.
        let half = secret.len().div_ceil(2);
        let mut out = prf(128, &secret[..half], name, seed, size);
        let other = prf(160, &secret[secret.len() - half..], name, seed, size);
        out.iter_mut().zip(other).for_each(|(a, b)| *a ^= b);
        return out;
    }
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
    Aes(gcm::Gcm),
    Ccm(ccm::Ccm),
    ChaCha([u8; 32]),
    /// This makes and reads whole records of TLS up to 1.2, and has no tags.
    Cbc(Cbc),
    /// Nothing at all, for the side of a handshake whose records DTLS seals.
    Bare,
}
impl Cipher {
    pub(super) fn new(kind: Kind, key: &[u8]) -> Self {
        match kind {
            Kind::ChaCha => Self::ChaCha(key.try_into().unwrap()),
            _ if kind.ccm() => Self::Ccm(ccm::Ccm::new(aes::Aes::new(key), kind.tag())),
            _ => Self::Aes(gcm::Gcm::new(aes::Aes::new(key))),
        }
    }
    /// The result begins with the tag.
    pub(super) fn seal(&self, nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> [u8; 16] {
        match self {
            Self::ChaCha(key) => chacha::seal(key, nonce, aad, data),
            Self::Aes(gcm) => gcm.seal(nonce, aad, data),
            Self::Ccm(ccm) => ccm.seal(nonce, aad, data),
            Self::Cbc(_) | Self::Bare => [0; 16],
        }
    }
    /// Check the tag that follows the data, and decrypt what is before it. The
    /// result is its size.
    pub(super) fn open(&self, nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> io::Result<usize> {
        let size = match self {
            Self::Ccm(ccm) => ccm.size(),
            _ => 16,
        };
        let at = data.len().checked_sub(size);
        let at = at.ok_or_else(|| invalid("short TLS record"))?;
        let (data, tag) = data.split_at_mut(at);
        let good = match self {
            Self::ChaCha(key) => chacha::open(key, nonce, aad, data, tag),
            Self::Aes(gcm) => gcm.open(nonce, aad, data, tag),
            Self::Ccm(ccm) => ccm.open(nonce, aad, data, tag),
            Self::Cbc(_) | Self::Bare => false,
        };
        match good {
            true => Ok(data.len()),
            false => Err(invalid("TLS authentication failed")),
        }
    }
}

/// The version of DTLS 1.2 (RFC 6347 section 4.1).
pub(super) const DATAGRAMS: [u8; 2] = [0xfe, 0xfd];
/// RFC 8446 section 5.5 limits AES-GCM to 2^24.5 full records.
const WORN: u64 = 1 << 24;

/// One direction of a connection.
pub(super) struct Traffic {
    pub(super) suite: Suite,
    /// What the next keys come from. TLS up to 1.2 has none, and keeps its keys.
    pub(super) secret: Option<Vec<u8>>,
    iv: Vec<u8>,
    cipher: Cipher,
    /// The version in the header of a record up to TLS 1.2.
    wire: [u8; 2],
    seq: u64,
    /// The memory of the last record that went out, for the next one.
    spare: Vec<u8>,
    /// Who hears what goes through.
    pub(super) watch: Option<Arc<dyn Watch>>,
}
/// Read a record, whose header `heard` gets first.
pub(super) async fn frame(
    r: &mut impl Read,
    heard: impl FnOnce(&[u8]),
) -> io::Result<([u8; 5], Vec<u8>)> {
    let mut header = [0; 5];
    fill(r, &mut header).await?;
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
    fill(r, &mut body).await?;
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
            wire: [3, 3],
            secret: Some(secret),
            seq: 0,
            spare: Vec::new(),
            watch: None,
        }
    }
    /// The same keys, whose records this one hears of.
    pub(super) fn heard(mut self, watch: &Option<Arc<dyn Watch>>) -> Self {
        self.watch.clone_from(watch);
        self
    }
    /// The client's and the server's keys of TLS up to 1.2 (RFC 5246 section 6.3).
    /// `outside` is whether an HMAC is over what is encrypted (RFC 7366).
    pub(super) fn older(
        suite: Suite,
        master: &[u8],
        randoms: &[u8],
        outside: bool,
    ) -> (Self, Self) {
        let (key, mac) = (suite.kind.key(), suite.mac / 8);
        // The first vector of TLS 1.0 comes from the keys, and later ones do not
        // (RFC 2246 section 6.3 and RFC 4346 section 6.3).
        let chained = suite.version == Version::Tls10;
        let salt = match mac {
            0 => suite.kind.salt(),
            _ if chained => 16,
            _ => 0,
        };
        let size = 2 * (mac + key + salt);
        let block = prf(suite.bits, master, b"key expansion", randoms, size);
        let (macs, keys) = block.split_at(2 * mac);
        let (keys, salts) = keys.split_at(2 * key);
        let side = |n: usize| {
            let (mac, key) = (&macs[n * mac..][..mac], &keys[n * key..][..key]);
            let iv = &salts[n * salt..][..salt];
            let cipher = match suite.mac {
                0 => Cipher::new(suite.kind, key),
                _ => Cipher::Cbc(Cbc::new(suite, key, mac, iv, outside)),
            };
            Self {
                suite,
                secret: None,
                iv: if mac.is_empty() {
                    iv.to_vec()
                } else {
                    Vec::new()
                },
                cipher,
                wire: [3, suite.version.minor()],
                seq: 0,
                spare: Vec::new(),
                watch: None,
            }
        };
        (side(0), side(1))
    }
    /// The same keys for DTLS 1.2, whose records have a version of their own (RFC 6347 section 4.1).
    pub(super) fn over_datagrams(mut self) -> Self {
        self.wire = DATAGRAMS;
        if let Cipher::Cbc(cbc) = &mut self.cipher {
            cbc.wire = DATAGRAMS;
        }
        self
    }
    /// What stands in for the keys of a side whose records DTLS seals and opens.
    pub(super) fn bare(suite: Suite) -> Self {
        Self {
            suite,
            secret: None,
            iv: Vec::new(),
            cipher: Cipher::Bare,
            wire: [3, 3],
            seq: 0,
            spare: Vec::new(),
            watch: None,
        }
    }
    /// Seal a record that goes into a datagram. COUNT is its epoch and its number (RFC 6347
    /// section 4.1.2.1). OUT has room that is used again.
    pub(super) fn datagram(
        &mut self,
        count: u64,
        kind: u8,
        plain: &[u8],
        mut out: Vec<u8>,
    ) -> io::Result<Vec<u8>> {
        ensure(plain.len() <= 16384)?;
        self.seq = count;
        out.clear();
        self.one(&mut out, kind, plain)?;
        out.splice(3..3, count.to_be_bytes());
        Ok(out)
    }
    /// Open a record of a datagram, without its header, and tell where its data is.
    pub(super) fn undone(
        &mut self,
        count: u64,
        kind: u8,
        data: &mut [u8],
    ) -> io::Result<Range<usize>> {
        self.seq = count;
        let [high, low] = (data.len() as u16).to_be_bytes();
        let header = [kind, self.wire[0], self.wire[1], high, low];
        self.opened(header, data).map(|(_, own)| own)
    }
    pub(super) fn secret(&self) -> &[u8] {
        self.secret.as_deref().unwrap_or_default()
    }
    pub(super) fn update(&mut self) {
        if let Some(secret) = &self.secret {
            let bits = self.suite.bits;
            let next = label(bits, secret, b"traffic upd", &[], bits / 8);
            *self = Self::new(self.suite, next).heard(&self.watch)
        }
    }
    pub(super) fn tell(&self, out: bool, piece: Piece, data: &[u8]) {
        if let Some(watch) = &self.watch {
            watch.piece(out, self.suite.version, piece, data);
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
        let tag = self.suite.kind.tag();
        if self.secret.is_some() {
            return header[..3] == [23, 3, 3] && (1 + tag..=16385 + tag).contains(&size);
        }
        let same = header[1..3] == self.wire;
        match &self.cipher {
            Cipher::Cbc(cbc) => return same && cbc.fits(size),
            Cipher::Bare => return same && (1..=16384).contains(&size),
            _ => {}
        }
        let least = self.explicit() + tag;
        same && (least..=least + 16384).contains(&size)
    }
    /// Whether these keys have sealed enough records.
    pub(super) fn worn(&self) -> bool {
        self.seq >= WORN
    }
    pub(super) fn finished(&self, messages: &[u8]) -> Vec<u8> {
        let secret = self.secret.as_deref().unwrap_or_default();
        finish(self.suite.bits, secret, messages)
    }
    /// Take the last record for one that these keys did not seal.
    pub(super) fn again(&mut self) {
        self.seq = self.seq.saturating_sub(1);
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
        if let Cipher::Bare = self.cipher {
            // It goes to `dtls`, which waits for a flush.
            ensure(plain.len() <= 16384)?;
            let [high, low] = (plain.len() as u16).to_be_bytes();
            w.write_all(&[kind, 3, 3, high, low])?;
            w.write_all(plain)?;
            return w.flush();
        }
        let mut out = std::mem::take(&mut self.spare);
        out.clear();
        self.put(&mut out, kind, plain)?;
        // One write for each record, so none waits for an acknowledgment.
        let written = w.write_all(&out);
        self.spare = out;
        written?;
        w.flush()
    }
    /// Put a record behind what is there already.
    pub(super) fn put(&mut self, out: &mut Vec<u8>, kind: u8, plain: &[u8]) -> io::Result<()> {
        // Whoever sees the end of the last record knows the first vector of the next one in TLS
        // 1.0, and could test a guess with text that goes out right behind it. A record with one
        // byte before the others makes that vector one that nobody can know.
        let two = kind == 23 && plain.len() > 1 && self.suite.version == Version::Tls10;
        // The last record under worn keys asks for new ones, which TLS 1.2
        // cannot do.
        ensure(plain.len() <= 16384 && self.seq + u64::from(two) <= WORN)?;
        if two {
            let (first, rest) = plain.split_at(1);
            self.one(out, kind, first)?;
            return self.one(out, kind, rest);
        }
        self.one(out, kind, plain)
    }
    /// The same for what goes into a single record.
    fn one(&mut self, out: &mut Vec<u8>, kind: u8, plain: &[u8]) -> io::Result<()> {
        if let Cipher::Bare = self.cipher {
            out.extend([kind, 3, 3]);
            out.extend((plain.len() as u16).to_be_bytes());
            out.extend(plain);
            return Ok(());
        }
        let (nonce, count) = self.nonce()?;
        let [major, minor] = self.wire;
        let tag = self.suite.kind.tag();
        let start = out.len();
        // Moving to a larger buffer later would leave the plain bytes in the old one.
        out.reserve(plain.len() + 64);
        if self.secret.is_some() {
            out.extend([23, 3, 3]);
            out.extend(((plain.len() + 1 + tag) as u16).to_be_bytes());
            out.extend(plain);
            out.push(kind);
            let (head, data) = out[start..].split_at_mut(5);
            let own = self.cipher.seal(&nonce, head, data);
            out.extend(&own[..tag]);
        } else if let Cipher::Cbc(cbc) = &mut self.cipher {
            let data = cbc.seal(count, kind, plain)?;
            out.extend([kind, major, minor]);
            out.extend(sized(2, &data));
        } else {
            let front = &count[..self.explicit()];
            out.extend([kind, major, minor]);
            out.extend(((front.len() + plain.len() + tag) as u16).to_be_bytes());
            out.extend(front);
            out.extend(plain);
            let aad = associated(count, [kind, major, minor], plain.len());
            let data = &mut out[start + 5 + front.len()..];
            let own = self.cipher.seal(&nonce, &aad, data);
            out.extend(&own[..tag]);
        }
        self.tell(true, Piece::Header, &out[start..start + 5]);
        if self.secret.is_some() {
            self.tell(true, Piece::Kind, &[kind]);
        }
        if kind == 21 {
            self.tell(true, Piece::Alert, plain);
        }
        Ok(())
    }
    pub(super) async fn recv(
        &mut self,
        r: &mut impl Read,
        handshake: bool,
    ) -> io::Result<(u8, Vec<u8>)> {
        let (kind, data) = self.receive(r, handshake).await?;
        if kind == 21 {
            self.tell(false, Piece::Alert, &data);
        }
        Ok((kind, data))
    }
    async fn receive(&mut self, r: &mut impl Read, handshake: bool) -> io::Result<(u8, Vec<u8>)> {
        loop {
            let (hdr, mut data) = frame(r, |own| self.tell(false, Piece::Header, own)).await?;
            let handshake = handshake && self.secret.is_some();
            if handshake && hdr[0] == 20 && data == [1] {
                self.tell(false, Piece::Change, &data);
                continue;
            }
            // A server that gives up before it has keys sends a plain alert.
            if handshake && hdr[0] == 21 && data.len() == 2 {
                return Ok((21, data));
            }
            let (kind, own) = self.opened(hdr, &mut data)?;
            data.truncate(own.end);
            data.drain(..own.start);
            return Ok((kind, data));
        }
    }
    /// Decrypt the body of a record in place. The result is the kind of its
    /// content and where that is.
    pub(super) fn opened(
        &mut self,
        hdr: [u8; 5],
        data: &mut [u8],
    ) -> io::Result<(u8, Range<usize>)> {
        ensure(self.fits(&hdr) && usize::from(u16::from_be_bytes([hdr[3], hdr[4]])) == data.len())?;
        if let Cipher::Bare = self.cipher {
            return Ok((hdr[0], 0..data.len()));
        }
        let front = self.explicit();
        let (mut nonce, count) = self.nonce()?;
        if self.secret.is_some() {
            let size = self.cipher.open(&nonce, &hdr, data)?;
            // Zeros can follow the kind (RFC 8446 section 5.4).
            let end = data[..size].iter().rposition(|b| *b != 0);
            let end = end.ok_or_else(|| invalid("missing TLS content type"))?;
            self.tell(false, Piece::Kind, &data[end..=end]);
            return Ok((data[end], 0..end));
        }
        if let Cipher::Cbc(cbc) = &mut self.cipher {
            let size = cbc.open(count, hdr[0], data)?;
            ensure(size <= 16384)?;
            return Ok((hdr[0], 0..size));
        }
        if front > 0 {
            // The server chooses this part (RFC 5288 section 3).
            nonce[4..].copy_from_slice(&data[..front]);
        }
        let data = &mut data[front..];
        let head = [hdr[0], hdr[1], hdr[2]];
        let aad = associated(count, head, data.len() - self.suite.kind.tag());
        let size = self.cipher.open(&nonce, &aad, data)?;
        Ok((hdr[0], front..front + size))
    }
}
/// The associated data of a record up to TLS 1.2, from its kind and its version on (RFC 5246
/// section 6.2.3.3).
pub(super) fn associated(count: [u8; 8], head: [u8; 3], size: usize) -> Vec<u8> {
    let mut out = count.to_vec();
    out.extend(head);
    out.extend((size as u16).to_be_bytes());
    out
}

/// One byte goes ahead of the rest in TLS 1.0, and all of the rest is one record.
#[test]
fn a_full_record_becomes_two() {
    let suite = OLDER.into_iter().find(|suite| suite.id == 0xc00a).unwrap();
    for (version, count) in [(Version::Tls10, 2), (Version::Tls11, 1)] {
        let suite = suite.under(version).unwrap();
        let new = || Traffic::older(suite, &[1; 48], &[2; 64], false).0;
        let (mut tx, mut rx) = (new(), new());
        let plain: Vec<u8> = (0..16384).map(|i| i as u8).collect();
        let mut out = Vec::new();
        tx.put(&mut out, 23, &plain).unwrap();
        let (mut raw, mut got) = (&out[..], Vec::new());
        while !raw.is_empty() {
            let (kind, part) = super::wait::now(rx.recv(&mut raw, false)).unwrap();
            assert_eq!(kind, 23);
            got.extend(part);
        }
        assert_eq!((tx.seq, rx.seq), (count, count), "{version:?}");
        assert!(got == plain);
        // Where the keys can seal one more record, there is no room for two.
        tx.seq = WORN;
        assert_eq!(tx.put(&mut out, 23, &plain).is_ok(), count == 1);
    }
}
