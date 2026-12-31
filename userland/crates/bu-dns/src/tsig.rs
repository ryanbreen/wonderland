//! Signed messages (RFC 8945) and the keys that sign them.
use crate::{
    text::unbase64,
    wire::{self, Message, Name, TSIG},
};

/// What a key's algorithm can be called, its name in a message, and its hash.
const ALGORITHMS: &[(&str, &str, &str)] = &[
    ("hmac-md5", "hmac-md5.sig-alg.reg.int.", "md5"),
    (
        "hmac-md5.sig-alg.reg.int",
        "hmac-md5.sig-alg.reg.int.",
        "md5",
    ),
    ("hmac-sha1", "hmac-sha1.", "sha1"),
    ("hmac-sha224", "hmac-sha224.", "sha224"),
    ("hmac-sha256", "hmac-sha256.", "sha256"),
    ("hmac-sha384", "hmac-sha384.", "sha384"),
    ("hmac-sha512", "hmac-sha512.", "sha512"),
];
#[derive(Clone)]
pub struct Key {
    name: Name,
    algorithm: Name,
    hash: &'static str,
    /// How many bytes of the MAC to send.
    keep: Option<usize>,
    secret: Vec<u8>,
}
impl Key {
    /// A key with its secret in base64.
    pub fn new(name: &str, algorithm: &str, secret: &str) -> Result<Self, &'static str> {
        let find = |text: &str| {
            let text = text.trim_end_matches('.');
            ALGORITHMS.iter().find(|a| a.0.eq_ignore_ascii_case(text))
        };
        let (found, keep) = match find(algorithm) {
            Some(a) => (Some(a), None),
            None => {
                let (start, bits) = algorithm.rsplit_once('-').unwrap_or_default();
                let bits = bits
                    .parse::<usize>()
                    .ok()
                    .filter(|b| b % 8 == 0 && *b >= 80);
                (bits.and(find(start)), bits.map(|b| b / 8))
            }
        };
        let &(_, algorithm, hash) = found.ok_or("algorithm is unsupported")?;
        let mut name = wire::name(name.as_bytes(), &[0])?;
        name.make_ascii_lowercase();
        Ok(Self {
            name,
            algorithm: wire::name(algorithm.as_bytes(), &[0])?,
            hash,
            keep,
            secret: unbase64(secret).ok_or("bad base64 encoding")?,
        })
    }
    fn mac(&self, parts: &[&[u8]]) -> Vec<u8> {
        bu_mac::hmac(self.hash, &self.secret, parts)
    }
    /// The record's fields that the MAC covers besides the message.
    fn variables(&self, times: &[u8], error: &[u8]) -> Vec<u8> {
        // The class is ANY, and the TTL is 0.
        [
            &self.name[..],
            &[0, 255, 0, 0, 0, 0],
            &self.algorithm,
            times,
            error,
        ]
        .concat()
    }
    /// Sign a query, and give the MAC that its reply's MAC starts from.
    pub fn sign(&self, query: &mut Vec<u8>, now: u64) -> Vec<u8> {
        let mut times = now.to_be_bytes()[2..].to_vec();
        times.extend(300u16.to_be_bytes());
        let mut mac = self.mac(&[query, &self.variables(&times, &[0; 4])]);
        mac.truncate(self.keep.unwrap_or(mac.len()));
        let mut data = [
            &self.algorithm[..],
            &times,
            &(mac.len() as u16).to_be_bytes(),
            &mac,
        ]
        .concat();
        data.extend(&query[..2]);
        data.extend([0; 4]);
        query.extend(&self.name);
        query.extend(TSIG.to_be_bytes());
        query.extend([0, 255, 0, 0, 0, 0]);
        query.extend((data.len() as u16).to_be_bytes());
        query.extend(data);
        query[11] += 1;
        mac
    }
}
/// The code with which a server says why it does not take a signature: 16 for a wrong one, 17
/// for a key that it does not know, and 18 for a clock that is off. 0 is no complaint.
pub fn complaint(m: &Message) -> u16 {
    let code = m.tsig.as_ref().and_then(|(record, _)| {
        // After the algorithm: times, the MAC with its length, and the ID.
        let at = wire::name_len(&record.data)? + 8;
        let len = record.data.get(at..at + 2)?;
        let at = at + 4 + usize::from(u16::from_be_bytes([len[0], len[1]]));
        let code = record.data.get(at..at + 2)?;
        Some(u16::from_be_bytes([code[0], code[1]]))
    });
    code.unwrap_or(0)
}
/// The check of the replies to one query. A transfer has several, and each
/// signature then covers the messages since the one before it.
pub struct Check<'a> {
    key: &'a Key,
    last: Vec<u8>,
    first: bool,
    unsigned: Vec<u8>,
}
impl<'a> Check<'a> {
    pub fn new(key: &'a Key, last: Vec<u8>) -> Self {
        Self {
            key,
            last,
            first: true,
            unsigned: Vec::new(),
        }
    }
    pub fn reply(&mut self, bytes: &[u8], m: &Message) -> Result<(), &'static str> {
        const NONE: &str = "expected a TSIG or SIG(0)";
        let failed = "tsig verify failure";
        let Some((record, start)) = &m.tsig else {
            if self.first {
                return Err(NONE);
            }
            self.unsigned.extend(bytes);
            return Ok(());
        };
        let name = record.name.to_ascii_lowercase();
        let rest = record.data.get(self.key.algorithm.len()..).ok_or(failed)?;
        let same = record
            .data
            .to_ascii_lowercase()
            .starts_with(&self.key.algorithm);
        if name != self.key.name || !same || rest.len() < 16 {
            return Err(failed);
        }
        let (times, rest) = rest.split_at(8);
        let len = usize::from(rest[0]) << 8 | usize::from(rest[1]);
        let (mac, rest) = rest[2..].split_at_checked(len).ok_or(failed)?;
        if rest.len() < 6 {
            return Err(failed);
        }
        // The message as it was before the record: without it in the count,
        // and with the ID that the record keeps.
        let mut message = bytes[..*start].to_vec();
        message[..2].copy_from_slice(&rest[..2]);
        let count = u16::from_be_bytes([message[10], message[11]]) - 1;
        message[10..12].copy_from_slice(&count.to_be_bytes());
        let before = [&(self.last.len() as u16).to_be_bytes()[..], &self.last].concat();
        let after = match self.first {
            true => self.key.variables(times, &rest[2..]),
            false => times.to_vec(),
        };
        let want = self.key.mac(&[&before, &self.unsigned, &message, &after]);
        // A server that does not take the key signs nothing.
        if mac.is_empty() && rest[2..4] != [0, 0] {
            return Err("tsig indicates error");
        }
        if mac.len() < 10.max(want.len() / 2) || want.get(..mac.len()) != Some(mac) {
            return Err(failed);
        }
        let signed = times[..6].iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
        let fudge = u64::from(times[6]) << 8 | u64::from(times[7]);
        if signed.abs_diff(crate::now().as_secs()) > fudge {
            return Err("clocks are unsynchronized");
        }
        if rest[2..4] != [0, 0] {
            return Err("tsig indicates error");
        }
        self.last = mac.to_vec();
        self.first = false;
        self.unsigned.clear();
        Ok(())
    }
}
