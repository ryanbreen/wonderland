//! What opens a private key that has a password: the key derivations of PKCS #5
//! (RFC 8018), scrypt (RFC 7914), PKCS #12 (RFC 7292 appendix B), and the older
//! PEM format, with the ciphers that go with them. A file says how much work a
//! password takes, which is limited here.
use super::der::{integer, sequence, value, Der};
use super::{aes::Aes, ct_eq, des::Triple, rc2::Rc2};
use std::collections::HashMap;

/// The most rounds of hashing for one key. Common programs use up to 600,000.
const ROUNDS: u32 = 10_000_000;
/// The most for a whole file, which can have many keys: a package has at least one for its code,
/// one for its certificates, and one for the private key.
const WORK: u64 = 4 * ROUNDS as u64;
/// The most memory for scrypt, which is that of the reference.
const MEMORY: usize = 32 << 20;

/// Why a file with a password is of no use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shut {
    /// The password does not open it.
    Password,
    /// The password does not fit the code that protects a package.
    Seal,
    /// A cipher or a hash that is unknown here, or no longer safe.
    Unsupported,
    /// Not in the form that the standards give it.
    Broken,
    /// A package without a key, or without the certificate of its key.
    Missing,
}
impl std::fmt::Display for Shut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Password | Self::Seal => "the password is wrong",
            Self::Unsupported => "the encryption is unsupported",
            Self::Broken => "the file is not a package",
            Self::Missing => "the package has no certificate with its key",
        })
    }
}
impl std::error::Error for Shut {}
pub type Opened<T> = Result<T, Shut>;

/// A hash.
#[derive(Clone, Copy)]
#[derive(Debug, PartialEq, Eq)]
pub enum Hash {
    Md5,
    Sha1,
    Sha2(usize),
}
impl Hash {
    /// The hash of an object identifier.
    pub fn named(oid: &[u8]) -> Option<Self> {
        Some(match oid {
            b"\x2b\x0e\x03\x02\x1a" => Self::Sha1,
            [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, n @ 1..=4] => {
                Self::Sha2([256, 384, 512, 224][usize::from(*n) - 1])
            }
            _ => return None,
        })
    }
    /// The hash of an HMAC (RFC 8018 appendix B.1).
    fn keyed(oid: &[u8]) -> Option<Self> {
        let n = oid.strip_prefix(b"\x2a\x86\x48\x86\xf7\x0d\x02")?;
        Some(match n {
            [7] => Self::Sha1,
            [n @ 8..=11] => Self::Sha2([224, 256, 384, 512][usize::from(*n) - 8]),
            _ => return None,
        })
    }
    fn block(self) -> usize {
        match self {
            Self::Sha2(384 | 512) => 128,
            _ => 64,
        }
    }
    /// How many bytes it gives.
    fn size(self) -> usize {
        match self {
            Self::Md5 => 16,
            Self::Sha1 => 20,
            Self::Sha2(bits) => bits / 8,
        }
    }
    fn of(self, parts: &[&[u8]]) -> Vec<u8> {
        let hash = match self {
            Self::Md5 => bu_hash::new("md5", None),
            Self::Sha1 => bu_hash::new("sha1", None),
            Self::Sha2(bits) => bu_hash::new("sha2", Some(bits)),
        };
        let mut hash = hash.expect("each of these exists");
        parts.iter().for_each(|part| hash.update(part));
        hash.finish()
    }
    /// HMAC (RFC 2104).
    pub fn mac(self, key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
        let mut own = key.to_vec();
        if own.len() > self.block() {
            own = self.of(&[key]);
        }
        own.resize(self.block(), 0);
        let pad = |with: u8| own.iter().map(|b| b ^ with).collect::<Vec<u8>>();
        let (mut one, mut two) = (pad(0x36), pad(0x5c));
        let inner = self.of(&[&[&one[..]], parts].concat());
        let mac = self.of(&[&two, &inner]);
        [&mut own, &mut one, &mut two]
            .into_iter()
            .for_each(|part| bu_sys::wipe(part));
        mac
    }
    /// PBKDF2 (RFC 8018 section 5.2).
    pub fn stretch(self, password: &[u8], salt: &[u8], rounds: u32, size: usize) -> Vec<u8> {
        let mut short = password.to_vec();
        if short.len() > self.block() {
            short = self.of(&[password]);
        }
        let mut quick = match self {
            Self::Md5 => None,
            Self::Sha1 => Some(bu_hash::Repeated::new(160, &short)),
            Self::Sha2(bits) => Some(bu_hash::Repeated::new(bits, &short)),
        };
        bu_sys::wipe(&mut short);
        let mut key = Vec::with_capacity(size + 64);
        for at in 1u32.. {
            if key.len() >= size {
                break;
            }
            let mut last = self.mac(password, &[salt, &at.to_be_bytes()]);
            let mut sum = last.clone();
            for _ in 1..rounds {
                match &mut quick {
                    Some(own) => own.next(&mut last),
                    None => last = self.mac(password, &[&last]),
                }
                sum.iter_mut().zip(&last).for_each(|(a, b)| *a ^= b);
            }
            key.extend(sum);
        }
        key.truncate(size);
        key
    }
    /// The derivation of the older PEM format and of enc(1ssl) without PBKDF2: each hash is one of
    /// the last one, the password, and the salt.
    pub fn chained(self, password: &[u8], salt: &[u8], size: usize) -> Vec<u8> {
        let (mut key, mut last) = (Vec::with_capacity(size + 64), Vec::new());
        while key.len() < size {
            last = self.of(&[&last, password, salt]);
            key.extend(&last);
        }
        bu_sys::wipe(&mut key[size..]);
        key.truncate(size);
        key
    }
    /// The object identifier.
    fn oid(self) -> &'static [u8] {
        match self {
            Self::Md5 => b"\x2a\x86\x48\x86\xf7\x0d\x02\x05",
            Self::Sha1 => b"\x2b\x0e\x03\x02\x1a",
            Self::Sha2(256) => b"\x60\x86\x48\x01\x65\x03\x04\x02\x01",
            Self::Sha2(384) => b"\x60\x86\x48\x01\x65\x03\x04\x02\x02",
            Self::Sha2(512) => b"\x60\x86\x48\x01\x65\x03\x04\x02\x03",
            Self::Sha2(_) => b"\x60\x86\x48\x01\x65\x03\x04\x02\x04",
        }
    }
    /// The derivation of PKCS #12 (RFC 7292 appendix B.2), where `id` tells
    /// keys (1), initial vectors (2), and keys of a MAC (3) apart.
    pub fn package(
        self,
        id: u8,
        password: &[u8],
        salt: &[u8],
        rounds: u32,
        size: usize,
    ) -> Vec<u8> {
        let v = self.block();
        let filled = |text: &[u8]| -> Vec<u8> {
            let size = text.len().div_ceil(v) * v;
            text.iter().copied().cycle().take(size).collect()
        };
        let mut input = [filled(salt), filled(password)].concat();
        let mut key = Vec::new();
        while key.len() < size {
            let mut hash = self.of(&[&vec![id; v], &input]);
            for _ in 1..rounds {
                hash = self.of(&[&hash]);
            }
            let step: Vec<u8> = hash.iter().copied().cycle().take(v).collect();
            for block in input.chunks_exact_mut(v) {
                let mut carry = 1;
                for (a, b) in block.iter_mut().zip(&step).rev() {
                    carry += u16::from(*a) + u16::from(*b);
                    *a = carry as u8;
                    carry >>= 8;
                }
            }
            key.extend(hash);
        }
        key.truncate(size);
        key
    }
}

