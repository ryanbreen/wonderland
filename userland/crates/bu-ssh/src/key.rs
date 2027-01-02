//! The keys of users, from PEM (RFC 7468) or from the format of OpenSSH, which has
//! the fields that the agent protocol gives a key (RFC 9987 section 3.2).
use super::{
    card,
    certificate::{self, Certificate, MARK},
    hard::Hard,
    host::{kind, rsa_bits, rsa_hash, Kind},
    sealed,
    wire::{Fields, Put},
    Result,
};
use bu_cipher::{
    clear_stack, edwards, fresh, pem,
    private::{Private, Unread},
    random, rsa,
    signature::Algorithm,
};
use std::io;

/// A private key, and the public one of it in the form of SSH.
pub struct Key {
    half: Half,
    kind: Kind,
    public: Vec<u8>,
    comment: Option<Vec<u8>>,
}
enum Half {
    Own(Private),
    /// A security key has it.
    Hard(Hard),
    /// A smart card has it.
    Card(card::Held),
}
/// Why a file gives no key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shut {
    /// It has none of a known form, or the password is wrong.
    Form,
    /// The key needs a password.
    Locked,
    /// The key is encrypted in the format of OpenSSH, which `Sealed` can open.
    Sealed,
    /// The key is of a kind that SSH has no use for.
    Kind,
}

