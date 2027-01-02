//! OpenPGP messages and certificates, RFC 9580, "Packet Syntax", and X.509
//! certificates and requests in DER, RFC 5280 and RFC 2986, by X.690.
use crate::{be16, be32, date, le32, say, Match};

pub fn identify(head: &[u8]) -> Option<Match> {
    der(head).or_else(|| match head[0] {
        0x8c | 0xc3 => password(head),
        0x84 | 0x85 | 0xc1 => session(head),
        3 => passwords(head),
        _ => certificate(head),
    })
}

/// The databases of KeePass, "KDBX 4" and "KDB File Format": two signatures, and in the
/// older format the flags, the version, a seed of 16 bytes, a vector of 16, the numbers of
/// groups and entries, a hash of 32, another seed of 32, and the number of rounds.
fn passwords(head: &[u8]) -> Option<Match> {
    let kind = head.strip_prefix(b"\x03\xd9\xa2\x9a")?;
    let mut text = b"Keepass password database".to_vec();
    match kind.get(..4)? {
        b"\x65\xfb\x4b\xb5" => {
            text.extend(b" 1.x KDB");
            let numbers = [
                (48, "groups"),
                (52, "entries"),
                (120, "key transformation rounds"),
            ];
            for (at, what) in numbers {
                let Some(count) = le32(head, at) else { break };
                say!(text, ", {count} {what}");
            }
        }
        b"\x67\xfb\x4b\xb5" => text.extend(b" 2.x KDBX"),
        [_, 0xfb, 0x4b, 0xb5] => {}
        _ => return None,
    }
    Some(Match::new(text, ""))
}

/// The packet at the start: its type, its body, and what follows. A body of
/// partial or unknown length has no place in the packets that are named here.
fn packet(bytes: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let &[tag, first, ..] = bytes else {
        return None;
    };
    let (kind, start, len) = match tag >> 6 {
        2 => match tag & 3 {
            0 => (tag >> 2 & 15, 2, first.into()),
            1 => (tag >> 2 & 15, 3, be16(bytes, 1)?.into()),
            2 => (tag >> 2 & 15, 5, be32(bytes, 1)?),
            _ => return None,
        },
        3 => match first {
            0..=191 => (tag & 63, 2, first.into()),
            192..=223 => {
                let len = (u32::from(first) - 192) * 256 + u32::from(*bytes.get(2)?) + 192;
                (tag & 63, 3, len)
            }
            255 => (tag & 63, 6, be32(bytes, 2)?),
            _ => return None,
        },
        _ => return None,
    };
    let rest = bytes.get(start..)?;
    let len = usize::try_from(len).ok()?;
    let body = &rest[..len.min(rest.len())];
    Some((kind, body, rest.get(len..).unwrap_or_default()))
}

/// Names for the first packets of a key and its certificate. The rest of them
/// depend on how the key has been used.
fn certificate(head: &[u8]) -> Option<Match> {
    let (kind @ (5 | 6), key, mut rest) = packet(head)? else {
        return None;
    };
    let (&version, &method) = (key.first()?, key.get(5)?);
    if !matches!(version, 4 | 6) {
        return None;
    }
    // Version 6 has the length of the key's own numbers before them.
    let numbers = if version == 6 { 10 } else { 6 };
    let named = match method {
        1 => Some("RSA (Encrypt or Sign"),
        2 => Some("RSA (Encrypt"),
        3 => Some("RSA (Sign"),
        16 => Some("El Gamal (Encrypt"),
        17 => Some("DSA ("),
        _ => None,
    };
    let method = match (named, method) {
        (Some(name), _) => {
            let comma = if name.ends_with('(') { "" } else { ", " };
            format!("{name}{comma}{} bits)", be16(key, numbers)?)
        }
        (_, 18) => "ECDH".into(),
        (_, 19) => "ECDSA".into(),
        (_, 22) => "EdDSA".into(),
        (_, 25) => "X25519".into(),
        (_, 26) => "X448".into(),
        (_, 27) => "Ed25519".into(),
        (_, 28) => "Ed448".into(),
        _ => return None,
    };
    let class = if kind == 5 { "Secret" } else { "Public" };
    let created = date(be32(key, 1)?);
    let mut out =
        format!("OpenPGP {class} Key Version {version}, Created {created}, {method}").into_bytes();
    for _ in 0..2 {
        let Some((kind, _, next)) = packet(rest) else {
            return Some(Match::new(out, ""));
        };
        let name = match kind {
            2 => "Signature",
            5 => "Secret Key",
            6 => "Public Key",
            7 => "Secret Subkey",
            12 => "Trust",
            13 => "User ID",
            14 => "Public Subkey",
            17 => "User Attribute",
            _ => return Some(Match::new(out, "")),
        };
        say!(out, "; {name}");
        rest = next;
    }
    out.extend(b"; OpenPGP Certificate");
    Some(Match::new(out, "application/pgp-keys").extensions("pgp/gpg/pkr/asd"))
}