/// A cipher in CBC mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cipher {
    /// AES, and the bytes of its key.
    Aes(usize),
    Des3,
    /// RC2, and the bytes of its key, for packages (RFC 7292 appendix C) and nothing else.
    Rc2(usize),
}
impl Cipher {
    const ALL: [Self; 4] = [Self::Aes(16), Self::Aes(24), Self::Aes(32), Self::Des3];
    fn named(oid: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|own| own.oid() == oid)
    }
    fn oid(self) -> &'static [u8] {
        match self {
            Self::Aes(16) => b"\x60\x86\x48\x01\x65\x03\x04\x01\x02",
            Self::Aes(24) => b"\x60\x86\x48\x01\x65\x03\x04\x01\x16",
            Self::Aes(_) => b"\x60\x86\x48\x01\x65\x03\x04\x01\x2a",
            Self::Des3 => b"\x2a\x86\x48\x86\xf7\x0d\x03\x07",
            Self::Rc2(_) => b"\x2a\x86\x48\x86\xf7\x0d\x03\x02",
        }
    }
    /// The name in a file of the older PEM format.
    fn label(self) -> &'static str {
        match self {
            Self::Aes(16) => "AES-128-CBC",
            Self::Aes(24) => "AES-192-CBC",
            Self::Aes(_) => "AES-256-CBC",
            Self::Des3 => "DES-EDE3-CBC",
            Self::Rc2(_) => "RC2-CBC",
        }
    }
    fn key(self) -> usize {
        match self {
            Self::Aes(size) | Self::Rc2(size) => size,
            Self::Des3 => 24,
        }
    }
    fn block(self) -> usize {
        match self {
            Self::Aes(_) => 16,
            Self::Des3 | Self::Rc2(_) => 8,
        }
    }
    /// The text without its padding (RFC 8018 section 6.1.1). Padding that does
    /// not fit tells of a wrong password.
    fn open(self, key: &[u8], iv: &[u8], data: &[u8]) -> Opened<Vec<u8>> {
        let size = self.block();
        if iv.len() != size || data.is_empty() || data.len() % size != 0 {
            return Err(Shut::Broken);
        }
        let mut text = data.to_vec();
        match self {
            Self::Aes(_) => {
                let aes = Aes::new(key);
                let blocks = text.as_chunks_mut::<16>().0;
                aes.decrypt_blocks(blocks);
            }
            Self::Des3 => {
                let des = Triple::new(key);
                text.chunks_exact_mut(8).for_each(|b| des.decrypt(b));
            }
            Self::Rc2(size) => {
                let rc2 = Rc2::new(key, 8 * size);
                text.chunks_exact_mut(8).for_each(|b| rc2.decrypt(b));
            }
        }
        let before = iv.iter().chain(data);
        text.iter_mut().zip(before).for_each(|(a, b)| *a ^= b);
        let last = usize::from(text[text.len() - 1]);
        let end = text.len().checked_sub(last).ok_or(Shut::Password)?;
        if !(1..=size).contains(&last) || text[end..].iter().any(|&b| usize::from(b) != last) {
            return Err(Shut::Password);
        }
        text.truncate(end);
        Ok(text)
    }
}

