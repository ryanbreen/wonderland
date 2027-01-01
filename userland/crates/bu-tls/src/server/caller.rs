//! The certificate of a client, for a server that asks for one (RFC 8446 section 4.3.2, and RFC
//! 5246 section 7.4.4).
use super::*;
use crate::cert;

/// The kinds of keys that sign in TLS 1.2: RSA, and those on a curve (RFC 8422 section 5.5).
const KINDS: [u8; 2] = [1, 64];

/// Which clients may come back with their session, apart from those with a right certificate. All
/// others get a new chance to show one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Keeps {
    /// No others, since the server turns them away.
    Good,
    /// Those that showed none, too.
    Silent,
    /// Those that showed none, and those that no one vouches for, too.
    Unknown,
}

/// Which certificates a responder has to know as good (RFC 6960).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Asks {
    None,
    /// That of the client.
    First,
    /// Those of the authorities on the way too, apart from the last one.
    All,
}

/// Whose clients a server takes.
pub struct Callers {
    authorities: Authorities,
    revoked: Option<Revocations>,
    /// How many authorities may stand between a client and one that is trusted.
    depth: usize,
    keeps: Keeps,
    asks: Asks,
    /// The names of authorities that a client is told, each with its size.
    names: Vec<u8>,
    id: Vec<u8>,
    /// Whom it trusts, as a checksum.
    trust: Vec<u8>,
}
/// What a verdict is worth elsewhere: whom the site trusts, and which issuers are known with it.
pub(super) type Terms = (Vec<u8>, Asks);
impl Callers {
    /// SHOWN has the certificates of the authorities that a client hears of, and TRUSTED those
    /// of others that count too, both in PEM.
    pub fn new(
        shown: &[u8],
        trusted: &[u8],
        revoked: Option<&[u8]>,
        depth: usize,
        keeps: Keeps,
    ) -> Option<Self> {
        let mut names = Vec::new();
        for name in cert::subjects(shown) {
            let name = sized(2, &name);
            // More would not fit into the message.
            if names.len() + name.len() > 0xfff0 {
                break;
            }
            names.extend(name);
        }
        let both = [shown, b"\n", trusted].concat();
        let lists = revoked.unwrap_or_default();
        let depths = (depth as u64).to_be_bytes();
        let parts = [
            hash(256, &both),
            hash(256, lists),
            depths.to_vec(),
            vec![keeps as u8, revoked.is_some().into()],
        ];
        Some(Self {
            authorities: Authorities::read(&both).unwrap_or_default(),
            revoked: match revoked {
                Some(text) => Some(Revocations::read(text)?),
                None => None,
            },
            depth,
            keeps,
            asks: Asks::None,
            names,
            id: hash(256, &parts.concat()),
            trust: hash(256, &[&parts[..3].concat()[..], &parts[3][1..]].concat()),
        })
    }
    /// Say what a responder has to know, which `Caller::inquiries` then has.
    pub fn look_up(self, asks: Asks) -> Self {
        let id = hash(256, &[&self.id[..], &[asks as u8]].concat());
        Self { asks, id, ..self }
    }
    /// What a session has to do with that counts only here.
    pub(super) fn id(&self) -> &[u8] {
        &self.id
    }
    /// Those of OWN that a version has, or all that this crate has if it names none.
    fn schemes(modern: bool, own: &[u16]) -> Vec<u8> {
        let fits = |scheme: &u16| match (scheme, modern) {
            (0x81a..=0x81c, modern) => modern,
            (own, modern) if lattice::has(*own) => modern,
            (0x301 | 0x303, modern) => !modern,
            _ => true,
        };
        let own = match own {
            [] => &hello::SCHEMES,
            own => own,
        };
        let own = own.iter().copied().filter(fits);
        own.flat_map(u16::to_be_bytes).collect()
    }
    /// CertificateRequest.
    pub(super) fn request(&self, version: Version, schemes: &[u16]) -> Vec<u8> {
        let schemes = sized(2, &Self::schemes(version == Version::Tls13, schemes));
        let names = sized(2, &self.names);
        let body = match version {
            // The key alone says how a client signs (RFC 4346 section 7.4.4).
            Version::Tls10 | Version::Tls11 => [sized(1, &KINDS), names].concat(),
            Version::Tls12 => [sized(1, &KINDS), schemes, names].concat(),
            Version::Tls13 => {
                let mut ext = extension(13, &schemes);
                if !self.names.is_empty() {
                    ext.extend(extension(47, &names));
                }
                [vec![0], sized(2, &ext)].concat()
            }
        };
        message(13, &body)
    }
    /// Look at the chain of a client that has the key of its first certificate.
    pub(super) fn judge(&self, chain: &[Vec<u8>]) -> io::Result<Caller> {
        let lists = self.revoked.as_ref();
        let (verdict, path) = cert::client(chain, &self.authorities, lists, self.depth)?;
        let count = match self.asks {
            Asks::None => 0,
            Asks::First => 1,
            Asks::All => path.len(),
        };
        Ok(Caller {
            verdict,
            certificate: chain.first().cloned().unwrap_or_default(),
            issuers: path.into_iter().skip(1).take(count).collect(),
            refusal: None,
            terms: Some(self.terms()),
        })
    }
    pub(super) fn terms(&self) -> Terms {
        (self.trust.clone(), self.asks)
    }
    /// What the certificate of a client that another site judged is worth here. The verdict stands
    /// where both trust the same authorities, and all is known that a responder has to know. If not,
    /// only what is known of the chain counts, and what is missing is held against the client.
    pub(super) fn judge_again(&self, caller: &Caller) -> io::Result<Caller> {
        let terms = caller.terms.as_ref();
        if terms.is_some_and(|(trust, asks)| {
            *trust == self.trust && (self.asks == Asks::None || self.asks == *asks)
        }) {
            return Ok(caller.clone());
        }
        let chain = [std::slice::from_ref(&caller.certificate), &caller.issuers].concat();
        let own = self.judge(&chain)?;
        let refusal = caller.refusal;
        Ok(Caller { refusal, ..own })
    }
    /// Whether a client may take up its session again.
    pub(super) fn keeps(&self, caller: Option<&Caller>) -> bool {
        match caller {
            None => self.keeps != Keeps::Good,
            Some(own) => own.is_good() || self.keeps == Keeps::Unknown && own.is_unknown(),
        }
    }
}

