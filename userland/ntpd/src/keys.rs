//! Symmetric keys: the file of ntp.keys(5), and the message authentication
//! code that follows a packet (RFC 5905 section 7.3, RFC 8573, and RFC 4493).
use bu_cipher::siv::Cmac;
use std::collections::{BTreeMap, BTreeSet};

enum Kind {
    /// A digest over the key and then the message.
    Digest(&'static str),
    /// AES-CMAC, with a key of the cipher's length.
    Cmac,
}
struct Key {
    kind: Kind,
    secret: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Keys {
    table: BTreeMap<u16, Key>,
    trusted: BTreeSet<u16>,
    /// The key that may change this daemon through ntpq.
    pub control: Option<u16>,
    pub counts: Counts,
}
#[derive(Default)]
pub(super) struct Counts {
    pub lookups: u64,
    pub missing: u64,
    pub made: [u64; 2],
    pub checked: [u64; 2],
    pub failed: [u64; 2],
}

/// A digest is cut to this many bytes, so that the code cannot be taken for
/// an extension field (RFC 7822).
const LONGEST: usize = 20;

/// The names of digests in the key file, as OpenSSL spells them.
fn digest(name: &str) -> Option<&'static str> {
    Some(match name {
        "MD5" | "M" => "md5",
        "SHA1" | "SHA-1" | "SHA" => "sha1",
        "SHA224" | "SHA2-224" => "sha224",
        "SHA256" | "SHA2-256" => "sha256",
        "SHA384" | "SHA2-384" => "sha384",
        "SHA512" | "SHA2-512" => "sha512",
        "SHA512-256" | "SHA2-512/256" => "sha512-256",
        _ => return None,
    })
}
fn cipher(name: &str) -> Option<usize> {
    Some(match name {
        "AES" | "AES-128" | "AES128" | "AES-128-CBC" | "AES128CMAC" | "AES-128-CMAC" => 16,
        "AES-192" | "AES192" | "AES-192-CBC" => 24,
        "AES-256" | "AES256" | "AES-256-CBC" => 32,
        _ => return None,
    })
}

impl Keys {
    /// Replace the table by the lines of a key file. A line that cannot be
    /// used leaves its key out, and `say` hears why. It may hold a secret in any
    /// place, so what it has there is not repeated.
    pub fn load(&mut self, text: &[u8], say: &mut dyn FnMut(String)) {
        self.table.clear();
        for (index, line) in text.split(|b| *b == b'\n').enumerate() {
            let place = index + 1;
            let line = line.split(|b| *b == b'#').next().unwrap_or_default();
            let mut words = line.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty());
            let Some(number) = words.next() else { continue };
            let name = String::from_utf8_lossy(number);
            let id = match name.parse::<u32>() {
                Ok(id @ 1..=65535) => id as u16,
                _ => {
                    say(format!("line {place} has no number of a key from 1 to 65535, not used"));
                    continue;
                }
            };
            let Some(kind) = words.next() else {
                say(format!("no key type for key {id}"));
                continue;
            };
            let kind = String::from_utf8_lossy(kind).to_ascii_uppercase();
            let Some(secret) = words.next() else {
                say(format!("no key for key {id}"));
                continue;
            };
            // Longer ones are written in base 16.
            let mut secret = if secret.len() <= 20 {
                secret.to_vec()
            } else {
                match unhex(secret) {
                    Some(secret) => secret,
                    None => {
                        say(format!("key {id} is over 20 characters and not whole bytes in base 16, not used"));
                        continue;
                    }
                }
            };
            secret.truncate(32);
            let kind = if let Some(name) = digest(&kind) {
                Kind::Digest(name)
            } else if let Some(size) = cipher(&kind) {
                if secret.len() != size {
                    say(format!("CMAC key {id} has {} bytes and not {size}, padded or cut", secret.len()));
                }
                secret.resize(size, 0);
                Kind::Cmac
            } else {
                say(format!("line {place} has an unknown type for key {id}, not used"));
                continue;
            };
            self.table.insert(id, Key { kind, secret });
        }
        say(format!("added {} keys", self.table.len()));
    }
    pub fn trust(&mut self, first: u16, last: u16) {
        self.trusted.extend(first.max(1)..=last);
    }
    pub fn trusted(&self) -> usize {
        self.trusted.len()
    }
    pub fn len(&self) -> usize {
        self.table.len()
    }
    pub fn has(&self, id: u16) -> bool {
        self.table.contains_key(&id)
    }
    pub fn usable(&self, id: u16) -> bool {
        self.trusted.contains(&id) && self.has(id)
    }