/// The initial vector and the salt that a new file has.
type Fresh = std::io::Result<[u8; 16]>;
impl Cipher {
    /// The other way: the text with its padding, encrypted. The vector is as long as a block.
    fn seal(self, key: &[u8], iv: &[u8], text: &[u8]) -> Vec<u8> {
        let size = self.block();
        let last = size - text.len() % size;
        let mut data = Vec::with_capacity(text.len() + last);
        data.extend(text);
        data.resize(text.len() + last, last as u8);
        self.chain(key, iv, &mut data);
        data
    }
    /// CBC over whole blocks.
    fn chain(self, key: &[u8], iv: &[u8], data: &mut [u8]) {
        let mut before = iv.to_vec();
        let mut run = |encrypt: &dyn Fn(&mut [u8])| {
            for block in data.chunks_exact_mut(self.block()) {
                block.iter_mut().zip(&before).for_each(|(a, b)| *a ^= b);
                encrypt(block);
                before.copy_from_slice(block);
            }
        };
        match self {
            Self::Aes(_) => {
                let aes = Aes::new(key);
                run(&|block| {
                    let block = block.as_chunks_mut::<16>().0;
                    block.iter_mut().for_each(|one| aes.encrypt_block(one));
                });
            }
            Self::Des3 => {
                let des = Triple::new(key);
                run(&|block| des.encrypt(block));
            }
            Self::Rc2(size) => {
                let rc2 = Rc2::new(key, 8 * size);
                run(&|block| rc2.encrypt(block));
            }
        }
    }
}
/// Encrypt whole blocks with AES or Triple DES in CBC mode, as the size of the key tells: 24 bytes
/// are for `des` or else for AES.
pub fn chain(key: &[u8], des: bool, iv: &[u8], data: &mut [u8]) {
    let cipher = if des {
        Cipher::Des3
    } else {
        Cipher::Aes(key.len())
    };
    cipher.chain(key, iv, data);
}

