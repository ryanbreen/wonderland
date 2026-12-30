//! Keys as JSON (RFC 7517 and 7518), and what they sign (RFC 7515).
use bu_cipher::der::Der;
use bu_cipher::{ec, fresh, hash, hmac, pem, private::Private, rsa, signature::Algorithm};
use bu_hash::{Digest, Md5};
use bu_json::Json;
use std::io;

/// A private key with its public half as JSON.
pub struct Signer {
    key: Private,
    /// Only what RFC 7638 counts, so that its text is what the thumbprint is of: the
    /// names of an object come out in order.
    pub public: Json,
    algorithm: &'static str,
    bits: usize,
}
fn field(bytes: &[u8]) -> Json {
    pem::encode_url(bytes).into()
}
impl Signer {
    pub fn new(key: Private) -> Option<Self> {
        let (public, algorithm, bits) = match &key {
            Private::Rsa(own) => {
                let (n, e) = own.public();
                let e = e.to_be_bytes();
                let zeros = e.iter().take_while(|b| **b == 0).count();
                let public = [
                    ("kty", "RSA".into()),
                    ("n", field(n)),
                    ("e", field(&e[zeros..])),
                ];
                (Json::object(public), "RS256", 256)
            }
            Private::Curve(name, _) => {
                let (curve, algorithm, bits) = match name {
                    ec::Name::P256 => ("P-256", "ES256", 256),
                    ec::Name::P384 => ("P-384", "ES384", 384),
                    ec::Name::P521 => ("P-521", "ES512", 512),
                    _ => return None,
                };
                let info = key.public();
                let point = &info[info.len() - 2 * name.size()..];
                let (x, y) = point.split_at(name.size());
                let public = [
                    ("kty", "EC".into()),
                    ("crv", curve.into()),
                    ("x", field(x)),
                    ("y", field(y)),
                ];
                (Json::object(public), algorithm, bits)
            }
            Private::Edwards(..) | Private::Exchange(_) => return None,
        };
        Some(Self {
            key,
            public,
            algorithm,
            bits,
        })
    }
    /// The name of an account with this key. The original looks for the account there.
    pub fn id(&self) -> String {
        let mut digest = Md5::new();
        digest.update(pem::encode("PUBLIC KEY", &self.key.public()).as_bytes());
        digest.digest().iter().map(|b| format!("{b:02x}")).collect()
    }
    /// What the answer to a challenge ends with (RFC 7638).
    pub fn thumbprint(&self) -> String {
        pem::encode_url(&hash(256, self.public.to_string().as_bytes()))
    }
    /// A message with its signature. The header names the key by `kid`, or has it whole.
    pub fn sign(
        &self,
        kid: Option<&str>,
        nonce: &str,
        url: &str,
        payload: &str,
    ) -> io::Result<String> {
        let key = match kid {
            Some(kid) => ("kid", kid.into()),
            None => ("jwk", self.public.clone()),
        };
        let header = Json::object([
            ("alg", self.algorithm.into()),
            key,
            ("nonce", nonce.into()),
            ("url", url.into()),
        ]);
        let header = pem::encode_url(header.to_string().as_bytes());
        let payload = pem::encode_url(payload.as_bytes());
        let message = format!("{header}.{payload}");
        let signature = match &self.key {
            Private::Curve(name, _) => {
                self.key.pair(self.bits, message.as_bytes()).map(|(r, s)| {
                    // Each number takes as many bytes as the curve has.
                    let whole = |n: Vec<u8>| {
                        let mut out = vec![0; name.size().saturating_sub(n.len())];
                        out.extend(&n[n.len().saturating_sub(name.size())..]);
                        out
                    };
                    [whole(r), whole(s)].concat()
                })
            }
            key => key.sign(Algorithm::Pkcs1(self.bits), message.as_bytes())?,
        };
        let signature = signature.ok_or_else(|| io::Error::other("the key cannot sign"))?;
        Ok(message_of(header, payload, &signature))
    }
}
fn message_of(header: String, payload: String, signature: &[u8]) -> String {
    Json::object([
        ("protected", header.into()),
        ("payload", payload.into()),
        ("signature", field(signature)),
    ])
    .to_string()
}
/// The proof that an account of the authority's own is ours (RFC 8555 section 7.3.4).
pub fn bind(signer: &Signer, kid: &str, secret: &[u8], url: &str) -> Option<Json> {
    let header = [
        ("alg", "HS256".into()),
        ("kid", kid.into()),
        ("url", url.into()),
    ];
    let header = pem::encode_url(Json::object(header).to_string().as_bytes());
    let payload = pem::encode_url(signer.public.to_string().as_bytes());
    let mac = hmac(256, secret, format!("{header}.{payload}").as_bytes());
    Json::parse(&message_of(header, payload, &mac)).ok()
}

