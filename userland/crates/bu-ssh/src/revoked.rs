//! The keys of RevokedKeys and of RevokedHostKeys: a list of public keys, or a revocation list as `ssh-keygen -k` makes
//! it. The form of the second is known from what that program writes for each kind of entry.
use super::{
    certificate::Certificate,
    key::{self, lines},
    wire::{Fields, Put},
    Error, Result,
};
use std::collections::{BTreeMap, BTreeSet};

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
    let mut found = false;
    walk(list, &mut |entry| {
        let is = |test: &dyn Fn(&[u8]) -> bool| keys.iter().flatten().any(|key| test(key));
        // An entry without an authority is about the certificates of all.
        let of = |authority: &[u8], test: &dyn Fn(&Certificate) -> bool| {
            certificate
                .is_some_and(|c| (authority.is_empty() || c.authority == authority) && test(c))
        };
        found |= match entry {
            Entry::Key(own) => is(&|key| key == own),
            Entry::Sha1(own) => is(&|key| bu_cipher::hash(160, key) == own),
            Entry::Sha256(own) => is(&|key| bu_cipher::hash(256, key) == own),
            Entry::Serials(authority, first, last) => {
                of(authority, &|c| (first..=last).contains(&c.serial))
            }
            Entry::Name(authority, name) => of(authority, &|c| c.id == name),
        };
    })?;
    Ok(found)
}