    fn code(key: &Key, message: &[u8]) -> Vec<u8> {
        match key.kind {
            Kind::Digest(name) => {
                let mut code = bu_mac::digest(name, &[&key.secret, message]);
                code.truncate(LONGEST);
                code
            }
            Kind::Cmac => Cmac::new(&key.secret).hash(message).to_vec(),
        }
    }
    /// Put the number of a key and the code of the message behind it. Without
    /// that key there is no code, and the other side will not take the packet.
    pub fn sign(&mut self, id: u16, message: &mut Vec<u8>) {
        self.counts.lookups += 1;
        let code = match self.table.get(&id) {
            Some(key) => {
                self.counts.made[usize::from(matches!(key.kind, Kind::Cmac))] += 1;
                Self::code(key, message)
            }
            None => {
                self.counts.missing += 1;
                Vec::new()
            }
        };
        message.extend(u32::from(id).to_be_bytes());
        message.extend(code);
    }
    /// The trusted key that made the code behind the first `size` bytes.
    pub fn check(&mut self, packet: &[u8], size: usize) -> Option<u16> {
        let (message, rest) = packet.split_at_checked(size)?;
        let (id, code) = rest.split_at_checked(4)?;
        let id = u16::try_from(u32::from_be_bytes(id.try_into().unwrap())).ok()?;
        self.counts.lookups += 1;
        let Some(key) = self.table.get(&id).filter(|_| self.trusted.contains(&id)) else {
            self.counts.missing += 1;
            return None;
        };
        let which = usize::from(matches!(key.kind, Kind::Cmac));
        self.counts.checked[which] += 1;
        let good = !code.is_empty() && bu_mac::same(code, &Self::code(key, message));
        self.counts.failed[which] += u64::from(!good);
        good.then_some(id)
    }
}

pub(super) fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    text.chunks(2)
        .map(|pair| match pair {
            [high, low] => Some(digit(*high)? << 4 | digit(*low)?),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_needs_its_trusted_key_and_its_message() {
        let mut keys = Keys::default();
        let mut said = Vec::new();
        keys.load(b"1 MD5 apple\n# no\n2 sha256 cherry # x\n5 AES 00112233445566778899aabbccddeeff\n70000 MD5 x\n0 MD5 x\n3 MD5\n4 FOO x\n6 MD5 012345678901234567890z\n7 M last", &mut |line| said.push(line));
        assert_eq!((keys.len(), said.len()), (4, 6), "{said:?}");
        keys.trust(1, 5);
        for (id, size) in [(1, 20), (2, 24), (5, 20)] {
            let mut packet = vec![7; 48];
            keys.sign(id, &mut packet);
            assert_eq!(packet.len(), 48 + size);
            assert_eq!(keys.check(&packet, 48), Some(id));
            packet[3] ^= 1;
            assert_eq!(keys.check(&packet, 48), None);
        }
        // A key that is there but not trusted, one that is not there, and no code.
        let mut packet = vec![7; 48];
        keys.sign(7, &mut packet);
        assert_eq!(keys.check(&packet, 48), None);
        let mut packet = vec![7; 48];
        keys.sign(3, &mut packet);
        assert_eq!((packet.len(), keys.check(&packet, 48)), (52, None));
        assert_eq!(keys.check(&[7; 50], 48), None);
    }
}
