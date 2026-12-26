//! The keys of users, from PEM (RFC 7468) or from the format of OpenSSH, which has
//! the fields that the agent protocol gives a key (RFC 9987 section 3.2).
use super::{
    certificate::{self, MARK},
    host::{kind, Kind},
    wire::{Fields, Put},
    Result,
};
use bu_cipher::{
    ec, edwards, pem,
    private::{Private, Unread},
    rsa,
    signature::Algorithm,
};

/// A private key, and the public one of it in the form of SSH.
pub struct Key {
    private: Private,
    kind: Kind,
    public: Vec<u8>,
}
/// Why a file gives no key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shut {
    /// It has none of a known form, or the password is wrong.
    Form,
    /// The key needs a password.
    Locked,
    /// The key is encrypted in the format of OpenSSH, which is not supported.
    Sealed,
    /// The key is of a kind that SSH has no use for.
    Kind,
}

impl Key {
    /// The first private key of a file, with the password of it.
    pub fn read(text: &[u8], password: Option<&[u8]>) -> std::result::Result<Self, Shut> {
        let own = pem::blocks(text).into_iter();
        let own = own.filter(|(label, _)| *label == b"OPENSSH PRIVATE KEY");
        if let Some((_, body)) = own.take(1).next() {
            let mut body = body.ok_or(Shut::Form)?;
            let key = Self::own(&body);
            bu_sys::wipe(&mut body);
            return key;
        }
        let password = password.filter(|password| !password.is_empty());
        let mut ask = || password.map(<[u8]>::to_vec);
        match Private::read(text, &mut ask) {
            Ok(private) => Self::new(private).ok_or(Shut::Kind),
            Err(Unread::Encrypted) => Err(Shut::Locked),
            Err(Unread::Form) => Err(Shut::Form),
        }
    }
    pub(crate) fn new(private: Private) -> Option<Self> {
        let mut public = Vec::new();
        let kind = match &private {
            Private::Edwards(edwards::Name::Ed25519, seed) => {
                public.string(b"ssh-ed25519");
                public.string(&edwards::Name::Ed25519.public(seed));
                Kind::Ed25519
            }
            Private::Edwards(..) => return None,
            Private::Curve(name, own) => {
                let kinds = [Kind::P256, Kind::P384, Kind::P521];
                let kind = kinds
                    .into_iter()
                    .find(|kind| kind.curve().is_some_and(|(curve, _)| curve == *name))?;
                let whole = kind.algorithms().as_bytes();
                public.string(whole);
                public.string(&whole[whole.len() - 8..]);
                public.string(&own.public());
                kind
            }
            Private::Rsa(own) => {
                let (n, e) = own.public();
                public.string(b"ssh-rsa");
                public.integer(&e.to_be_bytes());
                public.integer(n);
                Kind::Rsa
            }
        };
        Some(Self {
            private,
            kind,
            public,
        })
    }
    fn own(raw: &[u8]) -> std::result::Result<Self, Shut> {
        let raw = raw.strip_prefix(b"openssh-key-v1\0").ok_or(Shut::Form)?;
        let read = || -> Result<Option<(Private, &[u8])>> {
            let mut fields = Fields(raw);
            let sealed = fields.string()? != b"none" || fields.string()? != b"none";
            if sealed {
                return Ok(None);
            }
            fields.string()?;
            // A file of more than one key has never been seen.
            if fields.number()? != 1 {
                return Err(super::Error::SHORT);
            }
            let public = fields.string()?;
            let mut fields = Fields(fields.string()?);
            if fields.number()? != fields.number()? {
                return Err(super::Error::SHORT);
            }
            let private = secret(&mut fields)?;
            Ok(private.map(|private| (private, public)))
        };
        let sealed = Fields(raw).string().is_ok_and(|cipher| cipher != b"none");
        if sealed {
            return Err(Shut::Sealed);
        }
        let (private, public) = read().map_err(|_| Shut::Form)?.ok_or(Shut::Kind)?;
        let key = Self::new(private).ok_or(Shut::Kind)?;
        // Both halves of the file belong together.
        if key.public != public {
            return Err(Shut::Form);
        }
        Ok(key)
    }
    /// The public key, in the form of SSH.
    pub fn public(&self) -> &[u8] {
        &self.public
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    /// The signature of a message with one of the algorithms of the kind, in the
    /// form of SSH.
    pub fn sign(&self, algorithm: &str, message: &[u8]) -> Result<Vec<u8>> {
        let own = match self.kind.curve() {
            Some((_, bits)) => self.private.pair(bits, message).map(|(r, s)| {
                let mut own = Vec::new();
                own.integer(&r);
                own.integer(&s);
                own
            }),
            None => {
                let bits = if algorithm.ends_with("512") { 512 } else { 256 };
                self.private.sign(Algorithm::Pkcs1(bits), message)?
            }
        };
        let own = own.ok_or_else(|| std::io::Error::other("the key cannot sign"))?;
        let mut out = Vec::new();
        out.string(algorithm.as_bytes());
        out.string(&own);
        Ok(out)
    }
}
/// A private key after its name, or None for a kind that is unknown here.
fn secret(fields: &mut Fields) -> Result<Option<Private>> {
    let name = fields.string()?;
    let kind = Kind::named(name);
    Ok(match kind {
        None => None,
        Some(Kind::Ed25519) => {
            fields.string()?;
            let both = fields.string()?;
            let seed = both.get(..32).ok_or(super::Error::SHORT)?;
            Some(Private::Edwards(edwards::Name::Ed25519, seed.to_vec()))
        }
        Some(Kind::Rsa) => {
            let (n, e, d) = (fields.integer()?, fields.integer()?, fields.integer()?);
            let small = e.iter().try_fold(0u32, |all, b| {
                all.checked_mul(256).map(|all| all | u32::from(*b))
            });
            let mut own = small.and_then(|e| rsa::Private::new(n, e, d));
            if let [Ok(inverse), Ok(p), Ok(q)] = std::array::from_fn(|_| fields.integer()) {
                own = own.map(|own| own.with(p, q, inverse));
            }
            own.map(Private::Rsa)
        }
        Some(kind) => {
            let curve: Option<(ec::Name, usize)> = kind.curve();
            fields.string()?;
            fields.string()?;
            let digits = fields.integer()?;
            curve.and_then(|(curve, _)| {
                let missing = curve.size().saturating_sub(digits.len());
                let scalar = [&vec![0; missing][..], digits].concat();
                Some(Private::Curve(curve, curve.key(&scalar)?))
            })
        }
    })
}

/// Base64 with its padding.
pub fn encode(bytes: &[u8]) -> Vec<u8> {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    for chunk in bytes.chunks(3) {
        let byte = |at: usize| u32::from(chunk.get(at).copied().unwrap_or(0));
        let word = byte(0) << 16 | byte(1) << 8 | byte(2);
        out.extend((0..4).map(|i| match i <= chunk.len() {
            true => LETTERS[(word >> (18 - 6 * i) & 63) as usize],
            false => b'=',
        }));
    }
    out
}
/// A public key as the logs name it.
pub fn fingerprint(key: &[u8]) -> String {
    let text = encode(&bu_cipher::hash(256, key));
    let text = String::from_utf8_lossy(&text);
    format!("SHA256:{}", text.trim_end_matches('='))
}
/// The same with the hash that older programs have.
pub fn old_fingerprint(key: &[u8]) -> String {
    let mut hash = bu_hash::new("md5", None).expect("it exists");
    hash.update(key);
    let bytes = hash.finish().into_iter();
    let bytes: Vec<_> = bytes.map(|byte| format!("{byte:02x}")).collect();
    format!("MD5:{}", bytes.join(":"))
}
/// What the messages of ssh(1) and sshd(8) call a kind of key.
pub fn title(key: &[u8]) -> &'static str {
    let name = Fields(key).string().unwrap_or_default();
    match (
        Kind::named(certificate::plain(name)),
        name.ends_with(MARK.as_bytes()),
    ) {
        (Some(Kind::Ed25519), false) => "ED25519",
        (Some(Kind::Ed25519), true) => "ED25519-CERT",
        (Some(Kind::Rsa), false) => "RSA",
        (Some(Kind::Rsa), true) => "RSA-CERT",
        (_, false) => "ECDSA",
        (_, true) => "ECDSA-CERT",
    }
}

/// The lines of a file of keys, without the empty ones and the comments.
pub fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let lines = text.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
    lines.filter(|line| !line.is_empty() && !line.starts_with(b"#"))
}
/// The public key of a line, as it is in a `.pub` file: the kind, the key in base64,
/// and a comment.
pub fn line(text: &[u8]) -> Option<Vec<u8>> {
    let mut words = text
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    let name = words.next()?;
    let key = pem::decode(words.next()?)?;
    let same = Fields(&key).string().is_ok_and(|own| own == name);
    same.then_some(key)
}
/// Whether a public key is of a kind that has signatures here. A certificate is
/// not.
pub fn plain(key: &[u8]) -> bool {
    kind(key).is_some()
}