/// What a list takes away.
enum Entry<'a> {
    Key(&'a [u8]),
    Sha1(&'a [u8]),
    Sha256(&'a [u8]),
    /// The certificates of an authority, which is empty for any, from one serial number to another.
    Serials(&'a [u8], u64, u64),
    Name(&'a [u8], &'a [u8]),
}
/// Give each entry of a list, whose mark is taken off, to `each`. What comes back is the number of
/// the list, its time, and its comment.
fn walk<'a>(list: &'a [u8], each: &mut dyn FnMut(Entry<'a>)) -> Result<(u64, u64, &'a [u8])> {
    let mut fields = Fields(list);
    if fields.number()? != 1 {
        return Err(Error::Wrong("a list of another version"));
    }
    let (number, time) = (fields.long()?, fields.long()?);
    // The flags, and a reserved field.
    (fields.long()?, fields.string()?);
    let comment = text(&mut fields)?;
    while !fields.0.is_empty() {
        let kind = fields.byte()?;
        let mut part = Fields(fields.string()?);
        // An unknown part is damage even when nothing is in it.
        let (size, entry): (_, fn(&'a [u8]) -> Entry<'a>) = match kind {
            CERTIFICATES => {
                certificates(part, each)?;
                continue;
            }
            KEYS => (None, Entry::Key),
            SHA1 => (Some(20), Entry::Sha1),
            SHA256 => (Some(32), Entry::Sha256),
            _ => return Err(Error::Wrong("an unknown part")),
        };
        while !part.0.is_empty() {
            let own = part.string()?;
            if size.is_some_and(|size| own.len() != size) {
                return Err(Error::Wrong("a hash of another size"));
            }
            if kind == KEYS {
                sound(own)?;
            }
            each(entry(own));
        }
    }
    Ok((number, time, comment))
}
/// A text, which cannot have a zero in it.
fn text<'a>(fields: &mut Fields<'a>) -> Result<&'a [u8]> {
    let own = fields.string()?;
    match own.contains(&0) {
        true => Err(Error::Wrong("a text with a zero")),
        false => Ok(own),
    }
}
/// A damaged key takes no one's access away, and whoever wrote the list meant another one. One of a
/// kind that is not known here counts as it is, and the rest of the list does too.
fn sound(own: &[u8]) -> Result<()> {
    let named = Fields(own).string().is_ok_and(|name| !name.is_empty());
    match named && key::is_whole(own) {
        true => Ok(()),
        false => Err(Error::Wrong("an entry that is no key")),
    }
}
/// The certificates of one authority, or of any without one.
fn certificates<'a>(mut part: Fields<'a>, each: &mut dyn FnMut(Entry<'a>)) -> Result<()> {
    let authority = part.string()?;
    // Measured: only the key of an authority has to be of a kind that is known.
    if !authority.is_empty() {
        sound(authority)?;
        if !key::plain(authority) {
            return Err(Error::Wrong("an authority of an unknown kind"));
        }
    }
    part.string()?;
    // Measured: no list can name the number 0, which a certificate without a number has.
    let serials = |first, last| match first {
        0 => Err(Error::Wrong("the serial number 0")),
        _ => Ok(Entry::Serials(authority, first, last)),
    };
    while !part.0.is_empty() {
        let kind = part.byte()?;
        let mut own = Fields(part.string()?);
        match kind {
            SERIALS => {
                while !own.0.is_empty() {
                    let serial = own.long()?;
                    each(serials(serial, serial)?);
                }
            }
            RANGE => {
                let (first, last) = (own.long()?, own.long()?);
                if first > last {
                    return Err(Error::Wrong("a range that ends before it begins"));
                }
                each(serials(first, last)?);
            }
            // A number whose bits stand for the serials from the first one on.
            BITS => {
                let (first, bits) = (own.long()?, own.integer()?);
                let mut begun = None;
                let end = 8 * bits.len() as u64;
                for at in 0..=end {
                    let byte = bits.iter().nth_back((at / 8) as usize);
                    let is = byte.is_some_and(|byte| byte >> (at % 8) & 1 == 1);
                    let serial = first.checked_add(at);
                    match (is, begun) {
                        (true, None) => {
                            begun = Some(serial.ok_or(Error::Wrong("a number that is too large"))?);
                        }
                        (false, Some(from)) => {
                            let last = serial.map_or(u64::MAX, |serial| serial - 1);
                            each(serials(from, last)?);
                            begun = None;
                        }
                        _ => {}
                    }
                }
            }
            NAMES => {
                while !own.0.is_empty() {
                    each(Entry::Name(authority, text(&mut own)?));
                }
            }
            _ => return Err(Error::Wrong("an unknown part")),
        }
        if matches!(kind, RANGE | BITS) && !own.0.is_empty() {
            return Err(Error::Wrong("a part with more behind it"));
        }
    }
    Ok(())
}

/// Certificates of one authority that are taken away.
#[derive(Default)]
pub struct Withdrawn {
    /// Where each range of serial numbers begins, and where it ends. No two of them touch.
    serials: BTreeMap<u64, u64>,
    pub names: BTreeSet<Vec<u8>>,
}
impl Withdrawn {
    pub fn serials(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.serials.iter().map(|(first, last)| (*first, *last))
    }
    /// Take away the serial numbers from the first to the last one.
    pub fn take(&mut self, mut first: u64, mut last: u64) {
        // Ranges that this one meets or touches become a part of it.
        let near = last.saturating_add(1);
        while let Some((from, to)) = self.serials.range(..=near).next_back() {
            let (from, to) = (*from, *to);
            if to.saturating_add(1) < first {
                break;
            }
            self.serials.remove(&from);
            (first, last) = (first.min(from), last.max(to));
        }
        self.serials.insert(first, last);
    }
}
/// A revocation list that can grow.
#[derive(Default)]
pub struct List {
    pub number: u64,
    /// When it was made, in seconds since 1970.
    pub time: u64,
    pub comment: Vec<u8>,
    pub keys: BTreeSet<Vec<u8>>,
    pub sha1: BTreeSet<Vec<u8>>,
    pub sha256: BTreeSet<Vec<u8>>,
    /// The certificates of each authority, whose key is empty for any of them.
    pub authorities: Vec<(Vec<u8>, Withdrawn)>,
}
impl List {
    /// Read a list. None is for a file that is none.
    pub fn read(list: &[u8]) -> Option<Result<Self>> {
        let list = list.strip_prefix(MARK)?;
        let mut own = Self::default();
        let done = walk(list, &mut |entry| match entry {
            Entry::Key(key) => drop(own.keys.insert(key.to_vec())),
            Entry::Sha1(hash) => drop(own.sha1.insert(hash.to_vec())),
            Entry::Sha256(hash) => drop(own.sha256.insert(hash.to_vec())),
            Entry::Serials(authority, first, last) => own.of(authority).take(first, last),
            Entry::Name(authority, name) => {
                own.of(authority).names.insert(name.to_vec());
            }
        });
        Some(done.map(|(number, time, comment)| {
            (own.number, own.time, own.comment) = (number, time, comment.to_vec());
            own
        }))
    }
    /// The certificates of an authority.
    pub fn of(&mut self, authority: &[u8]) -> &mut Withdrawn {
        let mut all = self.authorities.iter();
        let at = all.position(|(own, _)| own == authority);
        let at = at.unwrap_or_else(|| {
            let new = (authority.to_vec(), Withdrawn::default());
            self.authorities.push(new);
            self.authorities.len() - 1
        });
        &mut self.authorities[at].1
    }
    pub fn write(&self) -> Vec<u8> {
        let mut out = MARK.to_vec();
        out.number(1);
        for field in [self.number, self.time, 0] {
            out.long(field);
        }
        out.string(b"");
        out.string(&self.comment);
        for (authority, own) in &self.authorities {
            let mut part = Vec::new();
            part.string(authority);
            part.string(b"");
            Run::write(own.serials(), &mut part);
            if !own.names.is_empty() {
                section(&mut part, NAMES, &strings(&own.names));
            }
            section(&mut out, CERTIFICATES, &part);
        }
        for (kind, own) in [
            (KEYS, &self.keys),
            (SHA1, &self.sha1),
            (SHA256, &self.sha256),
        ] {
            if !own.is_empty() {
                section(&mut out, kind, &strings(own));
            }
        }
        out
    }
}
fn section(out: &mut Vec<u8>, kind: u8, data: &[u8]) {
    out.push(kind);
    out.string(data);
}
fn strings(all: &BTreeSet<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    all.iter().for_each(|own| out.string(own));
    out
}

/// Serial numbers that stand together in a list, in the form that takes the least room.
enum Run {
    /// Each with its own number.
    Each(Vec<u64>),
    Range(u64, u64),
    /// A bit for each number from the first one on: the ranges in it.
    Bits(Vec<(u64, u64)>),
}
impl Run {
    /// The most numbers that one map of bits is about. OpenSSH reads no longer ones.
    const MOST: u64 = 16_000;
    /// The bytes of a map from one number to another, and those of its place, its size, and its
    /// kind.
    fn map(first: u64, last: u64) -> Option<u64> {
        let far = last - first;
        (far < Self::MOST).then_some(far / 8 + 1 + 1)
    }
    const MAP: u64 = 5 + 8 + 4;

    fn write(ranges: impl Iterator<Item = (u64, u64)>, out: &mut Vec<u8>) {
        let mut runs: Vec<Self> = Vec::new();
        for (first, last) in ranges {
            let one = first == last;
            // What this one takes alone: a number, a range, or a map of its own.
            let alone = match runs.last() {
                Some(Self::Each(_)) if one => 8,
                _ if one => 5 + 8,
                _ => (5 + 16).min(Self::map(first, last).map_or(u64::MAX, |own| own + Self::MAP)),
            };
            // And together with what is before it.
            match runs.last_mut() {
                Some(Self::Bits(own)) => {
                    let (from, to) = (own[0].0, own[own.len() - 1].1);
                    let more = Self::map(from, last);
                    if more.is_some_and(|more| more <= Self::map(from, to).unwrap_or(0) + alone) {
                        own.push((first, last));
                        continue;
                    }
                }
                Some(Self::Each(own)) => {
                    let before = own[own.len() - 1];
                    let saved = if own.len() == 1 { 5 + 8 } else { 8 };
                    let both = Self::map(before, last);
                    if both.is_some_and(|both| both + Self::MAP <= saved + alone) {
                        own.pop();
                        if own.is_empty() {
                            runs.pop();
                        }
                        runs.push(Self::Bits(vec![(before, before), (first, last)]));
                        continue;
                    }
                    if one {
                        own.push(first);
                        continue;
                    }
                }
                _ => {}
            }
            runs.push(match one {
                true => Self::Each(vec![first]),
                false if alone < 5 + 16 => Self::Bits(vec![(first, last)]),
                false => Self::Range(first, last),
            });
        }
        for run in runs {
            let mut own = Vec::new();
            let kind = match run {
                Self::Each(all) => {
                    all.iter().for_each(|serial| own.long(*serial));
                    SERIALS
                }
                Self::Range(first, last) => {
                    own.long(first);
                    own.long(last);
                    RANGE
                }
                Self::Bits(all) => {
                    let first = all[0].0;
                    let size = (all[all.len() - 1].1 - first) as usize / 8 + 1;
                    let mut bits = vec![0; size];
                    for at in all.iter().flat_map(|(from, to)| from - first..=to - first) {
                        bits[size - 1 - at as usize / 8] |= 1 << (at % 8);
                    }
                    own.long(first);
                    own.integer(&bits);
                    BITS
                }
            };
            section(out, kind, &own);
        }
    }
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
            assert!(holds(most, &key, None).is_err(), "{name}");
        }
    }

    /// Debian's sshd and `ssh-keygen -Q` take and refuse the same ones, but for a part 0x39 with an
    /// extension that they may skip.
    #[test]
    fn a_damaged_list_is_refused_however_little_is_in_it() {
        let (key, whole) = (made("u_ed25519"), made("krl-other"));
        let with = |kind, data: &[u8]| {
            let mut list = whole.clone();
            section(&mut list, kind, data);
            let fine = holds(&list, &key, None).is_ok();
            assert_eq!(List::read(&list).unwrap().is_ok(), fine);
            fine
        };
        let known = [KEYS, SHA1, SHA256];
        for kind in (0..=u8::MAX).filter(|kind| *kind != CERTIFICATES) {
            assert_eq!(with(kind, b""), known.contains(&kind), "{kind}");
            assert!(!with(kind, b"abcd"), "{kind}");
        }
        assert!(!with(CERTIFICATES, b""));
        // A key that is none protects from nothing.
        let entry = |own: &[u8]| {
            let mut out = Vec::new();
            out.string(own);
            out
        };
        assert!(with(KEYS, &entry(&key)));
        for bad in [b"", &key[..key.len() - 1], &[&key[..], b"\0"].concat()] {
            assert!(!with(KEYS, &entry(bad)));
        }
        // One of another kind is an entry like any other, but no key of an authority.
        let other = [entry(b"ssh-dss"), entry(b"numbers")].concat();
        assert!(with(KEYS, &[entry(&other), entry(&key)].concat()));
        assert!(with(CERTIFICATES, &[entry(&key), entry(b"")].concat()));
        assert!(!with(CERTIFICATES, &[entry(&other), entry(b"")].concat()));
        let certificates = |kind, data: &[u8]| {
            let mut part = Vec::new();
            part.string(b"");
            part.string(b"");
            section(&mut part, kind, data);
            with(CERTIFICATES, &part)
        };
        for kind in 0..=u8::MAX {
            let fine = [SERIALS, NAMES].contains(&kind);
            assert_eq!(certificates(kind, b""), fine, "{kind}");
        }
        let range = |first: u64, last: u64| [first.to_be_bytes(), last.to_be_bytes()].concat();
        assert!(certificates(RANGE, &range(5, 5)) && !certificates(RANGE, &range(6, 5)));
        // No list names the number 0, in whatever form.
        assert!(!certificates(RANGE, &range(0, 5)) && !certificates(SERIALS, &range(5, 0)));
        let bits = |number: &[u8]| {
            let mut out = 0u64.to_be_bytes().to_vec();
            out.string(number);
            certificates(BITS, &out)
        };
        assert!(bits(b"\x02") && !bits(b"\x01"));
        // A text without a line revokes nothing. One that is a part of the mark is no such text.
        for text in ["", "\n", "# one\n\n# two\n"] {
            assert_eq!(holds(text.as_bytes(), &key, None), Ok(false));
        }
        for end in 1..=MARK.len() {
            assert!(holds(&MARK[..end], &key, None).is_err());
        }
    }
    #[test]
    fn a_list_comes_back_from_what_is_written() {
        let key = made("u_ed25519");
        // Numbers with all kinds of gaps, from a generator of Lehmer's.
        let mut last = 7u64;
        let mut next = |most: u64| {
            last = last * 48_271 % 0x7fff_ffff;
            last % most
        };
        for round in 0..300 {
            let mut list = List {
                number: round,
                time: 5,
                comment: b"mine".to_vec(),
                ..List::default()
            };
            let mut all = BTreeSet::new();
            let mut at = 0;
            for _ in 0..next(60) {
                let gap = [3, 30, 3000, 40_000][next(4) as usize];
                at += 1 + next(gap);
                let most = [1, 4, 400][next(3) as usize];
                let end = at + next(most);
                all.extend(at..=end);
                // Some overlap, and come in another order.
                list.of(&key).take(at.midpoint(end), end);
                list.of(&key).take(at, at.midpoint(end));
                at = end - next(2).min(end - at);
            }
            list.of(b"").take(u64::MAX - next(9), u64::MAX);
            list.of(b"").names.insert(b"name".to_vec());
            list.keys.insert(key.clone());
            list.sha1.insert(vec![1; 20]);
            list.sha256.insert(vec![2; 32]);
            let bytes = list.write();
            let again = List::read(&bytes).unwrap().unwrap();
            assert_eq!(again.write(), bytes);
            let own = &again.authorities[0].1;
            let numbers: Vec<_> = own.serials().flat_map(|(a, b)| a..=b).collect();
            match all.is_empty() {
                true => assert_eq!(again.authorities.len(), 1),
                false => assert_eq!(numbers, Vec::from_iter(all)),
            }
            assert_eq!(again.authorities.last().unwrap().1.names.len(), 1);
            assert_eq!((again.number, again.time), (round, 5));
            assert_eq!((again.keys, again.comment), (list.keys, list.comment));
            // Damage ends in an error, or in another list, and never in a loop.
            for _ in 0..20 {
                let mut bytes = bytes.clone();
                let at = 8 + next(bytes.len() as u64 - 8) as usize;
                bytes[at] = next(256) as u8;
                if let Some(Ok(other)) = List::read(&bytes) {
                    other.write();
                }
            }
        }
    }
    #[test]
    fn a_short_form_is_what_is_written() {
        // The sizes of what ssh-keygen of OpenSSH 10.0 writes for the same numbers.
        for (ranges, size) in [
            (&[(7, 7)][..], 13),
            (&[(7, 7), (9, 9)], 18),
            (
                &[(7, 7), (90_000, 90_000), (90_000_000_000, 90_000_000_000)],
                29,
            ),
            (&[(5, 6)], 18),
            (&[(5, u64::MAX)], 21),
            (&[(3, 3), (5, 21)], 20),
        ] {
            let mut out = Vec::new();
            Run::write(ranges.iter().copied(), &mut out);
            assert_eq!(out.len(), size, "{ranges:?}");
        }
    }
}
