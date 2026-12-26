//! The files of private keys in the format of OpenSSH (its PROTOCOL.key), and those of them that a
//! passphrase locks. How a cipher takes the key, and that the tag of one that has a MAC of its own
//! stands behind all fields, is from files that ssh-keygen of OpenSSH 10.0 wrote.
//!
//! The function that turns the passphrase into the key of the cipher is not here: `Sealed` says
//! what it needs, and takes what it gives.
use super::{
    cipher::{first, poly},
    key::{Key, Shut},
    wire::Fields,
    Result,
};
use bu_cipher::{aes::Aes, chacha, ct_eq, des::Triple, gcm::Gcm, pem};

const LABEL: &[u8] = b"OPENSSH PRIVATE KEY";

/// The fields of a file.
struct Parts<'a> {
    cipher: &'a [u8],
    kdf: &'a [u8],
    options: &'a [u8],
    public: &'a [u8],
    private: &'a [u8],
    tag: &'a [u8],
}
impl<'a> Parts<'a> {
    fn read(raw: &'a [u8]) -> std::result::Result<Self, Shut> {
        let raw = raw.strip_prefix(b"openssh-key-v1\0").ok_or(Shut::Form)?;
        let read = || -> Result<Option<Self>> {
            let mut fields = Fields(raw);
            let [cipher, kdf, options] = [fields.string()?, fields.string()?, fields.string()?];
            // A file of more than one key has never been seen.
            if fields.number()? != 1 {
                return Ok(None);
            }
            let (public, private) = (fields.string()?, fields.string()?);
            Ok(Some(Self {
                cipher,
                kdf,
                options,
                public,
                private,
                tag: fields.0,
            }))
        };
        read().ok().flatten().ok_or(Shut::Form)
    }
}
/// The first key of this format in a file, or None for a file of another format.
fn body(text: &[u8]) -> Option<std::result::Result<Vec<u8>, Shut>> {
    let mut all = pem::texts(text).into_iter();
    let (_, own) = all.find(|(label, _)| *label == LABEL)?;
    Some(pem::decode(own).ok_or(Shut::Form))
}
/// The key of a file without a passphrase, or None for a file of another format.
pub(crate) fn read(text: &[u8]) -> Option<std::result::Result<Key, Shut>> {
    let mut raw = match body(text)? {
        Ok(raw) => raw,
        Err(why) => return Some(Err(why)),
    };
    let key = Parts::read(&raw).and_then(|parts| match (parts.cipher, parts.kdf) {
        (b"none", b"none") => Key::held(parts.private, parts.public),
        _ => Err(Shut::Sealed),
    });
    bu_sys::wipe(&mut raw);
    Some(key)
}
/// The public key of a file of this format, which no passphrase hides.
pub fn public(text: &[u8]) -> Option<Vec<u8>> {
    let mut raw = body(text)?.ok()?;
    let public = Parts::read(&raw).map(|parts| parts.public.to_vec());
    bu_sys::wipe(&mut raw);
    public.ok()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Count(usize),
    Chain(usize),
    Des,
    Gcm(usize),
    Chacha,
}
impl Way {
    fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"aes128-ctr" => Self::Count(16),
            b"aes192-ctr" => Self::Count(24),
            b"aes256-ctr" => Self::Count(32),
            b"aes128-cbc" => Self::Chain(16),
            b"aes192-cbc" => Self::Chain(24),
            b"aes256-cbc" => Self::Chain(32),
            b"3des-cbc" => Self::Des,
            b"aes128-gcm@openssh.com" => Self::Gcm(16),
            b"aes256-gcm@openssh.com" => Self::Gcm(32),
            b"chacha20-poly1305@openssh.com" => Self::Chacha,
            _ => return None,
        })
    }
    /// The bytes of the key, and of the vector after it.
    fn sizes(self) -> (usize, usize) {
        match self {
            Self::Count(key) | Self::Chain(key) => (key, 16),
            Self::Des => (24, 8),
            Self::Gcm(key) => (key, 12),
            // The second half is for the lengths of packets, which a file has none of.
            Self::Chacha => (64, 0),
        }
    }
    /// The bytes of a block, and of the tag.
    fn shape(self) -> (usize, usize) {
        match self {
            Self::Count(_) | Self::Chain(_) => (16, 0),
            Self::Des => (8, 0),
            Self::Gcm(_) => (16, 16),
            Self::Chacha => (8, 16),
        }
    }
    /// Decrypt all of it where it is. The answer is no when there is a tag that does not fit.
    fn open(self, key: &[u8], data: &mut [u8], tag: &[u8]) -> bool {
        let (key, vector) = key.split_at(self.sizes().0);
        match self {
            Self::Count(_) => {
                let mut counter = u128::from_be_bytes(first(vector));
                Aes::new(key).count(&mut counter, data);
            }
            Self::Chain(_) => {
                let aes = Aes::new(key);
                let mut before: [u8; 16] = first(vector);
                for block in data.as_chunks_mut::<16>().0 {
                    let sealed = *block;
                    aes.decrypt_blocks(std::slice::from_mut(block));
                    block.iter_mut().zip(before).for_each(|(a, b)| *a ^= b);
                    before = sealed;
                }
            }
            Self::Des => {
                let des = Triple::new(key);
                let mut before: [u8; 8] = first(vector);
                for block in data.as_chunks_mut::<8>().0 {
                    let sealed = *block;
                    des.decrypt(block);
                    block.iter_mut().zip(before).for_each(|(a, b)| *a ^= b);
                    before = sealed;
                }
            }
            Self::Gcm(_) => return Gcm::new(Aes::new(key)).open(&first(vector), &[], data, tag),
            Self::Chacha => {
                let (key, nonce) = (first(key), [0; 12]);
                if !ct_eq(&poly(&key, &nonce, data), tag) {
                    return false;
                }
                chacha::chacha20_xor(&key, 1, &nonce, data);
            }
        }
        true
    }
}

