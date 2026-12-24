//! A private key and its certificates in one file (PKCS #12, RFC 7292).
use super::cert::Der;
use super::locked::{self, Opened, Shut};
use std::borrow::Cow;

/// The most that a file can have, which is far over what a chain needs.
const LIMIT: usize = 1 << 20;
/// Bags in bags, and values in values.
const DEPTH: usize = 16;

const DATA: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x01";
const ENCRYPTED: &[u8] = b"\x2a\x86\x48\x86\xf7\x0d\x01\x07\x06";

/// What a package has: private keys and certificates, in its order.
#[derive(Default)]
pub(super) struct Package {
    pub(super) keys: Vec<Vec<u8>>,
    pub(super) certificates: Vec<Vec<u8>>,
}

/// One value of BER, and what follows it. Some programs write packages with
/// lengths that only an end mark tells, and with strings in pieces.
fn value<'a>(out: &mut Vec<u8>, input: &'a [u8], depth: usize) -> Option<&'a [u8]> {
    let (&tag, rest) = input.split_first()?;
    let (&len, mut rest) = rest.split_first()?;
    if tag & 31 == 31 || depth == 0 {
        return None;
    }
    let mut body = None;
    if len != 128 {
        let mut size = usize::from(len);
        if len > 128 {
            let (count, after) = rest.split_at_checked(size - 128)?;
            size = count.iter().try_fold(0usize, |size, &b| {
                Some(size.checked_mul(256)? + usize::from(b))
            })?;
            rest = after;
        }
        let (own, after) = rest.split_at_checked(size)?;
        (body, rest) = (Some(own), after);
    } else if tag & 32 == 0 {
        return None;
    }
    let string = tag & 0xdf == 4;
    let mut contents = Vec::new();
    if tag & 32 == 0 {
        contents.extend(body?);
    } else {
        let mut inside = body.unwrap_or(rest);
        loop {
            match (body, inside) {
                (Some(_), []) => break,
                (None, [0, 0, after @ ..]) => {
                    rest = after;
                    break;
                }
                _ => {}
            }
            let start = contents.len();
            inside = value(&mut contents, inside, depth - 1)?;
            if string {
                // The pieces of a string make one.
                let mut piece = Der(&contents[start..]);
                let piece = piece.read(4)?.to_vec();
                contents.truncate(start);
                contents.extend(piece);
            }
        }
    }
    out.push(if string { 4 } else { tag });
    let size = contents.len().to_be_bytes();
    let zeros = size.iter().take_while(|b| **b == 0).count();
    if contents.len() > 127 {
        out.push(128 + (size.len() - zeros) as u8);
        out.extend(&size[zeros..]);
    } else {
        out.push(contents.len() as u8);
    }
    out.extend(contents);
    Some(rest)
}
/// The bytes of a string whose tag is that of a field and no longer tells that
/// it is a string, so that `value` leaves its pieces apart.
fn implicit<'a>(own: &mut Der<'a>) -> Option<Cow<'a, [u8]>> {
    if own.peek() != Some(0xa0) {
        return own.read(0x80).map(Cow::Borrowed);
    }
    let mut pieces = Der(own.read(0xa0)?);
    let mut whole = Vec::new();
    while !pieces.0.is_empty() {
        whole.extend(pieces.read(4)?);
    }
    Some(Cow::Owned(whole))
}
/// The same value in DER, if it is not in it already.
fn plain(raw: &[u8]) -> Option<Cow<'_, [u8]>> {
    if raw.len() > LIMIT {
        return None;
    }
    let mut out = Vec::new();
    let rest = value(&mut out, raw, DEPTH)?;
    if !rest.is_empty() {
        return None;
    }
    Some(if out == raw {
        Cow::Borrowed(raw)
    } else {
        Cow::Owned(out)
    })
}

/// The type of a ContentInfo, and what is inside it.
fn content<'a>(info: &mut Der<'a>) -> Option<(&'a [u8], Der<'a>)> {
    let mut info = info.seq()?;
    Some((info.oid()?, Der(info.read(0xa0)?)))
}

