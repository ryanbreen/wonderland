//! A server of LDAP (RFC 4511) for curl's cases. The base of a search says what
//! the server does.
use super::{
    mail::{Link, PASSWORD, USER},
    mailbox::redirected,
};
use std::io;

fn value(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let own = parts.concat();
    let size = own.len();
    let head = match size {
        0..=127 => vec![kind, size as u8],
        _ => vec![kind, 0x82, (size >> 8) as u8, size as u8],
    };
    [head, own].concat()
}
/// The type and the bytes of the first value, and what follows it.
fn first(bytes: &[u8]) -> io::Result<(u8, &[u8], &[u8])> {
    let short = || io::Error::other("a short value");
    let [kind, size, rest @ ..] = bytes else {
        return Err(short());
    };
    let (size, rest) = match (size, rest) {
        (0x81, [size, rest @ ..]) => (usize::from(*size), rest),
        (0x82, [high, low, rest @ ..]) => (usize::from(*high) << 8 | usize::from(*low), rest),
        (0..=127, rest) => (usize::from(*size), rest),
        _ => return Err(short()),
    };
    let (own, rest) = rest.split_at_checked(size).ok_or_else(short)?;
    Ok((*kind, own, rest))
}
/// A whole message.
fn heard(link: &mut Link) -> io::Result<Vec<u8>> {
    let mut all = link.take(2)?;
    if all[1] > 0x80 {
        let more = link.take(usize::from(all[1] & 0x7f))?;
        all.extend(more);
    }
    let size = match all[1..] {
        [size] | [0x81, size] => usize::from(size),
        [0x82, high, low] => usize::from(high) << 8 | usize::from(low),
        _ => return Err(io::Error::other("a long value")),
    };
    let own = link.take(size)?;
    Ok([all, own].concat())
}
fn result(kind: u8, code: u8, text: &str, more: &[u8]) -> Vec<u8> {
    let text = value(4, &[text.as_bytes()]);
    value(kind, &[&value(10, &[&[code]]), &value(4, &[]), &text, more])
}
fn entry(name: &[u8], attributes: &[(&str, &[&[u8]])]) -> Vec<u8> {
    let attributes = attributes.iter().map(|(name, values)| {
        let values: Vec<_> = values.iter().map(|own| value(4, &[own])).collect();
        let values = value(0x31, &[&values.concat()]);
        value(0x30, &[&value(4, &[name.as_bytes()]), &values])
    });
    let attributes = attributes.collect::<Vec<_>>().concat();
    value(0x64, &[&value(4, &[name]), &value(0x30, &[&attributes])])
}

pub(super) fn ldap(link: &mut Link, id: &str) -> io::Result<()> {
    if redirected(link, id, "ldap://127.0.0.1:29485/told")? {
        return Ok(());
    }
    loop {
        let message = heard(link)?;
        let (_, message, _) = first(&message)?;
        let (_, number, request) = first(message)?;
        let number = value(2, &[number]);
        let (kind, own, _) = first(request)?;
        link.note(request.escape_ascii().to_string());
        let mut say = |body: Vec<u8>| link.give(&value(0x30, &[&number, &body]));
        match kind {
            0x60 => {
                let (_, _, rest) = first(own)?;
                let (_, user, rest) = first(rest)?;
                let (way, proof, _) = first(rest)?;
                say(login(way, user, proof)?)?;
            }
            0x77 if id.ends_with("denied") => say(result(0x78, 52, "no TLS", &[]))?,
            0x77 => {
                say(result(0x78, 0, "", &[]))?;
                link.secure()?;
            }
            0x63 => {
                let base = String::from_utf8_lossy(first(own)?.1).into_owned();
                let told = link.told();
                let mut say = |body: Vec<u8>| link.give(&value(0x30, &[&number, &body]));
                let one = || entry(b"cn=one", &[("cn", &[b"one"])]);
                let mut end = result(0x65, 0, "", &[]);
                match &base[..] {
                    "" => {
                        let ways: &[&[u8]] = &[b"PLAIN", b"CRAM-MD5", b"OTHER"];
                        say(entry(b"", &[("supportedSASLMechanisms", ways)]))?;
                    }
                    "told" => {
                        let lines: Vec<_> = told.iter().map(String::as_bytes).collect();
                        say(entry(b"told", &[("said", &lines)]))?;
                    }
                    "forms" => {
                        say(one())?;
                        let odd: &[&[u8]] = &[
                            b"plain",
                            b"",
                            b" blank",
                            b"blank\t",
                            b"a\tb",
                            b"\0",
                            b"\xc3\xa9",
                            b":a",
                        ];
                        let own = [("odd", odd), ("jpeg;binary", &[b"a"]), ("no", &[])];
                        say(entry("cn=\u{e9}".as_bytes(), &own))?;
                        say(entry(b"", &[]))?;
                    }
                    // Another server has more, or a word on the way.
                    "elsewhere" => {
                        say(value(0x73, &[&value(4, &[b"ldap://b.test/x"])]))?;
                        say(value(0x79, &[]))?;
                        say(entry(b"cn=a\nDN: cn=b", &[("a", &[b"a\n\tb: c"])]))?;
                    }
                    "none" => end = result(0x65, 32, "not here", &[]),
                    "some" => {
                        say(one())?;
                        end = result(0x65, 4, "", &[]);
                    }
                    "cut" => return say(one()),
                    "away" => return Ok(()),
                    "broken" => return say(value(0x64, &[b"\x04\x09a"])),
                    _ => say(one())?,
                }
                say(end)?;
            }
            // The client leaves.
            _ => return Ok(()),
        }
    }
}
/// The answer to a login: a simple one, PLAIN, or CRAM-MD5.
fn login(way: u8, user: &[u8], proof: &[u8]) -> io::Result<Vec<u8>> {
    const CHALLENGE: &[u8] = b"<1.2@ldap.test>";
    let known = if way == 0x80 {
        match user {
            b"" => proof.is_empty(),
            b"busy" => return Ok(result(0x61, 51, "later", &[])),
            _ => user == USER.as_bytes() && proof == PASSWORD.as_bytes(),
        }
    } else {
        let (_, name, rest) = first(proof)?;
        let text = match rest {
            [] => None,
            rest => Some(first(rest)?.1),
        };
        let cram = || {
            let proof = bu_mac::hmac("md5", PASSWORD.as_bytes(), &[CHALLENGE]);
            format!("{USER} {}", bu_mac::hex(&proof))
        };
        match (name, text) {
            (b"CRAM-MD5", None) => {
                return Ok(result(0x61, 14, "", &value(0x87, &[CHALLENGE])));
            }
            (b"CRAM-MD5", Some(text)) => text == cram().as_bytes(),
            (b"PLAIN", Some(text)) => text == format!("\0{USER}\0{PASSWORD}").as_bytes(),
            _ => false,
        }
    };
    Ok(result(0x61, if known { 0 } else { 49 }, "", &[]))
}