/// The key of a file (PrivateKeyInfo) as an EncryptedPrivateKeyInfo (RFC 5958 section 3), with
/// PBES2 (RFC 8018 section 6.2): PBKDF2 of so many rounds of HMAC with SHA-256, and AES of 256
/// bits.
pub fn seal(info: &[u8], password: &[u8], rounds: u32) -> std::io::Result<Vec<u8>> {
    let (how, data) = seal_with(info, password, rounds, Cipher::Aes(32))?;
    Ok(sequence(&[&how, &value(4, &data)]))
}
/// The same with another cipher: the AlgorithmIdentifier that `open` reads, and what is encrypted.
pub fn seal_with(
    info: &[u8],
    password: &[u8],
    rounds: u32,
    cipher: Cipher,
) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let (salt, iv): (Fresh, Fresh) = (super::random(), super::random());
    let (salt, iv) = (salt?, &iv?[..cipher.block()]);
    let mut key = Hash::Sha2(256).stretch(password, &salt, rounds, cipher.key());
    let data = cipher.seal(&key, iv, info);
    bu_sys::wipe(&mut key);
    let oid = |oid: &[u8]| value(6, oid);
    let hash = sequence(&[&oid(b"\x2a\x86\x48\x86\xf7\x0d\x02\x09"), &value(5, &[])]);
    let costs = [value(4, &salt), integer(&rounds.to_be_bytes()), hash];
    let costs = sequence(&costs.each_ref().map(|part| &part[..]));
    let kdf = sequence(&[&oid(b"\x2a\x86\x48\x86\xf7\x0d\x01\x05\x0c"), &costs]);
    let scheme = sequence(&[&oid(cipher.oid()), &value(4, iv)]);
    let how = oid(b"\x2a\x86\x48\x86\xf7\x0d\x01\x05\x0d");
    let how = sequence(&[&how, &sequence(&[&kdf, &scheme])]);
    Ok((how, data))
}
/// The same in the way of PKCS #12 (RFC 7292 appendix C), for programs that know nothing newer:
/// SHA-1, and Triple DES or RC2. `wide` is what the function of that name makes of the password.
/// There is no way to write that it was AES.
pub fn seal_as_package(
    info: &[u8],
    wide: &[u8],
    rounds: u32,
    cipher: Cipher,
) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let kind = match cipher {
        Cipher::Des3 => 3,
        Cipher::Rc2(16) => 5,
        Cipher::Rc2(5) => 6,
        _ => return Err(std::io::ErrorKind::Unsupported.into()),
    };
    let salt: [u8; 8] = super::random()?;
    let mut key = Hash::Sha1.package(1, wide, &salt, rounds, cipher.key());
    let iv = Hash::Sha1.package(2, wide, &salt, rounds, 8);
    let data = cipher.seal(&key, &iv, info);
    bu_sys::wipe(&mut key);
    let costs = sequence(&[&value(4, &salt), &integer(&rounds.to_be_bytes())]);
    let how = value(6, &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 12, 1, kind]);
    Ok((sequence(&[&how, &costs]), data))
}
/// The MacData of a package (RFC 7292 section 4), with a salt of up to 64 bytes. `wide` is what
/// the function of that name makes of the password.
pub fn seal_package(
    data: &[u8],
    wide: &[u8],
    hash: Hash,
    rounds: u32,
    salt: usize,
) -> std::io::Result<Vec<u8>> {
    let own: [u8; 64] = super::random()?;
    let salt = &own[..salt.min(64)];
    let mut key = hash.package(3, wide, salt, rounds, hash.of(&[]).len());
    let mac = hash.mac(&key, &[data]);
    bu_sys::wipe(&mut key);
    let name = sequence(&[&value(6, hash.oid()), &value(5, &[])]);
    let info = sequence(&[&name, &value(4, &mac)]);
    let rounds = integer(&rounds.to_be_bytes());
    Ok(sequence(&[&info, &value(4, salt), &rounds]))
}
/// A file in the older PEM format, which `older` opens, with AES of 128 bits.
pub fn seal_older(label: &str, raw: &[u8], password: &[u8]) -> std::io::Result<String> {
    seal_older_with(label, raw, password, Cipher::Aes(16))
}
/// The same with another cipher.
pub fn seal_older_with(
    label: &str,
    raw: &[u8],
    password: &[u8],
    cipher: Cipher,
) -> std::io::Result<String> {
    let iv: [u8; 16] = super::random()?;
    let iv = &iv[..cipher.block()];
    let mut key = Hash::Md5.chained(password, &iv[..8], cipher.key());
    let data = cipher.seal(&key, iv, raw);
    bu_sys::wipe(&mut key);
    let iv: String = iv.iter().map(|byte| format!("{byte:02X}")).collect();
    let text = super::pem::encode(label, &data);
    let (first, rest) = text.split_once('\n').unwrap_or_default();
    Ok(format!(
        "{first}\nProc-Type: 4,ENCRYPTED\nDEK-Info: {},{iv}\n\n{rest}",
        cipher.label()
    ))
}

/// The rounds that a file asks for.
fn rounds(count: Option<u32>) -> Opened<u32> {
    let count = count.ok_or(Shut::Broken)?;
    if (1..=ROUNDS).contains(&count) {
        Ok(count)
    } else {
        Err(Shut::Unsupported)
    }
}

/// A password at work on one file. The file says how much hashing each of its keys takes, so all
/// of it together has a bound here, and a key that is wanted again is not derived again.
pub struct Opener<'a> {
    password: &'a [u8],
    /// The same for PKCS #12.
    wide: Vec<u8>,
    left: u64,
    known: HashMap<Vec<u8>, Vec<u8>>,
}
impl Drop for Opener<'_> {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.wide);
        self.known.values_mut().for_each(|own| bu_sys::wipe(own));
    }
}
impl<'a> Opener<'a> {
    pub fn new(password: &'a [u8]) -> Self {
        Self {
            password,
            wide: wide(password),
            left: WORK,
            known: HashMap::new(),
        }
    }
    /// The key of a derivation with this name, which takes so many rounds.
    fn derive(
        &mut self,
        name: Vec<u8>,
        rounds: u64,
        make: impl FnOnce(&Self) -> Option<Vec<u8>>,
    ) -> Opened<Vec<u8>> {
        if let Some(own) = self.known.get(&name) {
            return Ok(own.clone());
        }
        self.left = self.left.checked_sub(rounds).ok_or(Shut::Unsupported)?;
        let key = make(self).ok_or(Shut::Unsupported)?;
        self.known.insert(name, key.clone());
        Ok(key)
    }
    /// The derivation of PKCS #12. No name of another one begins with its `id`.
    fn package(
        &mut self,
        hash: Hash,
        id: u8,
        salt: &[u8],
        rounds: u32,
        size: usize,
    ) -> Opened<Vec<u8>> {
        let head = [&[id, size as u8][..], &rounds.to_be_bytes(), hash.oid()];
        let name = [&head.concat(), salt].concat();
        let times = size.div_ceil(hash.size()) as u64;
        self.derive(name, u64::from(rounds) * times, |own| {
            Some(hash.package(id, &own.wide, salt, rounds, size))
        })
    }