/// A key that a passphrase locks.
pub struct Sealed {
    way: Way,
    salt: Vec<u8>,
    rounds: u32,
    public: Vec<u8>,
    data: Vec<u8>,
    tag: Vec<u8>,
}
impl Sealed {
    /// The first key of a file, if it is one of this kind that can be opened here.
    pub fn read(text: &[u8]) -> Option<Self> {
        let raw = body(text)?.ok()?;
        let parts = Parts::read(&raw).ok()?;
        let way = Way::named(parts.cipher).filter(|_| parts.kdf == b"bcrypt")?;
        let mut options = Fields(parts.options);
        let (salt, rounds) = (options.string().ok()?, options.number().ok()?);
        let (block, tag) = way.shape();
        let whole = parts.private.len() % block == 0 && parts.tag.len() == tag;
        (whole && options.0.is_empty()).then(|| Self {
            way,
            salt: salt.to_vec(),
            rounds,
            public: parts.public.to_vec(),
            data: parts.private.to_vec(),
            tag: parts.tag.to_vec(),
        })
    }
    pub fn public(&self) -> &[u8] {
        &self.public
    }
    /// What bcrypt_pbkdf gets beside the passphrase: the salt, the number of rounds, and how many
    /// bytes to make.
    pub fn wants(&self) -> (&[u8], u32, usize) {
        let (key, vector) = self.way.sizes();
        (&self.salt, self.rounds, key + vector)
    }
    /// Open it with those bytes. With a wrong passphrase, they give `Shut::Form`.
    pub fn open(&self, made: &[u8]) -> std::result::Result<Key, Shut> {
        if made.len() != self.wants().2 {
            return Err(Shut::Form);
        }
        let mut data = self.data.clone();
        let key = match self.way.open(made, &mut data, &self.tag) {
            true => Key::held(&data, &self.public),
            false => Err(Shut::Form),
        };
        bu_sys::wipe(&mut data);
        key
    }
}

/// Files of ssh-keygen of Debian 13, each with the passphrase `open sesame` and one round, and what
/// bcrypt_pbkdf makes of that, which the program bcrypt-pbkdf gave.
#[test]
fn each_cipher_of_a_file_opens() {
    let all = include_str!("../tests/data/sealed.txt");
    let mut seen = Vec::new();
    for one in all.split("\n\n").filter(|one| !one.trim().is_empty()) {
        let (head, text) = one.trim_start().split_once('\n').unwrap();
        let (name, made) = head.split_once(' ').unwrap();
        let byte = |at: usize| u8::from_str_radix(&made[at..at + 2], 16).unwrap();
        let mut made: Vec<u8> = (0..made.len()).step_by(2).map(byte).collect();
        let sealed = Sealed::read(text.as_bytes()).unwrap();
        assert_eq!(Way::named(name.as_bytes()), Some(sealed.way));
        assert_eq!(sealed.wants(), (&sealed.salt[..], 1, made.len()));
        let line = text.lines().last().unwrap().as_bytes();
        let public = super::key::line(line).unwrap();
        assert_eq!(sealed.open(&made).unwrap().public(), public);
        assert_eq!(super::sealed::public(text.as_bytes()), Some(public));
        assert_eq!(Key::read(text.as_bytes(), None).err(), Some(Shut::Sealed));
        made[0] ^= 2;
        assert_eq!(sealed.open(&made).err(), Some(Shut::Form), "{name}");
        assert_eq!(sealed.open(&made[1..]).err(), Some(Shut::Form));
        seen.push(name);
    }
    assert_eq!(seen.len(), 10);
}
