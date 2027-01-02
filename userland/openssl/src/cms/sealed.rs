//! What is encrypted (RFC 5652 sections 6 and 8, and RFC 5083), and the ways in which a recipient
//! gets the key: RSA (RFC 3370 section 4.2 and RFC 8017), a curve (RFC 5753), a key that both have,
//! and a password (RFC 3211).
use super::{
    super::{
        ciphers, digests, fail, fault,
        keys::{self, Public},
        make::no_random,
        Result,
    },
    ber,
    signed::{self, Who},
};
use bu_cipher::{
    aes::Aes,
    der::{self, sequence, value, Der},
    ec,
    gcm::Gcm,
    locked::Hash,
    modes::{Block, Mode, Run, Suite},
    private::{self, Private},
    rc2::Rc2,
    rsa::{self, Oaep},
    wrap,
};
use bu_sys::accounts::session::Secret;
use bu_tls::x509::{self, form, View};

pub const ENVELOPED: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x03";
pub const ENCRYPTED: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x06";
pub const AUTHENTICATED: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x01\x17";
const OAEP: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x07";
const MGF: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x08";
const LABEL: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x09";
const STRETCH: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x05\x0c";
const PASSWORD: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x03\x09";
const TRIPLE_WRAP: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x10\x03\x06";
/// The end of the number of a cipher or a wrap with AES says which one it is.
const AES: &[u8] = b"\x60\x86\x48\x01\x65\x03\x04\x01";
/// The rounds of hashing for a password, and the most that a message can ask for.
const ROUNDS: u32 = 2048;
const MOST_ROUNDS: u32 = 10_000_000;