/// A new key for an account, as private_key.json has it.
pub fn account(bits: usize) -> io::Result<Json> {
    let key = fresh::Rsa::new(bits)?;
    Ok(Json::object([
        ("kty", "RSA".into()),
        ("n", field(&key.n)),
        ("e", field(&key.e)),
        ("d", field(&key.d)),
        ("p", field(&key.p)),
        ("q", field(&key.q)),
        ("dp", field(&key.dp)),
        ("dq", field(&key.dq)),
        ("qi", field(&key.qi)),
    ]))
}
/// Read such a file.
pub fn read(json: &Json) -> Option<Signer> {
    let Json::Object(fields) = json else {
        return None;
    };
    let part = |name: &str| match fields.get(name) {
        Some(Json::String(text)) => pem::decode_url(text),
        _ => None,
    };
    let kind = |name: &str, word: &str| matches!(fields.get(name), Some(Json::String(text)) if text == word);
    if kind("kty", "EC") {
        let curves = [
            ("P-256", ec::Name::P256),
            ("P-384", ec::Name::P384),
            ("P-521", ec::Name::P521),
        ];
        let (_, name) = curves.into_iter().find(|(word, _)| kind("crv", word))?;
        let scalar = name.key(&part("d")?)?;
        return Signer::new(Private::Curve(name, scalar));
    }
    if !kind("kty", "RSA") {
        return None;
    }
    let e = part("e")?
        .iter()
        .try_fold(0u32, |n, b| n.checked_mul(256).map(|n| n | u32::from(*b)))?;
    let mut key = rsa::Private::new(&part("n")?, e, &part("d")?)?;
    if let (Some(p), Some(q), Some(qi)) = (part("p"), part("q"), part("qi")) {
        key = key.with(&p, &q, &qi);
    }
    Signer::new(Private::Rsa(key))
}

/// The kinds of key that a certificate can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Rsa(usize),
    Curve(ec::Name),
}
impl Kind {
    pub fn curve(name: &str) -> Option<Self> {
        Some(Self::Curve(match name {
            "secp256r1" => ec::Name::P256,
            "secp384r1" => ec::Name::P384,
            "secp521r1" => ec::Name::P521,
            _ => return None,
        }))
    }
    /// A new key, as a PEM file.
    pub fn make(self) -> io::Result<String> {
        let raw = match self {
            Self::Rsa(bits) => fresh::Rsa::new(bits)?.info(),
            Self::Curve(name) => fresh::curve(name)?,
        };
        Ok(pem::encode("PRIVATE KEY", &raw))
    }
    /// The kind of a key that is there.
    pub fn of(key: &Private) -> Option<Self> {
        match key {
            Private::Rsa(key) => Some(Self::Rsa(key.bits())),
            Private::Curve(name, _) => Some(Self::Curve(*name)),
            Private::Edwards(..) | Private::Exchange(_) => None,
        }
    }
}
/// The key of a certificate's public half, to see whether a private key goes with it.
pub fn matches(key: &Private, certificate: &[u8]) -> bool {
    let own = || {
        let mut body = Der::sequence(certificate)?.seq()?;
        if body.peek() == Some(0xa0) {
            body.read(0xa0)?;
        }
        body.read(2)?;
        for _ in 0..4 {
            body.seq()?;
        }
        Some(body.element(48)?.0 == key.public())
    };
    own().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The key and the thumbprint of RFC 7638 section 3.1.
    #[test]
    fn the_thumbprint_of_the_rfc() {
        let n = "0vx7agoebGcQSuuPiLJXZptN9nndrQmbXEps2aiAFbWhM78LhWx4cbbfAAtVT86zwu1RK7aPFFxuhDR1L6\
                 tSoc_BJECPebWKRXjBZCiFV4n3oknjhMstn64tZ_2W-5JsGY4Hc5n9yBXArwl93lqt7_RN5w6Cf0h4QyQ5v\
                 -65YGjQR0_FDW2QvzqY368QQMicAtaSqzs8KJZgnYb9c7d0zgdAZHzu6qMQvRL5hajrn1n91CbOpbISD08q\
                 NLyrdkt-bFTWhAI4vMQFh6WeZu0fM4lFd2NcRwr3XPksINHaQ-G_xBniIqbw0Ls1jF44-csFCur-kEgU8aw\
                 apJzKnqDKgw";
        let key = rsa::Private::new(&pem::decode_url(n).unwrap(), 65537, &[3]).unwrap();
        let signer = Signer::new(Private::Rsa(key)).unwrap();
        assert_eq!(
            signer.thumbprint(),
            "NzbLsXh8uDCcd-6MNwXF4W_7noWXFZAfHkxZsRGC9Xs"
        );
    }

    #[test]
    fn an_account_key_comes_back() {
        let made = account(1024).unwrap();
        let signer = read(&Json::parse(&made.to_string()).unwrap()).unwrap();
        let Json::Object(own) = &made else { panic!() };
        let Json::Object(public) = &signer.public else {
            panic!()
        };
        assert!(public
            .iter()
            .all(|(name, value)| own[name].to_string() == value.to_string()));
        assert!(signer.sign(None, "n", "u", "{}").is_ok());
    }
}