/// A session key that a password opens, "Symmetric-Key Encrypted Session Key
/// Packet". The data that it is for has to follow.
fn password(head: &[u8]) -> Option<Match> {
    let (3, body, rest) = packet(head)? else {
        return None;
    };
    let &[4, cipher, method, hash, ..] = body else {
        return None;
    };
    if !matches!(packet_kind(rest)?, 1 | 3 | 9 | 18 | 20) {
        return None;
    }
    let (words, short) = match cipher {
        1 => ("IDEA ", "IDEA"),
        2 => ("TripleDES ", "3DES"),
        3 => ("CAST5 ", "CAST5"),
        4 => ("Blowfish ", "BLOWFISH"),
        7 => ("AES with 128-bit key ", "AES"),
        8 => ("AES with 192-bit key ", "AES192"),
        9 => ("AES with 256-bit key ", "AES256"),
        10 => ("Twofish with 256-bit key ", "TWOFISH"),
        11 => ("", "CAMELLIA128"),
        12 => ("", "CAMELLIA192"),
        13 => ("", "CAMELLIA256"),
        _ => return None,
    };
    // What GnuPG wrote for many years has an answer of its own.
    if (method, hash) == (3, 2) {
        let text = format!("GPG symmetrically encrypted data ({short} cipher)");
        return Some(Match::new(text, ""));
    }
    let mut out = format!("PGP symmetric key encrypted data - {words}").into_bytes();
    let (way, end) = match method {
        0 => return Some(Match::new(out.trim_ascii_end(), "")),
        1 => ("salted", ""),
        3 => ("salted & iterated", " ."),
        _ => return None,
    };
    let hash = match hash {
        1 => "MD5",
        2 => "SHA-1",
        3 => "RIPE-MD/160",
        8 => "SHA256",
        9 => "SHA384",
        10 => "SHA512",
        11 => "SHA224",
        12 => "SHA3-256",
        14 => "SHA3-512",
        _ => return None,
    };
    say!(out, "{way} - {hash}{end}");
    Some(Match::new(out, ""))
}

/// The type of the packet at the start, whatever its length.
fn packet_kind(bytes: &[u8]) -> Option<u8> {
    match bytes.first()? {
        tag @ 0xc0.. => Some(tag & 63),
        tag @ 0x80.. => Some(tag >> 2 & 15),
        _ => None,
    }
}

/// A session key for the holder of a key, "Public-Key Encrypted Session Key
/// Packet". The size is that of the encrypted number, rounded up.
fn session(head: &[u8]) -> Option<Match> {
    let (1, body, rest) = packet(head)? else {
        return None;
    };
    let (3, first, second, &method) =
        (*body.first()?, be32(body, 1)?, be32(body, 5)?, body.get(9)?)
    else {
        return None;
    };
    if !rest.is_empty() && !matches!(packet_kind(rest)?, 1 | 3 | 9 | 18 | 20) {
        return None;
    }
    let bits = || be16(body, 10).map(|bits| u32::from(bits).next_multiple_of(1024));
    let (name, words) = match method {
        1 => ("RSA", format!("RSA (Encrypt or Sign) {}b", bits()?)),
        2 => ("RSA", format!("RSA Encrypt-Only {}b", bits()?)),
        16 => ("Elgamal", format!("Elgamal Encrypt-Only {}b.", bits()?)),
        18 => ("ECDH", "ECDH".into()),
        _ => return None,
    };
    let out = format!("PGP {name} encrypted session key - keyid: {first:08X} {second:08X} {words}");
    Some(Match::new(out, ""))
}

/// The start of a value in DER: its tag, the length of its contents, and them.
fn value(bytes: &[u8]) -> Option<(u8, usize, &[u8])> {
    let &[tag, first, ..] = bytes else {
        return None;
    };
    let (len, start) = match first {
        0..=0x7f => (first.into(), 2),
        0x81 => (usize::from(*bytes.get(2)?), 3),
        0x82 => (be16(bytes, 2)?.into(), 4),
        _ => return None,
    };
    Some((tag, len, bytes.get(start..)?))
}

/// RFC 5652, sections 3 and 5.1: a sequence of the type "signed data", and the data, all of
/// it there. A size of 0x80 is one that is not told.
fn signature(head: &[u8]) -> Option<Match> {
    let (start, size) = match *head.first_chunk()? {
        [0x30, 0x80] => (2, 0),
        [0x30, size @ ..0x80] => (2, usize::from(size)),
        [0x30, places @ 0x81..=0x84] => {
            let digits = head.get(2..2 + usize::from(places & 15))?;
            let size = digits.iter().fold(0, |size, &b| size << 8 | usize::from(b));
            (2 + digits.len(), size)
        }
        _ => return None,
    };
    let kind = b"\x06\x09\x2a\x86\x48\x86\xf7\x0d\x01\x07\x02";
    let data = head.get(start..)?;
    (data.len() >= size && data.starts_with(kind))
        .then(|| Match::new("DER Encoded PKCS#7 Signed Data", "").extensions("RSA/DSA/EC"))
}

/// A certificate is a sequence whose first sequence starts with the version in
/// its own tag. A request is alike, with a bare version 1 and then a name.
fn der(head: &[u8]) -> Option<Match> {
    if let Some(found) = signature(head) {
        return Some(found);
    }
    let (0x30, outer, body) = value(head)? else {
        return None;
    };
    let (0x30, inner, body) = value(body)? else {
        return None;
    };
    if inner >= outer {
        return None;
    }
    if let Some(&[0xa0, 3, 2, 1, version @ 0..=2, 2]) = body.first_chunk() {
        let text = format!("Certificate, Version={}", version + 1);
        return Some(Match::new(text, ""));
    }
    let name = body.strip_prefix(&[2, 1, 0])?;
    let (0x30, _, name) = value(name)? else {
        return None;
    };
    // Each part of the name is a set of a sequence of an identifier.
    let (0x31, _, part) = value(name)? else {
        return None;
    };
    let (0x30, _, part) = value(part)? else {
        return None;
    };
    (value(part)?.0 == 6).then(|| Match::new("DER Encoded Certificate request", ""))
}