/// The cipher of a content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cipher {
    /// One in CBC mode.
    Chain(Suite),
    /// AES with a key of so many bytes in Galois/Counter Mode.
    Counted(usize),
    /// RC2 whose key counts for so many bits, which only old messages have.
    Rc2(usize),
    /// DES, for the same.
    Des,
}
impl Cipher {
    /// The one of a message that names none.
    pub const USUAL: Self = Self::Chain(Suite::Blocks(Block::Aes(32), Mode::Cbc));
    /// One by the name of an option.
    pub fn chosen(names: &[String]) -> Result<Option<Self>> {
        let gcm = |name: &str| {
            let own = name.to_ascii_lowercase();
            let own = own.strip_suffix("-gcm")?;
            let own = own.strip_prefix("aes-").or(own.strip_prefix("id-aes"))?;
            [128, 192, 256]
                .into_iter()
                .find(|bits| own == bits.to_string())
        };
        if let Some(bits) = names.last().and_then(|name| gcm(name)) {
            return Ok(Some(Self::Counted(bits / 8)));
        }
        match ciphers::chosen(names)? {
            None => Ok(None),
            Some((own @ Suite::Blocks(_, Mode::Cbc), _)) => Ok(Some(Self::Chain(own))),
            Some((_, name)) => fail(format!("{name} is no cipher for a message")),
        }
    }
    pub fn key(self) -> usize {
        match self {
            Self::Chain(own) => own.key(),
            Self::Counted(size) => size,
            Self::Rc2(bits) => bits / 8,
            Self::Des => 8,
        }
    }
    fn oid(self) -> Option<Vec<u8>> {
        x509::named(&match self {
            Self::Chain(Suite::Blocks(Block::Aes(size), _)) => format!("AES-{}-CBC", 8 * size),
            Self::Chain(Suite::Blocks(Block::Camellia(size), _)) => {
                format!("CAMELLIA-{}-CBC", 8 * size)
            }
            Self::Chain(Suite::Blocks(Block::Des3(24), _)) => "DES-EDE3-CBC".into(),
            Self::Counted(size) => format!("id-aes{}-GCM", 8 * size),
            _ => return None,
        })
    }
    /// The cipher of an AlgorithmIdentifier, its vector or nonce, and the size of a tag.
    pub fn read(mut own: Der) -> Option<(Self, Vec<u8>, usize)> {
        let oid = form::oid(&mut own)?;
        let name = x509::short(oid).to_ascii_lowercase();
        if let Some(bits) = name
            .strip_prefix("id-aes")
            .and_then(|own| own.strip_suffix("-gcm"))
        {
            let mut more = own.seq()?;
            let nonce = more.read(4)?.to_vec();
            let size = match more.peek() {
                Some(_) => more.number()? as usize,
                None => 12,
            };
            let bits: usize = bits.parse().ok()?;
            return Some((Self::Counted(bits / 8), nonce, size));
        }
        if name == "rc2-cbc" {
            let mut more = own.seq()?;
            // RFC 2268 section 6 has other numbers for the smaller sizes.
            let bits = match more.number()? {
                160 => 40,
                120 => 64,
                58 => 128,
                _ => return None,
            };
            return Some((Self::Rc2(bits), more.read(4)?.to_vec(), 0));
        }
        let iv = own.read(4)?.to_vec();
        if name == "des-cbc" {
            return Some((Self::Des, iv, 0));
        }
        match ciphers::named(&name)?.0 {
            own @ Suite::Blocks(_, Mode::Cbc) => Some((Self::Chain(own), iv, 0)),
            _ => None,
        }
    }
    /// The AlgorithmIdentifier with a new vector, the text encrypted, and its tag if it has one.
    fn seal(self, key: &[u8], text: Vec<u8>) -> Result<(Vec<u8>, Vec<u8>, Option<Vec<u8>>)> {
        let oid = self
            .oid()
            .ok_or_else(|| fault("This is no cipher for a message"))?;
        let random = bu_cipher::random::<16>().map_err(|_| no_random())?;
        if let Self::Counted(_) = self {
            let mut nonce = [0; 12];
            nonce.copy_from_slice(&random[..12]);
            let mut own = text;
            let tag = Gcm::new(Aes::new(key)).seal(&nonce, &[], &mut own);
            let more = sequence(&[&value(4, &nonce), &der::integer(&[16])]);
            return Ok((sequence(&[&value(6, &oid), &more]), own, Some(tag.into())));
        }
        let Self::Chain(suite) = self else {
            return fail("This is no cipher for a message");
        };
        let iv = &random[..suite.iv()];
        let left = suite.block() - text.len() % suite.block();
        let mut own = text;
        own.extend(std::iter::repeat_n(left as u8, left));
        Run::new(suite, key, iv, true)
            .ok_or_else(|| fault("The key has the wrong size"))?
            .run(&mut own);
        Ok((sequence(&[&value(6, &oid), &value(4, iv)]), own, None))
    }
    /// The text again. None if the key is wrong.
    fn open(self, key: &[u8], iv: &[u8], mut own: Vec<u8>) -> Option<Vec<u8>> {
        let block = match self {
            Self::Counted(_) => return None,
            Self::Chain(suite) => suite.block(),
            _ => 8,
        };
        if own.is_empty() || own.len() % block != 0 || key.len() != self.key() || iv.len() != block
        {
            return None;
        }
        match self {
            Self::Chain(suite) => Run::new(suite, key, iv, false)?.run(&mut own),
            Self::Des => {
                let suite = Suite::Blocks(Block::Des3(24), Mode::Cbc);
                Run::new(suite, &key.repeat(3), iv, false)?.run(&mut own);
            }
            Self::Rc2(bits) => {
                let cipher = Rc2::new(key, bits);
                let mut last = iv.to_vec();
                for part in own.chunks_exact_mut(8) {
                    let next = part.to_vec();
                    cipher.decrypt(part);
                    part.iter_mut()
                        .zip(&last)
                        .for_each(|(b, other)| *b ^= other);
                    last = next;
                }
            }
            Self::Counted(_) => {}
        }
        let fill = usize::from(*own.last()?);
        let rest = own.len().checked_sub(fill)?;
        if fill == 0 || fill > block || own[rest..].iter().any(|b| usize::from(*b) != fill) {
            return None;
        }
        own.truncate(rest);
        Some(own)
    }
}

