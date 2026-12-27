//! What waxseal has to know about a certificate (RFC 5280), and the requests for one
//! (RFC 2986).
use bu_cipher::der::{self, Der};
use bu_cipher::{pem, private::Private, signature::Algorithm};
use std::io;

const COMMON_NAME: &[u8] = b"\x55\x04\x03";
const ALTERNATIVE_NAMES: &[u8] = b"\x55\x1d\x11";
const AUTHORITY_KEY: &[u8] = b"\x55\x1d\x23";
/// The extension for TLS features (RFC 7633).
const FEATURES: &[u8] = b"\x2b\x06\x01\x05\x05\x07\x01\x18";
/// extensionRequest (RFC 2985 section 5.4.2).
const EXTENSIONS: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x0e";
const EC_KEY: &[u8] = b"\x2a\x86\x48\xce\x3d\x02\x01";
const RSA_KEY: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x01";
const SHA256_WITH_RSA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0b";

pub struct Certificate {
    pub raw: Vec<u8>,
    /// As it stands in the certificate.
    pub serial: Vec<u8>,
    /// In seconds since 1970.
    pub begins: i64,
    pub ends: i64,
    pub issuer: Option<String>,
    /// The DNS names, the common name first if it is one of them.
    pub names: Vec<String>,
    /// "ECDSA", "RSA", or what the original calls another kind.
    pub key: &'static str,
    /// The identifier of the issuer's key.
    pub authority: Option<Vec<u8>>,
}
impl Certificate {
    pub fn read(raw: &[u8]) -> Option<Self> {
        let mut whole = Der::sequence(raw)?;
        let mut body = whole.seq()?;
        if body.peek() == Some(0xa0) {
            body.read(0xa0)?;
        }
        let serial = body.read(2)?.to_vec();
        body.seq()?;
        let issuer = common_name(body.seq()?);
        let mut dates = body.seq()?;
        let (begins, ends) = (dates.time()?, dates.time()?);
        let subject = common_name(body.seq()?);
        let mut key = body.seq()?;
        let key = match key.seq()?.oid()? {
            EC_KEY => "ECDSA",
            RSA_KEY => "RSA",
            _ => "unknown",
        };
        let (mut names, mut authority) = (Vec::new(), None);
        while let Some(tag) = body.peek() {
            let part = body.read(tag)?;
            if tag != 0xa3 {
                continue;
            }
            for (oid, value) in extensions(Der(part))? {
                match oid {
                    ALTERNATIVE_NAMES => names = dns_names(value)?,
                    AUTHORITY_KEY => {
                        let mut parts = Der::sequence(value)?;
                        if parts.peek() == Some(0x80) {
                            authority = Some(parts.read(0x80)?.to_vec());
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(subject) = subject {
            names.retain(|name| *name != subject);
            names.insert(0, subject);
        }
        Some(Self {
            raw: raw.to_vec(),
            serial,
            begins,
            ends,
            issuer,
            names,
            key,
            authority,
        })
    }
    /// The certificates in a PEM file.
    pub fn all(text: &[u8]) -> Option<Vec<Self>> {
        let blocks = pem::blocks(text).into_iter();
        let own = blocks.filter(|(label, _)| *label == b"CERTIFICATE");
        own.map(|(_, raw)| Self::read(&raw?)).collect()
    }
    /// The first certificate of a file, in PEM or DER.
    pub fn first(text: &[u8]) -> Option<Self> {
        if text.first() == Some(&48) {
            return Self::read(text);
        }
        Self::all(text)?.into_iter().next()
    }
    pub fn serial_text(&self) -> String {
        let digits: String = self.serial.iter().map(|b| format!("{b:02x}")).collect();
        let short = digits.trim_start_matches('0');
        if short.is_empty() { "0" } else { short }.into()
    }
    /// How a server knows it when it says when to renew (RFC 9773 section 4.1).
    pub fn identifier(&self) -> Option<String> {
        let authority = pem::encode_url(self.authority.as_ref()?);
        Some(format!("{authority}.{}", pem::encode_url(&self.serial)))
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
fn common_name(mut name: Der) -> Option<String> {
    let mut found = None;
    while name.peek().is_some() {
        let mut set = Der(name.read(49)?);
        while set.peek().is_some() {
            let mut pair = set.seq()?;
            if pair.oid()? == COMMON_NAME {
                found = Some(text(pair.read(pair.peek()?)?));
            }
        }
    }
    found
}
/// The identifier and the value of each.
fn extensions(mut outer: Der<'_>) -> Option<Vec<(&[u8], &[u8])>> {
    let (mut list, mut found) = (outer.seq()?, Vec::new());
    while list.peek().is_some() {
        let mut one = list.seq()?;
        let oid = one.oid()?;
        one.flag()?;
        found.push((oid, one.read(4)?));
    }
    Some(found)
}
fn dns_names(value: &[u8]) -> Option<Vec<String>> {
    let (mut list, mut names) = (Der::sequence(value)?, Vec::new());
    while let Some(tag) = list.peek() {
        let name = list.read(tag)?;
        if tag == 0x82 {
            names.push(text(name));
        }
    }
    Some(names)
}

/// A request for a certificate with these names, signed with the key that it is for.
pub fn request(key: &Private, names: &[String], staple: bool) -> io::Result<Vec<u8>> {
    let names: Vec<_> = names
        .iter()
        .map(|name| der::value(0x82, name.as_bytes()))
        .collect();
    let extension =
        |oid: &[u8], value: &[u8]| der::sequence(&[&der::value(6, oid), &der::value(4, value)]);
    let mut list = extension(ALTERNATIVE_NAMES, &der::value(48, &names.concat()));
    if staple {
        // status_request is TLS extension 5.
        list.extend(extension(FEATURES, &der::sequence(&[&der::integer(&[5])])));
    }
    let set = der::value(49, &der::value(48, &list));
    let attribute = der::sequence(&[&der::value(6, EXTENSIONS), &set]);
    // Version 1, which is 0, and no name of the subject.
    let info = der::sequence(&[
        &der::integer(&[0]),
        &der::sequence(&[]),
        &key.public(),
        &der::value(0xa0, &attribute),
    ]);
    let (algorithm, name) = match key {
        // The hash has to be the one that goes with the curve only in TLS 1.3, but every
        // authority takes SHA-256.
        Private::Curve(..) => (
            Algorithm::Ec(256),
            der::sequence(&[&der::value(6, b"\x2a\x86\x48\xce\x3d\x04\x03\x02")]),
        ),
        _ => (
            Algorithm::Pkcs1(256),
            der::sequence(&[&der::value(6, SHA256_WITH_RSA), &der::value(5, &[])]),
        ),
    };
    let signature = key.sign(algorithm, &info)?;
    let signature = signature.ok_or_else(|| io::Error::other("the key cannot sign a request"))?;
    let signature = der::value(3, &[&[0], &signature[..]].concat());
    Ok(der::sequence(&[&info, &name, &signature]))
}

/// Somebody's own request, as DER, and the names that it asks for.
pub fn read_request(file: &[u8]) -> Option<(Vec<u8>, Vec<String>)> {
    let raw = if file.first() == Some(&48) {
        file.to_vec()
    } else {
        let mut blocks = pem::blocks(file).into_iter();
        let own = |label: &[u8]| label.ends_with(b"CERTIFICATE REQUEST");
        blocks.find(|(label, _)| own(label))?.1?
    };
    let mut whole = Der::sequence(&raw)?;
    let mut info = whole.seq()?;
    info.integer().or(Some(&[]))?;
    let mut names: Vec<String> = common_name(info.seq()?).into_iter().collect();
    info.seq()?;
    if info.peek() == Some(0xa0) {
        let mut attributes = Der(info.read(0xa0)?);
        while attributes.peek().is_some() {
            let mut one = attributes.seq()?;
            if one.oid()? != EXTENSIONS {
                continue;
            }
            for (oid, value) in extensions(Der(one.read(49)?))? {
                if oid == ALTERNATIVE_NAMES {
                    for name in dns_names(value)? {
                        if !names.contains(&name) {
                            names.push(name);
                        }
                    }
                }
            }
        }
    }
    Some((raw, names))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_cipher::{ec, fresh};

    #[test]
    fn a_request_says_what_it_is_for() {
        let names = ["a.example.com".to_string(), "b.example.com".to_string()];
        for raw in [
            fresh::curve(ec::Name::P256).unwrap(),
            fresh::Rsa::new(1024).unwrap().info(),
        ] {
            let key = Private::der(&raw).unwrap();
            let made = request(&key, &names, true).unwrap();
            let (raw, own) = read_request(pem::encode("CERTIFICATE REQUEST", &made).as_bytes())
                .expect("a request");
            assert_eq!((raw, own), (made.clone(), names.to_vec()));
            assert!(made.windows(5).any(|part| part == b"\x30\x03\x02\x01\x05"));
        }
    }
}