/// Read a package. A file that is none gives `Shut::Broken`.
pub(super) fn read(raw: &[u8], password: &[u8]) -> Opened<Package> {
    let raw = plain(raw).ok_or(Shut::Broken)?;
    let shape = || {
        let mut seq = Der::sequence(&raw)?;
        seq.number().filter(|version| *version == 3)?;
        let (kind, mut inside) = content(&mut seq)?;
        let safe = inside.read(4).filter(|_| kind == DATA)?;
        Some((safe, seq))
    };
    let (safe, mut rest) = shape().ok_or(Shut::Broken)?;
    let mut wide = locked::wide(password);
    if let Some(mac) = rest.seq() {
        if !locked::sealed(mac, safe, password, &wide)? {
            // An empty password can also be none at all, without its zero.
            if !password.is_empty() || !locked::sealed(mac, safe, password, &[])? {
                return Err(Shut::Seal);
            }
            wide.clear();
        }
    }
    let safe = plain(safe).ok_or(Shut::Broken)?;
    let mut list = Der::sequence(&safe).ok_or(Shut::Broken)?;
    let mut found = Package::default();
    while !list.0.is_empty() {
        let (kind, mut inside) = content(&mut list).ok_or(Shut::Broken)?;
        let text = match kind {
            DATA => inside.read(4).ok_or(Shut::Broken)?.to_vec(),
            ENCRYPTED => {
                let mut parts = || {
                    let mut data = inside.seq()?;
                    data.number()?;
                    let mut own = data.seq()?;
                    own.oid().filter(|kind| *kind == DATA)?;
                    Some((own.seq()?, implicit(&mut own)?))
                };
                let (how, data) = parts().ok_or(Shut::Broken)?;
                locked::open(how, &data, password, &wide)?
            }
            _ => continue,
        };
        let text = plain(&text).ok_or(Shut::Broken)?;
        found.bags(&text, password, &wide, DEPTH)?;
    }
    Ok(found)
}
impl Package {
    /// SafeContents (section 4.2).
    fn bags(&mut self, raw: &[u8], password: &[u8], wide: &[u8], depth: usize) -> Opened<()> {
        let mut list = Der::sequence(raw).ok_or(Shut::Broken)?;
        while !list.0.is_empty() {
            let (kind, mut inside) = content(&mut list).ok_or(Shut::Broken)?;
            let Some(kind) = kind.strip_prefix(b"\x2a\x86\x48\x86\xf7\x0d\x01\x0c\x0a\x01") else {
                continue;
            };
            match kind {
                [1] => self.keys.push(inside.0.to_vec()),
                [2] => self.keys.push(locked::key(inside.0, password, wide)?),
                [3] => {
                    let mut own = inside.seq().ok_or(Shut::Broken)?;
                    // Only X.509, and not SDSI.
                    if own.oid() == Some(b"\x2a\x86\x48\x86\xf7\x0d\x01\x09\x16\x01") {
                        let inside = own.read(0xa0).and_then(|raw| Der(raw).read(4));
                        self.certificates.push(inside.ok_or(Shut::Broken)?.to_vec());
                    }
                }
                [6] if depth > 0 => self.bags(inside.0, password, wide, depth - 1)?,
                _ => {}
            }
        }
        Ok(())
    }
}

#[test]
fn ber_becomes_der() {
    let pieces =
        b"\x30\x80\xa0\x80\x24\x80\x04\x02ab\x04\x01c\x00\x00\x00\x00\x02\x81\x01\x05\x00\x00";
    assert_eq!(
        plain(pieces).unwrap()[..],
        b"\x30\x0a\xa0\x05\x04\x03abc\x02\x01\x05"[..]
    );
    // The tag of a field hides that the pieces make a string.
    let field = plain(b"\xa0\x80\x04\x02ab\x24\x80\x04\x01c\x00\x00\x00\x00").unwrap();
    assert_eq!(implicit(&mut Der(&field)).as_deref(), Some(&b"abc"[..]));
    assert_eq!(implicit(&mut Der(b"\x80\x01a")).as_deref(), Some(&b"a"[..]));
    let long = [&b"\x04\x81\x80"[..], &[7; 128]].concat();
    assert!(matches!(plain(&long), Some(Cow::Borrowed(_))));
    for bad in [
        &b"\x30\x80\x02\x01\x05"[..],
        b"\x04\x80\x00\x00",
        b"\x30\x03\x02\x05\x01",
        b"\x04\x89\xff\xff\xff\xff\xff\xff\xff\xff\xff",
        b"\x24\x03\x02\x01\x05",
        b"\x02\x01\x05\x00",
    ] {
        assert!(plain(bad).is_none(), "{bad:x?}");
    }
    let deep = [[0x30, 0x80].repeat(40), vec![0; 80]].concat();
    assert!(plain(&deep).is_none());
}