/// EncryptedContentInfo, with the tag and what else it covers when it has one.
pub struct Sealed<'a> {
    pub algorithm: Der<'a>,
    pub content: Option<Vec<u8>>,
    /// What is inside of the set of attributes, and the tag.
    pub covered: Option<(Option<&'a [u8]>, &'a [u8])>,
}
impl<'a> Sealed<'a> {
    fn read(mut own: Der<'a>) -> Option<Self> {
        form::oid(&mut own)?;
        Some(Self {
            algorithm: own.seq()?,
            content: match own.peek() {
                None => None,
                Some(_) => Some(ber::joined(&mut own, 0x80)?),
            },
            covered: None,
        })
    }
    /// From what is in an EncryptedData.
    pub fn encrypted(raw: &'a [u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?;
        own.number()?;
        Self::read(own.seq()?)
    }
    pub fn cipher(&self) -> Option<Cipher> {
        Some(Cipher::read(self.algorithm)?.0)
    }
    /// The content. None if the key is wrong.
    pub fn open(self, key: &[u8]) -> Option<Vec<u8>> {
        let (cipher, iv, size) = Cipher::read(self.algorithm)?;
        let mut own = self.content?;
        let Some((attributes, tag)) = self.covered else {
            return cipher.open(key, &iv, own);
        };
        let Cipher::Counted(bytes) = cipher else {
            return None;
        };
        // A shorter tag would be easier to forge.
        if key.len() != bytes || tag.len() != 16 || size != 16 {
            return None;
        }
        let covered = attributes.map_or_else(Vec::new, |own| value(49, own));
        let gcm = Gcm::new(Aes::new(key));
        gcm.open(iv[..].try_into().ok()?, &covered, &mut own, tag)
            .then_some(own)
    }
}

