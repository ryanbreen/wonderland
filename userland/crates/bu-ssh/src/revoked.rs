//! The keys of RevokedKeys and of RevokedHostKeys: a list of public keys, or a revocation list as `ssh-keygen -k` makes
//! it. The form of the second is known from what that program writes for each kind of entry.
use super::{
    certificate::Certificate,
    key::{self, lines},
    wire::Fields,
    Error, Result,
};

const MARK: &[u8] = b"SSHKRL\n\0";
/// The parts of a revocation list, and those of its part about certificates.
const CERTIFICATES: u8 = 1;
const KEYS: u8 = 2;
const SHA1: u8 = 3;
const SHA256: u8 = 5;
const SERIALS: u8 = 0x20;
const RANGE: u8 = 0x21;
const BITS: u8 = 0x22;
const NAMES: u8 = 0x23;

/// Whether the list has the key, or the certificate that came with it, or the key of that one's
/// authority. An error says that the list cannot be read, and then any key could be on it.
pub fn holds(
    list: &[u8],
    key: &[u8],
    certificate: Option<&Certificate>,
) -> std::result::Result<bool, &'static str> {
    let keys = [Some(key), certificate.map(|c| c.authority)];
    if let Some(list) = list.strip_prefix(MARK) {
        let found = whole(list, &keys, certificate);
        return found.map_err(|_| "it is damaged, or has entries of an unknown kind");
    }
    let mut found = false;
    for line in lines(list) {
        let known = key::line(line).ok_or("a line is not a key")?;
        // A certificate stands for its key.
        let known = match Certificate::is(&known) {
            true => {
                Certificate::read(&known)
                    .map_err(|_| "a line is not a key")?
                    .key
            }
            false => known,
        };
        found |= keys.contains(&Some(&known));
    }
    Ok(found)
}

/// Read all of the list, also after an entry that fits, so that a damaged one never passes.
fn whole(
    list: &[u8],
    keys: &[Option<&[u8]>; 2],
    certificate: Option<&Certificate>,
) -> Result<bool> {
    let mut fields = Fields(list);
    if fields.number()? != 1 {
        return Err(Error::Wrong("a list of another version"));
    }
    // The number of the list, its time, its flags, a reserved field, and a comment.
    (fields.long()?, fields.long()?, fields.long()?);
    (fields.string()?, fields.string()?);
    let mut found = false;
    while !fields.0.is_empty() {
        let kind = fields.byte()?;
        let mut part = Fields(fields.string()?);
        if kind == CERTIFICATES {
            found |= certificates(part, certificate)?;
            continue;
        }
        while !part.0.is_empty() {
            let own = part.string()?;
            let mut keys = keys.iter().flatten();
            found |= match kind {
                KEYS => keys.any(|key| *key == own),
                SHA1 => keys.any(|key| bu_cipher::hash(160, key) == own),
                SHA256 => keys.any(|key| bu_cipher::hash(256, key) == own),
                _ => return Err(Error::Wrong("an unknown part")),
            };
        }
    }
    Ok(found)
}
/// The certificates of one authority, or of any without one.
fn certificates(mut part: Fields, certificate: Option<&Certificate>) -> Result<bool> {
    let authority = part.string()?;
    part.string()?;
    let about = certificate.filter(|c| authority.is_empty() || c.authority == authority);
    let mut found = false;
    while !part.0.is_empty() {
        let kind = part.byte()?;
        let mut own = Fields(part.string()?);
        let is = |test: &dyn Fn(&Certificate) -> bool| about.is_some_and(test);
        match kind {
            SERIALS => {
                while !own.0.is_empty() {
                    let serial = own.long()?;
                    found |= is(&|c| c.serial == serial);
                }
            }
            RANGE => {
                let range = own.long()?..=own.long()?;
                found |= is(&|c| range.contains(&c.serial));
            }
            // A number whose bits stand for the serials from the first one on.
            BITS => {
                let (first, bits) = (own.long()?, own.integer()?);
                let has = |at: u64| {
                    let byte = usize::try_from(at / 8).ok()?;
                    Some(bits.iter().rev().nth(byte)? >> (at % 8) & 1 == 1)
                };
                let test = |c: &Certificate| c.serial.checked_sub(first).and_then(has);
                found |= is(&|c| test(c) == Some(true));
            }
            NAMES => {
                while !own.0.is_empty() {
                    let name = own.string()?;
                    found |= is(&|c| c.id == name);
                }
            }
            _ => return Err(Error::Wrong("an unknown part")),
        }
        if matches!(kind, RANGE | BITS) && !own.0.is_empty() {
            return Err(Error::Wrong("a part with more behind it"));
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One of the keys, certificates, and revocation lists that ssh-keygen made.
    fn made(name: &str) -> Vec<u8> {
        let text = include_str!("../tests/data/certificates.txt");
        let mut lines = text.lines().filter_map(|line| line.split_once(' '));
        let (_, text) = lines.find(|(own, _)| *own == name).expect(name);
        bu_cipher::pem::decode(text.as_bytes()).unwrap()
    }

    #[test]
    fn each_kind_of_entry_revokes_its_own() {
        let (key, ok, two) = (made("u_ed25519"), made("ok"), made("two"));
        let [ok, two] = [&ok, &two].map(|bytes| Certificate::read(bytes).unwrap());
        // Whether a list has the key alone, a certificate of the number 7, and one of the number 9.
        for (name, found) in [
            ("krl-serial", [false, true, false]),
            ("krl-range", [false, true, true]),
            ("krl-bits", [false, true, true]),
            ("krl-other", [false, false, true]),
            ("krl-id", [false, true, false]),
            ("krl-ca2", [false, false, false]),
            ("krl-key", [true, true, true]),
            ("krl-sha1", [true, true, true]),
            ("krl-sha256", [true, true, true]),
            ("krl-authority", [false, true, true]),
            ("krl-empty", [false, false, false]),
        ] {
            let list = made(name);
            let is = |of| holds(&list, &key, of);
            assert_eq!(
                [is(None), is(Some(&ok)), is(Some(&two))],
                found.map(Ok),
                "{name}"
            );
            // A list that is not whole says nothing, or says that it is not.
            for end in 0..list.len() {
                let _ = holds(&list[..end], &key, Some(&ok));
            }
            let most = &list[..list.len() - 1];
            assert_eq!(holds(most, &key, None).is_err(), true, "{name}");
        }
    }
}