    /// The key that PBKDF2 or scrypt makes, as an AlgorithmIdentifier tells it. It has `size`
    /// bytes, or else as many as the parameters say.
    fn stretched(&mut self, kdf: &mut Der, size: Option<usize>) -> Opened<Vec<u8>> {
        let name = [&[0, size.unwrap_or(0) as u8], kdf.0].concat();
        let (rounds, make) = derivation(kdf, size)?;
        self.derive(name, rounds, |own| make(own.password))
    }
    /// Decrypt what an AlgorithmIdentifier of PKCS #5 or PKCS #12 describes.
    pub fn open(&mut self, mut how: Der, data: &[u8]) -> Opened<Vec<u8>> {
        let oid = how.oid().ok_or(Shut::Broken)?;
        let mut rest = how.seq().ok_or(Shut::Unsupported)?;
        match oid {
            b"\x2a\x86\x48\x86\xf7\x0d\x01\x05\x0d" => {
                let mut kdf = rest.seq().ok_or(Shut::Broken)?;
                let mut scheme = rest.seq().ok_or(Shut::Broken)?;
                let cipher = Cipher::named(scheme.oid().ok_or(Shut::Broken)?);
                let cipher = cipher.ok_or(Shut::Unsupported)?;
                let iv = scheme.read(4).ok_or(Shut::Broken)?;
                let mut key = self.stretched(&mut kdf, Some(cipher.key()))?;
                let own = cipher.open(&key, iv, data);
                bu_sys::wipe(&mut key);
                own
            }
            // SHA-1 with Triple DES, of three keys or of two, and with RC2 of 128 bits or of 40.
            [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 12, 1, kind @ 3..=6] => {
                let salt = rest.read(4).ok_or(Shut::Broken)?;
                let rounds = rounds(rest.number())?;
                let (cipher, size) = match kind {
                    3 => (Cipher::Des3, 24),
                    4 => (Cipher::Des3, 16),
                    5 => (Cipher::Rc2(16), 16),
                    _ => (Cipher::Rc2(5), 5),
                };
                let mut key = self.package(Hash::Sha1, 1, salt, rounds, size)?;
                key.extend_from_within(..cipher.key() - size);
                let iv = self.package(Hash::Sha1, 2, salt, rounds, 8)?;
                let own = cipher.open(&key, &iv, data);
                bu_sys::wipe(&mut key);
                own
            }
            _ => Err(Shut::Unsupported),
        }
    }
    /// EncryptedPrivateKeyInfo (RFC 5958 section 3).
    pub fn key(&mut self, raw: &[u8]) -> Opened<Vec<u8>> {
        let mut seq = Der::sequence(raw).ok_or(Shut::Broken)?;
        let how = seq.seq().ok_or(Shut::Broken)?;
        let data = seq.read(4).ok_or(Shut::Broken)?;
        self.open(how, data)
    }
    /// Whether the MacData of a package fits (RFC 7292 section 4), or the MAC of PBMAC1 (RFC 9579
    /// section 4). An empty password can also be none at all, without its zero, and then the rest
    /// of the package has none either.
    pub fn sealed(&mut self, mac: Der, data: &[u8]) -> Opened<bool> {
        if self.fits(mac, data)? {
            return Ok(true);
        }
        if !self.password.is_empty() {
            return Ok(false);
        }
        self.wide.clear();
        self.known.clear();
        self.fits(mac, data)
    }
    fn fits(&mut self, mut mac: Der, data: &[u8]) -> Opened<bool> {
        let mut info = mac.seq().ok_or(Shut::Broken)?;
        let mut how = info.seq().ok_or(Shut::Broken)?;
        let own = info.read(4).ok_or(Shut::Broken)?;
        let salt = mac.read(4).ok_or(Shut::Broken)?;
        let count = mac.peek().map_or(Some(1), |_| mac.number());
        let oid = how.oid().ok_or(Shut::Broken)?;
        let found = if oid == b"\x2a\x86\x48\x86\xf7\x0d\x01\x05\x0e" {
            let mut rest = how.seq().ok_or(Shut::Broken)?;
            let mut kdf = rest.seq().ok_or(Shut::Broken)?;
            let mut scheme = rest.seq().ok_or(Shut::Broken)?;
            let hash = Hash::keyed(scheme.oid().ok_or(Shut::Broken)?).ok_or(Shut::Unsupported)?;
            hash.mac(&self.stretched(&mut kdf, None)?, &[data])
        } else {
            let hash = Hash::named(oid).ok_or(Shut::Unsupported)?;
            let key = self.package(hash, 3, salt, rounds(count)?, hash.size())?;
            hash.mac(&key, &[data])
        };
        Ok(ct_eq(&found, own))
    }
}