/// Check that a client has the key of its certificate, from CertificateVerify and from what
/// that message signs.
pub(super) fn proven(
    chain: &[Vec<u8>],
    mut body: &[u8],
    modern: bool,
    text: &[u8],
) -> Result<(), Failure> {
    let scheme = number(&mut body, 2)? as u16;
    let signature = vector(&mut body, 2)?;
    ensure(body.is_empty())?;
    let proof = cert::Proof {
        modern,
        scheme,
        message: text,
        signature,
    };
    cert::proven(chain, &proof).map_err(|_| Failure(51, "bad signature"))
}

/// A client that showed a certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// Its certificate, in DER.
    pub certificate: Vec<u8>,
    /// What it is worth: 0, or what is wrong, as verify(1ssl) counts it.
    pub verdict: u8,
    /// Those of its issuers, as far as a responder has to know what is in front of them.
    pub(super) issuers: Vec<Vec<u8>>,
    /// What a responder has against it. Whoever asks the responder puts that here.
    pub refusal: Option<&'static str>,
    /// Whose verdict it is.
    pub(super) terms: Option<Terms>,
}
impl Caller {
    pub fn is_good(&self) -> bool {
        self.verdict == 0 && self.refusal.is_none()
    }
    /// What a responder has to be asked, now and each time that the client comes back.
    pub fn inquiries(&self) -> Vec<cert::Inquiry> {
        let path = [std::slice::from_ref(&self.certificate), &self.issuers].concat();
        cert::Inquiry::along(&path)
    }
    /// Whether nothing is wrong but that no one who is trusted vouches for it.
    pub fn is_unknown(&self) -> bool {
        matches!(self.verdict, 18..=21)
    }
    /// The verdict in words.
    pub fn text(&self) -> &'static str {
        self.refusal.unwrap_or_else(|| cert::text(self.verdict))
    }
}
