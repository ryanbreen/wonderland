//! Signed messages (RFC 8945) and the keys that sign them.
use bu_dns::{
    text::unbase64,
    wire::{self, Message, Name, TSIG},
};

const ALGORITHMS: &[(&str, &str, &str, usize)] = &[
    ("hmac-md5", "hmac-md5.sig-alg.reg.int.", "md5", 64),
    (
        "hmac-md5.sig-alg.reg.int",
        "hmac-md5.sig-alg.reg.int.",
        "md5",
        64,
    ),
    ("hmac-sha1", "hmac-sha1.", "sha1", 64),
    ("hmac-sha224", "hmac-sha224.", "sha224", 64),
    ("hmac-sha256", "hmac-sha256.", "sha256", 64),
    ("hmac-sha384", "hmac-sha384.", "sha384", 128),
    ("hmac-sha512", "hmac-sha512.", "sha512", 128),
];
#[derive(Clone)]
pub struct Key {
    name: Name,
    algorithm: Name,
    hash: &'static str,
    block: usize,
    /// How many bytes of the MAC to send.
    keep: Option<usize>,
    secret: Vec<u8>,
}
impl Key {
    fn new(name: &str, algorithm: &str, secret: &str) -> Result<Self, &'static str> {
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
        let &(_, algorithm, hash, block) = found.ok_or("algorithm is unsupported")?;
        let mut name = wire::name(name.as_bytes(), &[0])?;
        name.make_ascii_lowercase();
        Ok(Self {
            name,
            algorithm: wire::name(algorithm.as_bytes(), &[0])?,
            hash,
            block,
            keep,
            secret: unbase64(secret).ok_or("bad base64 encoding")?,
        })
    }
    /// HMAC (RFC 2104).
    fn mac(&self, parts: &[&[u8]]) -> Vec<u8> {
        let hash = |parts: &[&[u8]]| {
            let mut digest = bu_hash::new(self.hash, None)?;
            parts.iter().for_each(|p| digest.update(p));
            Some(digest.finish())
        };
        let mut key = self.secret.clone();
        if key.len() > self.block {
            key = hash(&[&key]).unwrap_or_default();
        }
        key.resize(self.block, 0);
        let pad = |with: u8| key.iter().map(|b| b ^ with).collect::<Vec<_>>();
        let (inner, outer) = (pad(0x36), pad(0x5c));
        let all: Vec<&[u8]> = [&inner[..]]
            .into_iter()
            .chain(parts.iter().copied())
            .collect();
        let first = hash(&all).unwrap_or_default();
        hash(&[&outer, &first]).unwrap_or_default()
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
/// `[HMAC:]NAME:SECRET` from -y. A key that cannot be used says why, and the
/// query goes out without it.
pub fn argument(text: &str) -> Option<Option<Key>> {
    let parts: Vec<_> = text.splitn(3, ':').collect();
    let (algorithm, name, secret) = match parts[..] {
        [name, secret] => ("hmac-md5", name, secret),
        [algorithm, name, secret] => (algorithm, name, secret),
        _ => return None,
    };
    let key = Key::new(name, algorithm, secret);
    if let Err(why) = &key {
        if why.starts_with("algorithm") {
            bu_sys::eprintln!(";; Warning, ignoring invalid TSIG algorithm {algorithm}");
        }
        crate::say(&format!(";; Couldn't create key {name}: {why}\n"));
    }
    Some(key.ok())
}
/// The key of a file that holds `key "NAME" { algorithm HMAC; secret "KEY"; };`.
pub fn file(path: &[u8]) -> Result<Key, String> {
    use std::os::unix::ffi::OsStrExt;
    let text =
        std::fs::read_to_string(std::ffi::OsStr::from_bytes(path)).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "file not found".into(),
            _ => bu_inet::reason(&e).to_lowercase(),
        })?;
    let mut words = Vec::new();
    for line in text.lines() {
        let end = ["//", "#"].iter().filter_map(|c| line.find(c)).min();
        // A secret may hold two slashes in a row.
        let end = end.filter(|at| line[..*at].matches('"').count() % 2 == 0);
        let line = &line[..end.unwrap_or(line.len())];
        let spaced = line
            .replace('{', " { ")
            .replace('}', " } ")
            .replace(';', " ; ");
        words.extend(
            spaced
                .split_whitespace()
                .map(|w| w.trim_matches('"').to_owned()),
        );
    }
    let after = |word: &str| {
        let at = words.iter().position(|w| w == word)?;
        words.get(at + 1).cloned()
    };
    let field = |word: &str| after(word).ok_or_else(|| format!("no {word} in it"));
    let (name, algorithm, secret) = (field("key")?, field("algorithm")?, field("secret")?);
    Key::new(&name, &algorithm, &secret).map_err(Into::into)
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