/// What PBKDF2 or scrypt does with a password, and about how many rounds of hashing it takes.
type Derivation<'a> = (u64, Box<dyn FnOnce(&[u8]) -> Option<Vec<u8>> + 'a>);
fn derivation<'a>(kdf: &mut Der<'a>, size: Option<usize>) -> Opened<Derivation<'a>> {
    let oid = kdf.oid().ok_or(Shut::Broken)?;
    let mut rest = kdf.seq().ok_or(Shut::Unsupported)?;
    let salt = rest.read(4).ok_or(Shut::Broken)?;
    let length = |rest: &mut Der| {
        let own = match rest.peek() {
            Some(2) => Some(rest.number().ok_or(Shut::Broken)? as usize),
            _ => None,
        };
        let size = size
            .or(own)
            .filter(|size| own.is_none_or(|own| own == *size));
        size.filter(|size| (1..=64).contains(size))
            .ok_or(Shut::Broken)
    };
    match oid {
        b"\x2a\x86\x48\x86\xf7\x0d\x01\x05\x0c" => {
            let rounds = rounds(rest.number())?;
            let size = length(&mut rest)?;
            let hash = match rest.seq() {
                None => Hash::Sha1,
                Some(mut hash) => {
                    let oid = hash.oid().ok_or(Shut::Broken)?;
                    Hash::keyed(oid).ok_or(Shut::Unsupported)?
                }
            };
            let times = size.div_ceil(hash.size()) as u64;
            Ok((
                u64::from(rounds) * times,
                Box::new(move |password| Some(hash.stretch(password, salt, rounds, size))),
            ))
        }
        b"\x2b\x06\x01\x04\x01\xda\x47\x04\x0b" => {
            let mut next = || rest.number().ok_or(Shut::Broken);
            let cost = [next()?, next()?, next()?];
            let size = length(&mut rest)?;
            // Two passes over the memory, for each of the last number.
            let work = cost.iter().fold(2, |own: u64, n| own.saturating_mul((*n).into()));
            Ok((
                work,
                Box::new(move |password| scrypt(password, salt, cost, size, MEMORY)),
            ))
        }
        _ => Err(Shut::Unsupported),
    }
}

/// The password as PKCS #12 wants it: in UTF-16, with a zero at its end (RFC
/// 7292 appendix B.1). Bytes that are not UTF-8 count as Latin-1.
pub fn wide(password: &[u8]) -> Vec<u8> {
    let units: Vec<u16> = match std::str::from_utf8(password) {
        Ok(text) => text.encode_utf16().collect(),
        Err(_) => password.iter().map(|&b| u16::from(b)).collect(),
    };
    units
        .into_iter()
        .chain([0])
        .flat_map(u16::to_be_bytes)
        .collect()
}

/// The older PEM encryption, whose fields come before the text: "Proc-Type:
/// 4,ENCRYPTED" (RFC 1421 section 4.6.1.1) and "DEK-Info", with the name of the
/// cipher and the initial vector. One round of MD5 makes the key.
pub fn older(body: &[u8], password: &[u8]) -> Opened<Vec<u8>> {
    let text = std::str::from_utf8(body).map_err(|_| Shut::Broken)?;
    let mut lines = text.lines();
    // The fields stand in this order (RFC 1421 section 4.6).
    let kind = lines
        .next()
        .and_then(|line| line.strip_prefix("Proc-Type:"));
    if kind.map(str::trim) != Some("4,ENCRYPTED") {
        return Err(Shut::Broken);
    }
    let mut info = None;
    for line in lines.by_ref().map(str::trim) {
        if line.is_empty() {
            break;
        }
        info = info.or(line.strip_prefix("DEK-Info:"));
    }
    let (name, iv) = info
        .and_then(|info| info.trim().split_once(','))
        .ok_or(Shut::Broken)?;
    let cipher = Cipher::ALL.into_iter().find(|own| own.label() == name);
    let cipher = cipher.ok_or(Shut::Unsupported)?;
    let iv: Option<Vec<u8>> = (0..iv.len().min(32))
        .step_by(2)
        .map(|at| u8::from_str_radix(iv.get(at..at + 2)?, 16).ok())
        .collect();
    let iv = iv
        .filter(|iv| iv.len() == cipher.block())
        .ok_or(Shut::Broken)?;
    let data: String = lines.collect();
    let data = super::pem::decode(data.as_bytes()).ok_or(Shut::Broken)?;
    let mut key = Hash::Md5.chained(password, &iv[..8], cipher.key());
    let text = cipher.open(&key, &iv, &data);
    bu_sys::wipe(&mut key);
    text
}