/// How one of the recipients gets the key.
pub enum Recipient<'a> {
    Transport(Who<'a>, Der<'a>, &'a [u8]),
    Agree(Agreement<'a>),
    /// The identifier of a key that both have.
    Shared(&'a [u8], Der<'a>, &'a [u8]),
    Password(Option<Der<'a>>, Der<'a>, &'a [u8]),
    /// One that is unknown here.
    Other,
}
/// What two keys agree on, for one or more recipients.
pub struct Agreement<'a> {
    pub from: Origin<'a>,
    pub more: Option<&'a [u8]>,
    pub algorithm: Der<'a>,
    /// Who they are, and the key for each.
    pub keys: Vec<(Who<'a>, &'a [u8])>,
}
/// The key of who sent it.
pub enum Origin<'a> {
    Known(Who<'a>),
    /// What is inside of an OriginatorPublicKey.
    Fresh(Der<'a>),
}
impl<'a> Agreement<'a> {
    fn read(mut own: Der<'a>) -> Option<Self> {
        own.number()?;
        let mut from = Der(own.read(0xa0)?);
        let from = match from.peek()? {
            0xa1 => Origin::Fresh(Der(from.read(0xa1)?)),
            _ => Origin::Known(Who::read(&mut from)?),
        };
        let more = match own.peek()? {
            0xa1 => Some(Der(own.read(0xa1)?).read(4)?),
            _ => None,
        };
        let algorithm = own.seq()?;
        let mut list = own.seq()?;
        let mut keys = Vec::new();
        while list.peek().is_some() {
            let mut one = list.seq()?;
            let who = match one.peek()? {
                // RecipientKeyIdentifier can have a date and more, which say nothing here.
                0xa0 => Who::Key(Der(one.read(0xa0)?).read(4)?),
                _ => Who::read(&mut one)?,
            };
            keys.push((who, one.read(4)?));
        }
        own.end()?;
        Some(Self {
            from,
            more,
            algorithm,
            keys,
        })
    }
}
impl<'a> Recipient<'a> {
    fn read(own: &mut Der<'a>) -> Option<Self> {
        let tag = own.peek()?;
        let mut own = Der(own.read(tag)?);
        Some(match tag {
            48 => {
                own.number()?;
                Self::Transport(Who::read(&mut own)?, own.seq()?, own.read(4)?)
            }
            0xa1 => Self::Agree(Agreement::read(own)?),
            0xa2 => {
                own.number()?;
                Self::Shared(own.seq()?.read(4)?, own.seq()?, own.read(4)?)
            }
            0xa3 => {
                own.number()?;
                let derive = match own.peek()? {
                    0xa0 => Some(Der(own.read(0xa0)?)),
                    _ => None,
                };
                Self::Password(derive, own.seq()?, own.read(4)?)
            }
            _ => Self::Other,
        })
    }
}
/// EnvelopedData or AuthEnvelopedData.
pub struct Envelope<'a> {
    pub recipients: Vec<Recipient<'a>>,
    pub sealed: Sealed<'a>,
}
impl<'a> Envelope<'a> {
    pub fn read(kind: &[u8], raw: &'a [u8]) -> Option<Self> {
        if kind != ENVELOPED && kind != AUTHENTICATED {
            return None;
        }
        let mut own = Der::sequence(raw)?;
        own.number()?;
        if own.peek()? == 0xa0 {
            own.read(0xa0)?;
        }
        let mut set = Der(own.read(49)?);
        let mut recipients = Vec::new();
        while set.peek().is_some() {
            recipients.push(Recipient::read(&mut set)?);
        }
        let mut sealed = Sealed::read(own.seq()?)?;
        if kind == AUTHENTICATED {
            let covered = match own.peek()? {
                0xa1 => Some(own.read(0xa1)?),
                _ => None,
            };
            sealed.covered = Some((covered, own.read(4)?));
        }
        Some(Self { recipients, sealed })
    }
}

fn hash_bits(own: Der) -> Option<usize> {
    let own = signed::digest(own)?;
    own.hash().map(|_| own.bits)
}
/// The hashes and the label of RSAES-OAEP (RFC 4055 section 4), and SHA-1 where it says nothing.
fn padding<'a>(mut own: Der<'a>) -> Option<Oaep<'a>> {
    let mut how = Oaep {
        hash: 160,
        mask: 160,
        label: &[],
    };
    let Some(mut more) = own.peek().and_then(|_| own.seq()) else {
        return Some(how);
    };
    while let Some(tag) = more.peek() {
        let mut one = Der(more.read(tag)?).seq()?;
        match tag {
            0xa0 => how.hash = hash_bits(one)?,
            0xa1 if one.oid()? == MGF => how.mask = hash_bits(one.seq()?)?,
            0xa2 if one.oid()? == LABEL => how.label = one.read(4)?,
            _ => return None,
        }
    }
    Some(how)
}
/// What an RSA key takes out of a message for its owner.
pub fn transported(key: &rsa::Private, mut how: Der, sealed: &[u8]) -> Option<Secret> {
    let own = match how.oid()? {
        private::RSA => key.decrypt(sealed),
        OAEP => key.open_oaep(sealed, padding(how)?),
        _ => None,
    };
    own.map(Secret)
}
/// The ways to make a key of what two keys agree on, by their hash (RFC 5753 section 7.1.4). The
/// other one of each pair multiplies by the cofactor first, which is 1 on each curve here.
const AGREEMENTS: [(usize, &[u8], &[u8]); 5] = [
    (
        160,
        b"\x2b\x81\x05\x10\x86\x48\x3f\x00\x02",
        b"\x2b\x81\x05\x10\x86\x48\x3f\x00\x03",
    ),
    (
        224,
        b"\x2b\x81\x04\x01\x0b\x00",
        b"\x2b\x81\x04\x01\x0e\x00",
    ),
    (
        256,
        b"\x2b\x81\x04\x01\x0b\x01",
        b"\x2b\x81\x04\x01\x0e\x01",
    ),
    (
        384,
        b"\x2b\x81\x04\x01\x0b\x02",
        b"\x2b\x81\x04\x01\x0e\x02",
    ),
    (
        512,
        b"\x2b\x81\x04\x01\x0b\x03",
        b"\x2b\x81\x04\x01\x0e\x03",
    ),
];
/// A key that wraps another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrap {
    /// AES with a key of so many bytes.
    Aes(usize),
    Triple,
}
impl Wrap {
    fn size(self) -> usize {
        match self {
            Self::Aes(size) => size,
            Self::Triple => 24,
        }
    }
    /// The one for a cipher, unless something else is asked for.
    fn of(cipher: Cipher) -> Self {
        match cipher {
            Cipher::Chain(Suite::Blocks(Block::Des3(_), _)) => Self::Triple,
            own => Self::Aes(own.key().clamp(16, 32)),
        }
    }
    pub fn named(name: &str) -> Option<Self> {
        Some(match &name.to_ascii_lowercase()[..] {
            "aes128-wrap" | "id-aes128-wrap" => Self::Aes(16),
            "aes192-wrap" | "id-aes192-wrap" => Self::Aes(24),
            "aes256-wrap" | "id-aes256-wrap" => Self::Aes(32),
            "des3-wrap" | "id-smime-alg-cms3deswrap" => Self::Triple,
            _ => return None,
        })
    }
    /// Its AlgorithmIdentifier.
    fn der(self) -> Vec<u8> {
        match self {
            Self::Aes(size) => {
                let last = [5, 25, 45][size / 8 - 2];
                sequence(&[&value(6, &[AES, &[last]].concat())])
            }
            Self::Triple => sequence(&[&value(6, TRIPLE_WRAP), &[5, 0]]),
        }
    }
    fn read(mut own: Der) -> Option<Self> {
        match own.oid()? {
            TRIPLE_WRAP => Some(Self::Triple),
            own => Some(Self::Aes(match own.strip_prefix(AES)? {
                [5] => 16,
                [25] => 24,
                [45] => 32,
                _ => return None,
            })),
        }
    }
    fn wrap(self, with: &[u8], key: &[u8]) -> Result<Vec<u8>> {
        let own = match self {
            Self::Aes(_) if key.len() >= 16 && key.len() % 8 == 0 => {
                Some(wrap::wrap(&Aes::new(with), key))
            }
            Self::Aes(_) => None,
            Self::Triple => wrap::wrap_triple(with, key).map_err(|_| no_random())?,
        };
        own.ok_or_else(|| fault("The key of this cipher cannot be wrapped in this way"))
    }
    fn unwrap(self, with: &[u8], key: &[u8]) -> Option<Secret> {
        if with.len() != self.size() {
            return None;
        }
        let own = match self {
            Self::Aes(_) => wrap::unwrap(&Aes::new(with), key),
            Self::Triple => wrap::unwrap_triple(with, key),
        };
        own.map(Secret)
    }
}
/// The key that wraps, from what two keys agree on (RFC 5753 section 7.2).
fn derived(bits: usize, shared: &[u8], wrap: Wrap, more: Option<&[u8]>) -> Secret {
    let size = wrap.size();
    let length = ((8 * size) as u32).to_be_bytes();
    let more = more.map_or_else(Vec::new, |own| value(0xa0, &value(4, own)));
    let info = sequence(&[&wrap.der(), &more, &value(0xa2, &value(4, &length))]);
    let mut out = Secret(Vec::with_capacity(size + 64));
    for count in 1u32.. {
        if out.0.len() >= size {
            break;
        }
        let text = Secret([shared, &count.to_be_bytes(), &info].concat());
        out.0.extend(bu_cipher::hash(bits, &text.0));
    }
    out.0.truncate(size);
    out
}
/// The key that a recipient with this private key gets, if it is one of them. Its certificate tells
/// which one, and without one each is tried. `senders` are those whose keys may have made it.
pub fn agreed(
    own: &Agreement,
    key: &Private,
    certificate: Option<&[u8]>,
    senders: &[Vec<u8>],
) -> Option<Secret> {
    let Private::Curve(name, scalar) = key else {
        return None;
    };
    let mut how = own.algorithm;
    let oid = how.oid()?;
    let bits = AGREEMENTS
        .iter()
        .find(|own| own.1 == oid || own.2 == oid)?
        .0;
    let wrap = Wrap::read(how.seq()?)?;
    let point = match &own.from {
        Origin::Fresh(own) => {
            let mut own = *own;
            let mut kind = own.seq()?;
            // The curve is that of the recipient, and need not stand here.
            if kind.oid()? != private::EC || kind.oid().is_some_and(|own| own != name.oid()) {
                return None;
            }
            own.aligned_bits()?.to_vec()
        }
        Origin::Known(who) => {
            let own = senders.iter().find(|raw| who.is(raw))?;
            match Public::read(View::read(own)?.info)? {
                Public::Curve(other, point) if other == *name => point.to_vec(),
                _ => return None,
            }
        }
    };
    let point = match point.first()? {
        2 | 3 => name.whole(&point)?,
        _ => point,
    };
    let shared = Secret(scalar.shared(&point)?);
    let with = derived(bits, &shared.0, wrap, own.more);
    let mut keys = own.keys.iter();
    keys.find_map(|(who, sealed)| {
        let fits = certificate.is_none_or(|raw| who.is(raw));
        fits.then(|| wrap.unwrap(&with.0, sealed)).flatten()
    })
}
/// The key under one that both have.
pub fn shared(how: Der, with: &[u8], sealed: &[u8]) -> Option<Secret> {
    Wrap::read(how)?.unwrap(with, sealed)
}
/// The key under a password.
pub fn by_password(
    derive: Option<Der>,
    mut how: Der,
    sealed: &[u8],
    password: &[u8],
) -> Option<Secret> {
    let mut derive = derive?;
    if derive.oid()? != STRETCH || how.oid()? != PASSWORD {
        return None;
    }
    let mut derive = derive.seq()?;
    let (salt, rounds) = (derive.read(4)?, derive.number()?);
    if derive.peek() == Some(2) {
        derive.number()?;
    }
    let hash = match derive.peek() {
        None => Hash::Sha1,
        // The numbers of HMAC, from SHA-1 on (RFC 8018 appendix B.1).
        Some(_) => match derive.seq()?.oid()? {
            [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 2, own] => match own {
                7 => Hash::Sha1,
                8..=11 => Hash::Sha2([224, 256, 384, 512][usize::from(*own) - 8]),
                _ => return None,
            },
            _ => return None,
        },
    };
    if rounds == 0 || rounds > MOST_ROUNDS {
        return None;
    }
    let (cipher, iv, _) = Cipher::read(how.seq()?)?;
    let Cipher::Chain(suite) = cipher else {
        return None;
    };
    let with = Secret(hash.stretch(password, salt, rounds, suite.key()));
    wrap::unwrap_twice(suite, &with.0, &iv, sealed).map(Secret)
}