impl Key {
    /// The first private key of a file, with the password of it.
    pub fn read(text: &[u8], password: Option<&[u8]>) -> std::result::Result<Self, Shut> {
        if let Some(own) = sealed::read(text) {
            return own;
        }
        let password = password.filter(|password| !password.is_empty());
        let mut ask = || password.map(<[u8]>::to_vec);
        match Private::read(text, &mut ask) {
            // The file says which point belongs to the number, and says it wrong.
            Ok(Private::Curve(_, ref own)) if !own.is_matched() => Err(Shut::Form),
            Ok(private) => Self::new(private).ok_or(Shut::Kind),
            Err(Unread::Encrypted) => Err(Shut::Locked),
            Err(Unread::Form) => Err(Shut::Form),
        }
    }
    /// A new key. The number of bits matters for RSA alone, which takes 1024 to 8192.
    pub fn make(kind: Kind, bits: usize) -> io::Result<Self> {
        let private = match kind.curve() {
            _ if kind == Kind::Ed25519 => {
                let mut seed: [u8; 32] = random()?;
                let private = Private::Edwards(edwards::Name::Ed25519, seed.to_vec());
                bu_sys::wipe(&mut seed);
                Some(private)
            }
            Some((curve, _)) => {
                let mut seed = random()?;
                let private = Private::Curve(curve, curve.secret(&seed));
                bu_sys::wipe(&mut seed);
                Some(private)
            }
            None => {
                let made = fresh::Rsa::new(bits)?;
                let e = made.e.iter().fold(0, |all, b| all << 8 | u32::from(*b));
                let own = rsa::Private::new(&made.n, e, &made.d);
                own.map(|own| Private::Rsa(own.with(&made.p, &made.q, &made.qi)))
            }
        };
        let made = private.and_then(Self::new);
        made.ok_or_else(|| io::Error::other("no key came out"))
    }
    pub(crate) fn new(private: Private) -> Option<Self> {
        let key = Self::known(private);
        // The numbers that made it and its public half were there.
        clear_stack();
        key
    }
    #[inline(never)]
    fn known(private: Private) -> Option<Self> {
        let mut public = Vec::new();
        let kind = match &private {
            Private::Edwards(edwards::Name::Ed25519, seed) => {
                public.string(b"ssh-ed25519");
                public.string(&edwards::Name::Ed25519.public(seed));
                Kind::Ed25519
            }
            Private::Edwards(..)
            | Private::Exchange(_)
            | Private::Longer(_)
            | Private::Field(_)
            | Private::Pss(..)
            | Private::Quantum(_) => return None,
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
            half: Half::Own(private),
            kind,
            public,
            comment: None,
        })
    }
    /// One of a security key, whose public half has the form of SSH.
    pub(crate) fn hardware(kind: Kind, public: Vec<u8>, hard: Hard) -> Self {
        Self {
            half: Half::Hard(hard),
            kind,
            public,
            comment: None,
        }
    }
    /// One of a smart card.
    pub(crate) fn in_card(kind: Kind, public: Vec<u8>, own: card::Held) -> Self {
        Self {
            half: Half::Card(own),
            kind,
            public,
            comment: None,
        }
    }
    /// The key in the private part of a file of OpenSSH, once nothing hides that part. The public
    /// half stands elsewhere in the file.
    pub(crate) fn held(raw: &[u8], public: &[u8]) -> std::result::Result<Self, Shut> {
        let read = || -> Result<Option<Option<Self>>> {
            let mut fields = Fields(raw);
            // These are the same number when the passphrase was right.
            if fields.number()? != fields.number()? {
                return Ok(None);
            }
            let Some((mut key, _)) = Self::given(&mut fields)? else {
                return Ok(Some(None));
            };
            // The comment, and what fills the last block: 1, 2, 3, and so on.
            key.comment = Some(fields.string()?.to_vec());
            let mut rest = (1..=255).cycle().zip(fields.0);
            Ok(rest.all(|(n, own)| n == *own).then_some(Some(key)))
        };
        let key = read().ok().flatten().ok_or(Shut::Form)?;
        let key = key.ok_or(Shut::Kind)?;
        // Both halves of the file belong together.
        if key.public != public {
            return Err(Shut::Form);
        }
        Ok(key)
    }
    /// The key in the fields of RFC 9987 section 3.2, and what an agent shows of it: the public key,
    /// or the certificate that came with it. None is for a kind that is unknown here.
    pub fn given(fields: &mut Fields) -> Result<Option<(Self, Vec<u8>)>> {
        let name = fields.string()?;
        let Some(kind) = Kind::named(certificate::plain(name)) else {
            return Ok(None);
        };
        let shown = match name.ends_with(MARK.as_bytes()) {
            true => Some(fields.string()?),
            false => None,
        };
        let within = shown.map(Certificate::read).transpose()?;
        let within = within.map(|own| own.key);
        if kind.is_hard() {
            let key = hard(fields, kind, within)?;
            let shown = shown.map_or_else(|| key.public.clone(), <[u8]>::to_vec);
            return Ok(Some((key, shown)));
        }
        let Some((private, half)) = secret(fields, kind, within.as_deref())? else {
            return Ok(None);
        };
        let Some(key) = Self::new(private) else {
            return Ok(None);
        };
        // The copies of the public half are the same as what the secret makes.
        if !key.public.ends_with(half) || within.is_some_and(|own| own != key.public) {
            return Err(super::Error::Wrong("another public key"));
        }
        let shown = shown.map_or_else(|| key.public.clone(), <[u8]>::to_vec);
        Ok(Some((key, shown)))
    }
    /// The same fields, for an agent or for a file, with or without a certificate for the key.
    /// Whoever takes them wipes them. None is for an RSA key without its primes, and for the key of
    /// a smart card, which nobody can take out of it.
    pub fn fields(&self, certificate: Option<&[u8]>) -> Option<Vec<u8>> {
        // Enough for each key, so that no part of it stays behind when the text grows.
        let mut out = Vec::with_capacity(8192 + certificate.map_or(0, <[u8]>::len));
        match certificate {
            Some(own) => {
                out.string(Fields(own).string().ok()?);
                out.string(own);
            }
            None => out.string(Fields(&self.public).string().ok()?),
        }
        let private = match &self.half {
            Half::Own(private) => private,
            Half::Card(_) => return None,
            Half::Hard(own) => {
                let mut public = Fields(&self.public);
                public.string().ok()?;
                // The certificate has the point of a curve, but the rest stands here again.
                if certificate.is_some() && self.kind == Kind::SkP256 {
                    public.string().ok()?;
                    public.string().ok()?;
                }
                out.extend(public.0);
                own.write(&mut out);
                return Some(out);
            }
        };
        match private {
            Private::Edwards(name, seed) => {
                let public = name.public(seed);
                out.string(&public);
                out.number((seed.len() + public.len()) as u32);
                out.extend(seed);
                out.extend(public);
            }
            Private::Curve(_, own) => {
                if certificate.is_none() {
                    let mut public = Fields(&self.public);
                    public.string().ok()?;
                    out.extend(public.0);
                }
                out.integer(&own.secret().0);
            }
            Private::Rsa(own) => {
                let parts = own.parts()?;
                if certificate.is_none() {
                    out.integer(parts.n);
                    out.integer(&parts.e.to_be_bytes());
                }
                [parts.d, parts.inverse, parts.p, parts.q]
                    .iter()
                    .for_each(|part| out.integer(part));
            }
            Private::Exchange(_)
            | Private::Longer(_)
            | Private::Field(_)
            | Private::Pss(..)
            | Private::Quantum(_) => return None,
        }
        Some(out)
    }
    /// What the file of the key says beside it. PEM has no place for that.
    pub fn comment(&self) -> Option<&[u8]> {
        self.comment.as_deref()
    }
    /// None is for a key that a security key or a smart card has.
    pub fn private(&self) -> Option<&Private> {
        match &self.half {
            Half::Own(private) => Some(private),
            Half::Hard(_) | Half::Card(_) => None,
        }
    }
    pub fn card(&self) -> Option<&card::Held> {
        match &self.half {
            Half::Card(own) => Some(own),
            _ => None,
        }
    }
    pub fn hard(&self) -> Option<&Hard> {
        match &self.half {
            Half::Own(_) | Half::Card(_) => None,
            Half::Hard(own) => Some(own),
        }
    }
    /// The same key again, if a security key or a smart card has the secret.
    pub fn twin(&self) -> Option<Self> {
        let half = match &self.half {
            Half::Own(_) => return None,
            Half::Hard(own) => Half::Hard(own.clone()),
            Half::Card(own) => Half::Card(own.clone()),
        };
        Some(Self {
            half,
            kind: self.kind,
            public: self.public.clone(),
            comment: self.comment.clone(),
        })
    }
    /// The public key, in the form of SSH.
    pub fn public(&self) -> &[u8] {
        &self.public
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    /// The signature of a message with one of the algorithms of the kind, in the
    /// form of SSH. For what a security key has there is `hard::sign`, and `card::sign` for a card.
    pub fn sign(&self, algorithm: &str, message: &[u8]) -> Result<Vec<u8>> {
        let none = || io::Error::other("a security key or a card has the key");
        let private = self.private().ok_or_else(none)?;
        let own = match self.kind.curve() {
            Some((_, bits)) => private.pair(bits, message).map(|(r, s)| {
                let mut own = Vec::new();
                own.integer(&r);
                own.integer(&s);
                own
            }),
            None => {
                let bits = rsa_hash(algorithm.as_bytes());
                private.sign(Algorithm::Pkcs1(bits), message)?
            }
        };
        let own = own.ok_or_else(|| io::Error::other("the key cannot sign"))?;
        let mut out = Vec::new();
        out.string(algorithm.as_bytes());
        out.string(&own);
        Ok(out)
    }
}
/// A key of a security key after its name. `within` is the public key of a certificate.
fn hard(fields: &mut Fields, kind: Kind, within: Option<Vec<u8>>) -> Result<Key> {
    let mut public = Vec::new();
    public.string(kind.algorithms().as_bytes());
    if kind == Kind::SkEd25519 {
        public.string(fields.string()?);
    } else if let Some(own) = &within {
        let mut own = Fields(own);
        own.string()?;
        public.string(own.string()?);
        public.string(own.string()?);
    } else {
        public.string(fields.string()?);
        public.string(fields.string()?);
    }
    public.string(fields.string()?);
    if !is_whole(&public) || within.is_some_and(|own| own != public) {
        return Err(super::Error::Wrong("another public key"));
    }
    Ok(Key::hardware(kind, public, Hard::read(fields)?))
}
/// A private key after its name, and its copy of the public half, or None for a key that is of no
/// use. `within` is the public key of a certificate, which has what is left out here then.
fn secret<'a>(
    fields: &mut Fields<'a>,
    kind: Kind,
    within: Option<&[u8]>,
) -> Result<Option<(Private, &'a [u8])>> {
    let Some((curve, _)) = kind.curve() else {
        if kind == Kind::Ed25519 {
            let half = fields.string()?;
            let both = fields.string()?;
            let (seed, own) = both.split_at_checked(32).ok_or(super::Error::SHORT)?;
            if own != half {
                return Err(super::Error::Wrong("another public key"));
            }
            let private = Private::Edwards(edwards::Name::Ed25519, seed.to_vec());
            return Ok(Some((private, half)));
        }
        let (n, e) = match within {
            Some(public) => {
                let mut public = Fields(public);
                public.string()?;
                let e = public.integer()?;
                (public.integer()?, e)
            }
            None => (fields.integer()?, fields.integer()?),
        };
        let small = e.iter().try_fold(0u32, |all, b| {
            all.checked_mul(256).map(|all| all | u32::from(*b))
        });
        let d = fields.integer()?;
        let (inverse, p, q) = (fields.integer()?, fields.integer()?, fields.integer()?);
        let own = small.and_then(|e| rsa::Private::new(n, e, d));
        let own = own.map(|own| Private::Rsa(own.with(p, q, inverse)));
        return Ok(own.map(|own| (own, &[][..])));
    };
    let half = match within {
        Some(_) => &[],
        None => {
            let name = kind.algorithms().as_bytes();
            if !name.ends_with(fields.string()?) {
                return Err(super::Error::Wrong("another curve"));
            }
            fields.string()?
        }
    };
    let digits = fields.integer()?;
    let missing = curve.size().saturating_sub(digits.len());
    let mut scalar = [&vec![0; missing][..], digits].concat();
    let own = curve.key(&scalar);
    bu_sys::wipe(&mut scalar);
    Ok(own.map(|own| (Private::Curve(curve, own), half)))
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
/// A hash that makes a fingerprint: its name, and its bits.
#[derive(Clone, Copy)]
pub struct Print(pub &'static str, usize);
impl Print {
    const ALL: [Self; 5] = [
        Self("MD5", 128),
        Self("SHA1", 160),
        Self::USUAL,
        Self("SHA384", 384),
        Self("SHA512", 512),
    ];
    pub const USUAL: Self = Self("SHA256", 256);

    /// The hash of this name, in any case.
    pub fn named(name: &[u8]) -> Option<Self> {
        let mut all = Self::ALL.into_iter();
        all.find(|own| own.0.as_bytes().eq_ignore_ascii_case(name))
    }
    pub fn digest(self, key: &[u8]) -> Vec<u8> {
        if self.1 == 128 {
            let mut hash = bu_hash::new("md5", None).expect("it exists");
            hash.update(key);
            return hash.finish();
        }
        bu_cipher::hash(self.1, key)
    }
    pub fn text(self, key: &[u8]) -> String {
        let digest = self.digest(key);
        if self.1 == 128 {
            let bytes: Vec<_> = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            return format!("MD5:{}", bytes.join(":"));
        }
        let text = encode(&digest);
        let text = String::from_utf8_lossy(&text);
        format!("{}:{}", self.0, text.trim_end_matches('='))
    }
    /// The line about a key in the lists of ssh-keygen(1) and ssh-add(1). A certificate has the
    /// fingerprint of its key.
    pub fn line(self, key: &[u8], comment: &str) -> String {
        let bare = bare(key);
        let print = self.text(&bare);
        format!("{} {print} {comment} ({})", bits(&bare), title(key))
    }
    /// The walk of "The drunken bishop" (Loss, Limmer, and von Gernler, 2009), who goes over the tiles
    /// of a room as the bits of a fingerprint tell. A mark shows how often each tile was walked on.
    pub fn art(self, key: &[u8]) -> String {
        const WIDE: usize = 17;
        const HIGH: usize = 9;
        const MARKS: &[u8] = b" .o+=*BOX@%&#/^";
        let plain = bare(key);
        let mut tiles = [[0usize; WIDE]; HIGH];
        let start = (WIDE / 2, HIGH / 2);
        let (mut x, mut y) = start;
        for byte in self.digest(&plain) {
            for pair in [0, 2, 4, 6].map(|at| byte >> at & 3) {
                x = if pair & 1 != 0 {
                    x + 1
                } else {
                    x.saturating_sub(1)
                }
                .min(WIDE - 1);
                y = if pair & 2 != 0 {
                    y + 1
                } else {
                    y.saturating_sub(1)
                }
                .min(HIGH - 1);
                tiles[y][x] += 1;
            }
        }
        let edge = |name: &str| {
            let left = (WIDE - name.len()) / 2;
            let right = WIDE - name.len() - left;
            format!("+{}{name}{}+\n", "-".repeat(left), "-".repeat(right))
        };
        let mut name = format!("[{} {}]", title(key), bits(&plain));
        if name.len() > WIDE {
            name = format!("[{}]", title(key));
        }
        let mut out = edge(&name);
        for (at, row) in tiles.iter().enumerate() {
            out.push('|');
            out.extend(row.iter().enumerate().map(|(column, count)| {
                if (column, at) == (x, y) {
                    'E'
                } else if (column, at) == start {
                    'S'
                } else {
                    char::from(MARKS[(*count).min(MARKS.len() - 1)])
                }
            }));
            out += "|\n";
        }
        out + &edge(&format!("[{}]", self.0))
    }
}
/// A public key as the logs name it.
pub fn fingerprint(key: &[u8]) -> String {
    Print::USUAL.text(key)
}
/// The key that a certificate is for, or the key itself.
pub fn bare(key: &[u8]) -> Vec<u8> {
    Certificate::read(key).map_or_else(|_| key.to_vec(), |own| own.key)
}
/// The size of a public key, by which people know how strong it is.
pub fn bits(key: &[u8]) -> usize {
    match kind(key) {
        Some(Kind::P384) => 384,
        Some(Kind::P521) => 521,
        Some(Kind::Rsa) => rsa_bits(key).unwrap_or(0),
        _ => 256,
    }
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
        (Some(Kind::SkEd25519), false) => "ED25519-SK",
        (Some(Kind::SkEd25519), true) => "ED25519-SK-CERT",
        (Some(Kind::SkP256), false) => "ECDSA-SK",
        (Some(Kind::SkP256), true) => "ECDSA-SK-CERT",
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
    entry(text).map(|(key, _)| key)
}
/// The same with the comment, if there is one.
pub fn entry(text: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let word = |text: &'_ [u8]| {
        let text = text.trim_ascii_start();
        let end = text.iter().position(u8::is_ascii_whitespace);
        end.unwrap_or(text.len())
    };
    let text = text.trim_ascii_start();
    let (name, rest) = text.split_at(word(text));
    let rest = rest.trim_ascii_start();
    let (digits, comment) = rest.split_at(word(rest));
    let key = pem::decode(digits)?;
    let same = Fields(&key).string().is_ok_and(|own| own == name);
    same.then_some((key, comment.trim_ascii_start()))
}
/// Whether a public key has all its parts, and nothing behind them, in the one form that they have.
/// A key in two forms would be two keys for a list that takes one away, so a zero that has no
/// place in front of a number of RSA (RFC 4251 section 5) makes it none. One of a kind that is not
/// known here passes.
pub fn is_whole(key: &[u8]) -> bool {
    let fits = |kind: Kind| -> Result<bool> {
        let mut fields = Fields(key);
        let name = fields.string()?;
        let fits = match kind.curve() {
            Some((curve, _)) => {
                let (own, point) = (fields.string()?, fields.string()?);
                let sizes = (own.len(), point.len()) == (8, 1 + 2 * curve.size());
                sizes && name.ends_with(own) && point[0] == 4
            }
            None if kind == Kind::Ed25519 => fields.string()?.len() == 32,
            None if kind == Kind::SkEd25519 => {
                let own = fields.string()?;
                fields.string()?;
                own.len() == 32
            }
            None if kind == Kind::SkP256 => {
                let (own, point) = (fields.string()?, fields.string()?);
                fields.string()?;
                own == b"nistp256" && matches!(point, [4, rest @ ..] if rest.len() == 64)
            }
            None => {
                let mut number = || -> Result<bool> {
                    let digits = fields.string()?;
                    Ok(matches!(digits, [1..=127, ..] | [0, 128..=255, ..]))
                };
                number()? && number()?
            }
        };
        Ok(fits && fields.0.is_empty())
    };
    kind(key).is_none_or(|kind| fits(kind).unwrap_or(false))
}
/// Whether a public key is of a kind that has signatures here. A certificate is
/// not.
pub fn plain(key: &[u8]) -> bool {
    kind(key).is_some()
}