/// Salsa20/8 (RFC 7914 section 3).
fn salsa(block: &mut [u32; 16]) {
    let mut x = *block;
    for _ in 0..4 {
        for lines in [
            [[0, 4, 8, 12], [5, 9, 13, 1], [10, 14, 2, 6], [15, 3, 7, 11]],
            [[0, 1, 2, 3], [5, 6, 7, 4], [10, 11, 8, 9], [15, 12, 13, 14]],
        ] {
            for [a, b, c, d] in lines {
                x[b] ^= x[a].wrapping_add(x[d]).rotate_left(7);
                x[c] ^= x[b].wrapping_add(x[a]).rotate_left(9);
                x[d] ^= x[c].wrapping_add(x[b]).rotate_left(13);
                x[a] ^= x[d].wrapping_add(x[c]).rotate_left(18);
            }
        }
    }
    block
        .iter_mut()
        .zip(x)
        .for_each(|(a, b)| *a = a.wrapping_add(b));
}
/// scryptBlockMix (section 4), from `from` to `to`.
fn mix(from: &[[u32; 16]], to: &mut [[u32; 16]]) {
    let mut x = from[from.len() - 1];
    for (i, block) in from.iter().enumerate() {
        x.iter_mut().zip(block).for_each(|(a, b)| *a ^= b);
        salsa(&mut x);
        to[i / 2 + if i % 2 == 0 { 0 } else { from.len() / 2 }] = x;
    }
}
/// scrypt (section 6), or None for a cost that is not allowed, that takes more than `most` bytes,
/// or for which there is no memory.
pub fn scrypt(
    password: &[u8],
    salt: &[u8],
    cost: [u32; 3],
    size: usize,
    most: usize,
) -> Option<Vec<u8>> {
    let [n, r, p] = cost.map(|cost| cost as usize);
    let wide = r.checked_mul(2).filter(|wide| *wide > 0)?;
    if n < 2 || !n.is_power_of_two() || p == 0 {
        return None;
    }
    let total = n.checked_add(p)?.checked_mul(wide)?.checked_mul(64)?;
    if total > most {
        return None;
    }
    let hash = Hash::Sha2(256);
    let mut state = hash.stretch(password, salt, 1, p * wide * 64);
    for part in state.chunks_exact_mut(wide * 64) {
        let mut x: Vec<[u32; 16]> = part
            .as_chunks::<64>()
            .0
            .iter()
            .map(|block| {
                std::array::from_fn(|i| {
                    let word = &block[4 * i..4 * i + 4];
                    u32::from_le_bytes([word[0], word[1], word[2], word[3]])
                })
            })
            .collect();
        let mut next = x.clone();
        let mut table = Vec::new();
        table.try_reserve_exact(n * wide).ok()?;
        for _ in 0..n {
            table.extend_from_slice(&x);
            mix(&x, &mut next);
            std::mem::swap(&mut x, &mut next);
        }
        for _ in 0..n {
            let at = wide * (x[wide - 1][0] as usize & (n - 1));
            for (a, b) in x.iter_mut().zip(&table[at..at + wide]) {
                a.iter_mut().zip(b).for_each(|(a, b)| *a ^= b);
            }
            mix(&x, &mut next);
            std::mem::swap(&mut x, &mut next);
        }
        let words = x.iter().flatten().flat_map(|word| word.to_le_bytes());
        part.iter_mut().zip(words).for_each(|(a, b)| *a = b);
    }
    Some(hash.stretch(password, &state, 1, size))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16);
        digits.chunks(2).map(|pair| byte(pair).unwrap()).collect()
    }
    #[test]
    fn what_is_sealed_opens() {
        let key = crate::fresh::curve(crate::ec::Name::P256).unwrap();
        let own = seal(&key, b"sesame", 100).unwrap();
        assert_eq!(Opener::new(b"sesame").key(&own), Ok(key.clone()));
        assert_ne!(Opener::new(b"Sesame").key(&own), Ok(key.clone()));
        let text = seal_older("EC PRIVATE KEY", &key, b"sesame").unwrap();
        let body = crate::pem::texts(text.as_bytes())[0].1;
        assert_eq!(older(body, b"sesame"), Ok(key.clone()));
        assert_ne!(older(body, b"Sesame"), Ok(key.clone()));
        for cipher in Cipher::ALL {
            let (how, data) = seal_with(&key, b"sesame", 9, cipher).unwrap();
            let how = Der::sequence(&how).unwrap();
            assert_eq!(Opener::new(b"sesame").open(how, &data), Ok(key.clone()));
            let text = seal_older_with("KEY", &key, b"sesame", cipher).unwrap();
            let body = crate::pem::texts(text.as_bytes())[0].1;
            assert_eq!(older(body, b"sesame"), Ok(key.clone()));
        }
        let mac = seal_package(b"text", &wide(b"sesame"), Hash::Sha2(256), 9, 8).unwrap();
        for (text, fits) in [(b"text", true), (b"next", false)] {
            let mac = Der::sequence(&mac).unwrap();
            assert_eq!(Opener::new(b"sesame").sealed(mac, text), Ok(fits));
        }
    }
    /// Keys that take much hashing are refused when there are too many of them, and one that is
    /// there again takes none.
    #[test]
    fn one_bound_for_a_file() {
        let (how, data) = seal_with(b"text", b"sesame", 9, Cipher::Aes(16)).unwrap();
        let mut own = Opener::new(b"sesame");
        for _ in 0..3 {
            let how = Der::sequence(&how).unwrap();
            assert_eq!(own.open(how, &data).as_deref(), Ok(&b"text"[..]));
            assert_eq!(own.left, WORK - 9);
        }
        let (other, data) = seal_with(b"text", b"sesame", 9, Cipher::Aes(16)).unwrap();
        own.left = 8;
        assert_eq!(own.open(Der::sequence(&other).unwrap(), &data), Err(Shut::Unsupported));
        // An scrypt of little memory and of 2^36 steps.
        let number = |n: u32| integer(&n.to_be_bytes());
        let costs = [value(4, b"salt"), number(1 << 17), number(1), number(1 << 17)];
        let costs = sequence(&costs.each_ref().map(|part| &part[..]));
        let oid = value(6, b"\x2b\x06\x01\x04\x01\xda\x47\x04\x0b");
        let kdf = [oid, costs].concat();
        let mut own = Opener::new(b"sesame");
        assert_eq!(own.stretched(&mut Der(&kdf), Some(32)), Err(Shut::Unsupported));
    }
    /// RFC 6070 for SHA-1, and RFC 7914 section 11 for SHA-256.
    #[test]
    fn stretched_passwords() {
        for (count, size, key) in [
            (1, 20, "0c60c80f961f0e71f3a9b524af6012062fe037a6"),
            (4096, 20, "4b007901b765489abead49d926f721d065a429c1"),
        ] {
            assert_eq!(
                Hash::Sha1.stretch(b"password", b"salt", count, size),
                hex(key)
            );
        }
        let key = "3d2eec4fe41c849b80c8d83662c0e44a8b291a964cf2f07038";
        let password = b"passwordPASSWORDpassword";
        let salt = b"saltSALTsaltSALTsaltSALTsaltSALTsalt";
        assert_eq!(Hash::Sha1.stretch(password, salt, 4096, 25), hex(key));
        let key = "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc
                   49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783";
        let own = Hash::Sha2(256).stretch(b"passwd", b"salt", 1, 64);
        assert_eq!(own, hex(&key.replace(['\n', ' '], "")));
    }
    /// RFC 7914 section 12. The last of its costs is over the limit.
    #[test]
    fn scrypt_vectors() {
        let key = "77d6576238657b203b19ca42c18a0497f16b4844e3074ae8dfdffa3fede21442
                   fcd0069ded0948f8326a753a0fc81f17e8d3e0fb2e0d3628cf35e20c38d18906";
        assert_eq!(scrypt(b"", b"", [16, 1, 1], 64, MEMORY), Some(hex(key)));
        let key = "fdbabe1c9d3472007856e7190d01e9fe7c6ad7cbc8237830e77376634b373162
                   2eaf30d92e22a3886ff109279d9830dac727afb94a83ee6d8360cbdfa2cc0640";
        assert_eq!(
            scrypt(b"password", b"NaCl", [1024, 8, 16], 64, MEMORY),
            Some(hex(key))
        );
        let key = "7023bdcb3afd7348461c06cd81fd38ebfda8fbba904f8e3ea9b543f6545da1f2
                   d5432955613f0fcf62d49705242a9af9e61e85dc0d651e40dfcf017b45575887";
        assert_eq!(
            scrypt(b"pleaseletmein", b"SodiumChloride", [16384, 8, 1], 64, MEMORY),
            Some(hex(key))
        );
        for cost in [
            [1 << 20, 8, 1],
            [0, 8, 1],
            [3, 8, 1],
            [16, 0, 1],
            [16, 8, 0],
            [u32::MAX; 3],
        ] {
            assert_eq!(scrypt(b"", b"", cost, 64, MEMORY), None);
        }
    }
}