/// For whom a message is.
pub enum For {
    /// The holder of a certificate.
    Holder {
        certificate: Vec<u8>,
        keyid: bool,
        manner: Manner,
    },
    /// Whoever has this key, and its identifier.
    Shared(Secret, Vec<u8>),
    Password(Secret),
}
/// What the options for a key say.
#[derive(Clone, Copy, Default)]
pub struct Manner {
    pub oaep: bool,
    pub hash: Option<digests::Kind>,
    pub mask: Option<digests::Kind>,
    /// The hash for a key on a curve.
    pub agree: Option<digests::Kind>,
    /// Its number says that there is a cofactor.
    pub cofactor: bool,
}
impl Manner {
    /// Take one option, name:value.
    pub fn take(&mut self, text: &str) -> Result<()> {
        let bad = || fault(format!("parameter error \"{text}\""));
        let digest = |name: &str| {
            let own = digests::named(name).filter(|own| own.is_signed());
            own.map(Some).ok_or_else(bad)
        };
        match text.split_once(':').ok_or_else(bad)? {
            ("rsa_padding_mode", "oaep") => self.oaep = true,
            ("rsa_padding_mode", "pkcs1") => self.oaep = false,
            ("rsa_oaep_md", name) => self.hash = digest(name)?,
            ("rsa_mgf1_md", name) => self.mask = digest(name)?,
            ("ecdh_kdf_md", name) => self.agree = digest(name)?,
            ("ecdh_cofactor_mode", "1") => self.cofactor = true,
            ("ecdh_cofactor_mode", "0") => self.cofactor = false,
            _ => return Err(bad()),
        }
        Ok(())
    }
    fn padded(&self, n: &[u8], e: &[u8], key: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        let own = |own: Option<Vec<u8>>| {
            own.ok_or_else(|| fault("The key of a recipient cannot encrypt this"))
        };
        if !self.oaep {
            let sealed = rsa::seal(n, e, key).map_err(|_| no_random())?;
            let how = sequence(&[&value(6, private::RSA), &[5, 0]]);
            return Ok((how, own(sealed)?));
        }
        let hash = self.hash.unwrap_or(digests::SHA1);
        let mask = self.mask.unwrap_or(hash);
        let how = Oaep {
            hash: hash.bits,
            mask: mask.bits,
            label: &[],
        };
        let sealed = rsa::seal_oaep(n, e, key, how).map_err(|_| no_random())?;
        let mut more = Vec::new();
        if hash != digests::SHA1 {
            more.extend(value(0xa0, &signed::identifier(hash, false)?));
        }
        if mask != digests::SHA1 {
            let own = signed::identifier(mask, false)?;
            more.extend(value(0xa1, &sequence(&[&value(6, MGF), &own])));
        }
        let how = sequence(&[&value(6, OAEP), &sequence(&[&more])]);
        Ok((how, own(sealed)?))
    }
    fn agreed(
        &self,
        name: ec::Name,
        point: &[u8],
        who: &[u8],
        wrap: Wrap,
        key: &[u8],
    ) -> Result<Vec<u8>> {
        let bits = self.agree.map_or(160, |own| own.bits);
        let row = AGREEMENTS.iter().find(|own| own.0 == bits);
        let row = row.ok_or_else(|| fault("There is no agreement with this digest"))?;
        let seed = bu_cipher::random::<80>().map_err(|_| no_random())?;
        let own = name.secret(&seed);
        let whole = match point[0] {
            2 | 3 => name.whole(point),
            _ => Some(point.to_vec()),
        };
        let shared = whole.and_then(|own_point| own.shared(&own_point));
        let shared = Secret(shared.ok_or_else(|| fault("The key of a recipient is not sound"))?);
        let with = derived(bits, &shared.0, wrap, None);
        let sealed = wrap.wrap(&with.0, key)?;
        let public = value(3, &[&[0], &own.public()[..]].concat());
        let public = [sequence(&[&value(6, private::EC)]), public].concat();
        let oid = if self.cofactor { row.2 } else { row.1 };
        let parts = [
            der::integer(&[3]),
            value(0xa0, &value(0xa1, &public)),
            sequence(&[&value(6, oid), &wrap.der()]),
            sequence(&[&sequence(&[who, &value(4, &sealed)])]),
        ];
        Ok(value(0xa1, &parts.concat()))
    }
}
impl For {
    /// RecipientInfo, and its version.
    fn seal(
        &self,
        cipher: Cipher,
        wrap: Option<Wrap>,
        key: &[u8],
        older: bool,
    ) -> Result<(u8, Vec<u8>)> {
        match self {
            Self::Holder {
                certificate,
                keyid,
                manner,
            } => {
                let view = View::read(certificate).ok_or_else(|| fault(""))?;
                let unnamed =
                    || fault("The certificate of a recipient has no identifier of its key");
                match Public::read(view.info) {
                    Some(Public::Rsa(n, e)) => {
                        let (how, sealed) = manner.padded(n, e, key)?;
                        let version = if *keyid { 2 } else { 0 };
                        let who = signed::who(&view, *keyid, 0x80).ok_or_else(unnamed)?;
                        let own =
                            sequence(&[&der::integer(&[version]), &who, &how, &value(4, &sealed)]);
                        Ok((version, own))
                    }
                    Some(Public::Curve(name, point)) if !older && name != ec::Name::Sm2 => {
                        let mut who = signed::who(&view, *keyid, 4).ok_or_else(unnamed)?;
                        if *keyid {
                            who = value(0xa0, &who);
                        }
                        let wrap = wrap.unwrap_or(Wrap::of(cipher));
                        Ok((3, manner.agreed(name, point, &who, wrap, key)?))
                    }
                    _ => fail("The key of a recipient encrypts nothing here"),
                }
            }
            Self::Shared(with, id) => {
                if !matches!(with.0.len(), 16 | 24 | 32) {
                    return fail("A key that both have needs 16, 24, or 32 bytes");
                }
                let wrap = Wrap::Aes(with.0.len());
                let parts = [
                    der::integer(&[4]),
                    sequence(&[&value(4, id)]),
                    wrap.der(),
                    value(4, &wrap.wrap(&with.0, key)?),
                ];
                Ok((4, value(0xa2, &parts.concat())))
            }
            Self::Password(password) => {
                // The key of the password has the cipher of the content, or one in its place whose
                // text has blocks.
                let cipher = match cipher {
                    Cipher::Chain(own) => own,
                    own => Suite::Blocks(Block::Aes(own.key()), Mode::Cbc),
                };
                let [salt, iv] = [bu_cipher::random::<16>(), bu_cipher::random::<16>()];
                let (salt, iv) = (salt.map_err(|_| no_random())?, iv.map_err(|_| no_random())?);
                let iv = &iv[..cipher.iv()];
                let with = Hash::Sha1.stretch(&password.0, &salt, ROUNDS, cipher.key());
                let with = Secret(with);
                let sealed = wrap::wrap_twice(cipher, &with.0, iv, key).map_err(|_| no_random())?;
                let sealed = sealed.ok_or_else(|| fault("This key cannot be wrapped"))?;
                let oid = Cipher::Chain(cipher).oid();
                let oid = oid.ok_or_else(|| fault("This is no cipher for a message"))?;
                let derive = [
                    value(6, STRETCH),
                    sequence(&[&value(4, &salt), &der::integer(&ROUNDS.to_be_bytes())]),
                ];
                let how = sequence(&[&value(6, &oid), &value(4, iv)]);
                let parts = [
                    der::integer(&[0]),
                    value(0xa0, &derive.concat()),
                    sequence(&[&value(6, PASSWORD), &how]),
                    value(4, &sealed),
                ];
                Ok((3, value(0xa3, &parts.concat())))
            }
        }
    }
}
/// A content whose key is new, for all of these recipients: the kind of the message, what stands
/// ahead of the content, its EncryptedContentInfo ahead of that, the content, and what stands
/// behind it.
pub struct Whole {
    pub kind: &'static [u8],
    pub before: Vec<u8>,
    pub info: Vec<u8>,
    pub content: Vec<u8>,
    pub behind: Vec<u8>,
}
pub fn seal(
    content: Vec<u8>,
    kind: &[u8],
    cipher: Cipher,
    wrap: Option<Wrap>,
    all: &[For],
    older: bool,
) -> Result<Whole> {
    let mut key = Secret(Vec::with_capacity(32));
    let random = bu_cipher::random::<32>().map_err(|_| no_random())?;
    key.0.extend(&random[..cipher.key()]);
    let (mut versions, mut recipients) = (Vec::new(), Vec::new());
    for own in all {
        let (version, own) = own.seal(cipher, wrap, &key.0, older)?;
        versions.push((version, own[0]));
        recipients.push(own);
    }
    recipients.sort();
    let (how, content, tag) = cipher.seal(&key.0, content)?;
    let (of, version) = match tag {
        Some(_) => (AUTHENTICATED, 0),
        None if versions.iter().any(|own| own.1 == 0xa3) => (ENVELOPED, 3),
        None if versions.iter().all(|own| own.0 == 0) => (ENVELOPED, 0),
        None => (ENVELOPED, 2),
    };
    Ok(Whole {
        kind: of,
        before: [der::integer(&[version]), value(49, &recipients.concat())].concat(),
        info: [value(6, kind), how].concat(),
        content,
        behind: tag.map_or_else(Vec::new, |own| value(4, &own)),
    })
}
/// The same with a key that is there, and for no one by name.
pub fn encrypt(content: Vec<u8>, kind: &[u8], cipher: Cipher, key: &[u8]) -> Result<Whole> {
    if cipher.key() != key.len() || matches!(cipher, Cipher::Counted(_)) {
        return fail("The key does not have the size that the cipher wants");
    }
    let (how, content, _) = cipher.seal(key, content)?;
    Ok(Whole {
        kind: ENCRYPTED,
        before: der::integer(&[0]),
        info: [value(6, kind), how].concat(),
        content,
        behind: Vec::new(),
    })
}
/// Whether a private key belongs to a certificate.
pub fn is_pair(key: &Private, certificate: &[u8]) -> bool {
    let own = View::read(certificate);
    own.is_some_and(|own| keys::formed(own.info, false) == key.public())
}
