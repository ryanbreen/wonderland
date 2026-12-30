//! Certificates (draft-ietf-sshm-cert): a public key with a name, the users or hosts it is good
//! for, its times, and its limits, all of it signed by an authority, which is a plain key.
use super::{
    host::{self, Kind},
    wire::{Fields, Put},
    Error, Result,
};

/// What follows the name of a key, or of a signature, for a certificate.
pub const MARK: &str = "-cert-v01@openssh.com";
const USER: u32 = 1;
const HOST: u32 = 2;

/// A limit or a permission: its name, and the data that comes with it. What the data hold is up to
/// the name, and one that is not known here can have any.
pub type Setting<'a> = (&'a [u8], &'a [u8]);

pub struct Certificate<'a> {
    /// The key itself, in the form of SSH.
    pub key: Vec<u8>,
    pub serial: u64,
    /// Whether it is one of a host, and whether it is one of a user.
    pub host: bool,
    pub user: bool,
    pub id: &'a [u8],
    pub principals: Vec<&'a [u8]>,
    /// From this second of 1970's count on, and up to the one before the second number.
    pub after: u64,
    pub before: u64,
    /// The limits, of which each has to be known to whoever takes the certificate, and what the
    /// user may do.
    pub limits: Vec<Setting<'a>>,
    pub extensions: Vec<Setting<'a>>,
    /// The key of the authority, in the form of SSH.
    pub authority: &'a [u8],
    signed: &'a [u8],
    signature: &'a [u8],
}
impl<'a> Certificate<'a> {
    /// One that this authority is still to sign: for a key, for ever, and without a name.
    pub fn new(key: &[u8], authority: &'a [u8]) -> Self {
        Self {
            key: key.to_vec(),
            serial: 0,
            host: false,
            user: true,
            id: b"",
            principals: Vec::new(),
            after: 0,
            before: u64::MAX,
            limits: Vec::new(),
            extensions: Vec::new(),
            authority,
            signed: b"",
            signature: b"",
        }
    }
    /// The bytes of a new certificate, which `sign` makes the signature of. No other one has the
    /// same `nonce`, so that nobody can prepare for what gets signed.
    pub fn write(
        &self,
        nonce: &[u8; 32],
        sign: impl FnOnce(&[u8]) -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        let mut key = Fields(&self.key);
        let name = key.string()?;
        let mut out = Vec::new();
        // The names of security keys end with the domain already.
        let name = name.strip_suffix(b"@openssh.com").unwrap_or(name);
        out.string(&[name, MARK.as_bytes()].concat());
        out.string(nonce);
        out.extend(key.0);
        out.long(self.serial);
        out.number(if self.host { HOST } else { USER });
        out.string(self.id);
        let mut names = Vec::new();
        self.principals.iter().for_each(|name| names.string(name));
        out.string(&names);
        out.long(self.after);
        out.long(self.before);
        for settings in [&self.limits, &self.extensions] {
            // They stand in the order of their names.
            let mut settings = settings.clone();
            settings.sort_unstable();
            let mut own = Vec::new();
            for (name, data) in settings {
                own.string(name);
                own.string(data);
            }
            out.string(&own);
        }
        // Reserved.
        out.string(b"");
        out.string(self.authority);
        let signature = sign(&out)?;
        out.string(&signature);
        Ok(out)
    }
    /// Whether these bytes begin like a certificate of a kind that is known here.
    pub fn is(bytes: &[u8]) -> bool {
        Fields(bytes)
            .string()
            .is_ok_and(|name| kind(name).is_some())
    }
    /// Take a certificate apart. Its signature is still to be checked.
    pub fn read(bytes: &'a [u8]) -> Result<Self> {
        let mut fields = Fields(bytes);
        let name = fields.string()?;
        let kind = kind(name).ok_or(Error::Wrong("a certificate of an unknown kind"))?;
        // The nonce.
        fields.string()?;
        let start = fields.0;
        let parts = match kind {
            Kind::Ed25519 => 1,
            Kind::SkP256 => 3,
            _ => 2,
        };
        for _ in 0..parts {
            fields.string()?;
        }
        let mut key = Vec::new();
        key.string(plain(name));
        key.extend(&start[..start.len() - fields.0.len()]);
        let serial = fields.long()?;
        let role = fields.number()?;
        let id = fields.string()?;
        let principals = strings(fields.string()?)?;
        let (after, before) = (fields.long()?, fields.long()?);
        let limits = settings(fields.string()?)?;
        let extensions = settings(fields.string()?)?;
        // Reserved.
        fields.string()?;
        let authority = fields.string()?;
        let signed = &bytes[..bytes.len() - fields.0.len()];
        let signature = fields.string()?;
        if !fields.0.is_empty() {
            return Err(Error::Wrong("a certificate with more behind it"));
        }
        Ok(Self {
            key,
            serial,
            host: role == HOST,
            user: role == USER,
            id,
            principals,
            after,
            before,
            limits,
            extensions,
            authority,
            signed,
            signature,
        })
    }
    /// Whether this is one of the names that the certificate is for.
    pub fn names(&self, name: &[u8]) -> bool {
        self.principals.contains(&name)
    }
    /// The algorithm that the signature names, whether it is good or not.
    pub fn named(&self) -> &'a [u8] {
        Fields(self.signature).string().unwrap_or_default()
    }
    /// The algorithm of the authority's signature, when that signature is good. An authority that
    /// is a certificate itself has none.
    pub fn algorithm(&self) -> Option<&'a [u8]> {
        let algorithm = self.named();
        host::check(self.authority, algorithm, self.signed, self.signature).ok()?;
        Some(algorithm)
    }
}
/// The kind of the key in a certificate that has this name.
fn kind(name: &[u8]) -> Option<Kind> {
    let own = plain(name);
    Kind::named(own).filter(|_| own != name)
}
/// The name of a signature without the part that asks for a certificate.
pub fn plain(algorithm: &[u8]) -> &[u8] {
    match algorithm {
        b"sk-ssh-ed25519-cert-v01@openssh.com" => b"sk-ssh-ed25519@openssh.com",
        b"sk-ecdsa-sha2-nistp256-cert-v01@openssh.com" => b"sk-ecdsa-sha2-nistp256@openssh.com",
        _ => algorithm.strip_suffix(MARK.as_bytes()).unwrap_or(algorithm),
    }
}
/// The names of the signatures that go with a certificate of a key of this kind, the best first.
pub fn algorithms(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::P256 => &["ecdsa-sha2-nistp256-cert-v01@openssh.com"],
        Kind::P384 => &["ecdsa-sha2-nistp384-cert-v01@openssh.com"],
        Kind::P521 => &["ecdsa-sha2-nistp521-cert-v01@openssh.com"],
        Kind::Ed25519 => &["ssh-ed25519-cert-v01@openssh.com"],
        Kind::Rsa => &[
            "rsa-sha2-512-cert-v01@openssh.com",
            "rsa-sha2-256-cert-v01@openssh.com",
            "ssh-rsa-cert-v01@openssh.com",
        ],
        Kind::SkEd25519 => &["sk-ssh-ed25519-cert-v01@openssh.com"],
        Kind::SkP256 => &["sk-ecdsa-sha2-nistp256-cert-v01@openssh.com"],
    }
}
/// Whether a login with this key or certificate can name this algorithm.
pub fn signs(shown: &[u8], algorithm: &[u8]) -> bool {
    let all = match Certificate::read(shown) {
        Ok(own) => host::kind(&own.key).map(algorithms),
        Err(_) => host::kind(shown).map(Kind::signatures),
    };
    all.is_some_and(|all| all.iter().any(|own| own.as_bytes() == algorithm))
}

fn strings(bytes: &[u8]) -> Result<Vec<&[u8]>> {
    let mut fields = Fields(bytes);
    let mut found = Vec::new();
    while !fields.0.is_empty() {
        found.push(fields.string()?);
    }
    Ok(found)
}
/// The value in the data of a limit that has one: a string, and nothing behind it.
pub fn value(data: &[u8]) -> Option<&[u8]> {
    let mut fields = Fields(data);
    let value = fields.string().ok()?;
    fields.0.is_empty().then_some(value)
}
fn settings(bytes: &[u8]) -> Result<Vec<Setting<'_>>> {
    let mut fields = Fields(bytes);
    let mut found = Vec::new();
    while !fields.0.is_empty() {
        found.push((fields.string()?, fields.string()?));
    }
    Ok(found)
}
