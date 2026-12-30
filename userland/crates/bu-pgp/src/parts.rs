//! The bytes of a key in a file. A key that changes keeps every packet that the change is not
//! about, whether this program understands it or not.
use crate::{
    key::PublicKey,
    keyblock::Keyblock,
    packet::{tag, written, Packets},
    ring::{Blocks, Found},
    signature::Signature,
};
use std::{borrow::Cow, io::Cursor};

/// A packet, and where it is.
pub struct Piece<'a> {
    pub tag: u8,
    pub at: usize,
    /// All of it, with its length.
    pub raw: &'a [u8],
    pub body: Cow<'a, [u8]>,
}
/// The packets of a file, and whether nothing else is in it.
pub fn pieces(raw: &[u8]) -> (Vec<Piece<'_>>, bool) {
    let mut all = Vec::new();
    let mut at = 0;
    while at < raw.len() {
        let Some((tag, size, body)) = piece(&raw[at..]) else {
            return (all, false);
        };
        all.push(Piece {
            tag,
            at,
            raw: &raw[at..at + size],
            body,
        });
        at += size;
    }
    (all, true)
}
/// The packet in front: its tag, how long it is, and its content (RFC 9580, 4.2).
fn piece(raw: &[u8]) -> Option<(u8, usize, Cow<'_, [u8]>)> {
    let first = *raw.first()?;
    let number = |at: usize, size: usize| {
        let own = raw.get(at..at + size)?;
        Some(own.iter().fold(0, |n, b| n << 8 | usize::from(*b)))
    };
    if first < 0x80 {
        return None;
    }
    if first < 0xc0 {
        let tag = first >> 2 & 15;
        if first & 3 == 3 {
            return Some((tag, raw.len(), Cow::Borrowed(&raw[1..])));
        }
        let front = 1 + (1 << (first & 3));
        let end = front + number(1, front - 1)?;
        return Some((tag, end, Cow::Borrowed(raw.get(front..end)?)));
    }
    let mut at = 1;
    let mut parts = Vec::new();
    loop {
        let head = number(at, 1)?;
        let (front, size, last) = match head {
            0..=191 => (1, head, true),
            192..=223 => (2, (head - 192 << 8) + 192 + number(at + 1, 1)?, true),
            255 => (5, number(at + 1, 4)?, true),
            _ => (1, 1 << (head & 31), false),
        };
        let own = raw.get(at + front..(at + front).checked_add(size)?)?;
        at += front + size;
        if last && parts.is_empty() {
            return Some((first & 63, at, Cow::Borrowed(own)));
        }
        parts.push(own);
        if last {
            return Some((first & 63, at, Cow::Owned(parts.concat())));
        }
    }
}

/// The public key that packets of a file have, if it is the only one there.
pub fn block(raw: &[u8]) -> Option<Keyblock> {
    let mut blocks = Blocks::of_file(Packets::new(Box::new(Cursor::new(raw.to_vec())), false));
    match (blocks.next(), blocks.next()) {
        (Ok(Some(Found::Key(own, false))), Ok(None)) => Some(own),
        _ => None,
    }
}

/// What a packet and those behind it are about.
#[derive(Clone, Copy, PartialEq)]
enum About {
    Primary,
    /// By its place in the changed key.
    User(usize),
    Subkey(usize),
    /// The changed key does not have it any more.
    Gone,
    /// Something that this program does not understand.
    Strange,
}
/// The packets of a key after a change. None where they cannot be changed that way.
pub fn changed(raw: &[u8], new: &Keyblock) -> Option<Vec<u8>> {
    let (all, true) = pieces(raw) else {
        return None;
    };
    let mut users: Vec<bool> = vec![false; new.users.len()];
    let mut subkeys: Vec<bool> = vec![false; new.subkeys.len()];
    let mut groups: Vec<(About, Vec<Piece<'_>>)> = Vec::new();
    // Behind which group new names go.
    let mut names = 0;
    for own in all {
        let about = match own.tag {
            tag::PUBLIC_KEY if groups.is_empty() => About::Primary,
            tag::PUBLIC_KEY | tag::SECRET_KEY => return None,
            tag::USER_ID | tag::ATTRIBUTE => {
                names = groups.len();
                let is_name = own.tag == tag::USER_ID;
                let mut fits = new.users.iter().zip(&users);
                let at = fits.position(|(one, taken)| {
                    !taken && one.is_name == is_name && one.name[..] == own.body[..]
                });
                at.map_or(About::Gone, |at| {
                    users[at] = true;
                    About::User(at)
                })
            }
            tag::PUBLIC_SUBKEY => match PublicKey::read(&own.body) {
                Ok((key, _)) if key.version > 3 => {
                    let mut fits = new.subkeys.iter().zip(&subkeys);
                    let at = fits
                        .position(|(one, taken)| !taken && one.key.fingerprint == key.fingerprint);
                    at.map_or(About::Gone, |at| {
                        subkeys[at] = true;
                        About::Subkey(at)
                    })
                }
                _ => About::Strange,
            },
            tag::SECRET_SUBKEY => About::Strange,
            _ => {
                groups.last_mut()?.1.push(own);
                continue;
            }
        };
        groups.push((about, vec![own]));
    }
    let mut out = Vec::new();
    let all_of = |sigs: &[&Signature], out: &mut Vec<u8>| {
        for sig in sigs {
            written(tag::SIGNATURE, &sig.body, out);
        }
    };
    for (n, (about, own)) in groups.iter().enumerate() {
        match about {
            About::Strange => own.iter().for_each(|own| out.extend(own.raw)),
            About::Gone => {
                let stays = |own: &&Piece<'_>| !matches!(own.tag, tag::SIGNATURE | tag::TRUST);
                let rest = own[1..].iter().filter(stays);
                rest.for_each(|own| out.extend(own.raw));
            }
            About::Primary => group(own, &new.direct, &mut out),
            About::User(at) => group(own, &new.users[*at].sigs, &mut out),
            About::Subkey(at) => group(own, &new.subkeys[*at].sigs, &mut out),
        }
        if n == names {
            for (own, _) in new.users.iter().zip(&users).filter(|own| !own.1) {
                own.write(&mut out);
                all_of(&own.sigs.iter().collect::<Vec<_>>(), &mut out);
            }
        }
    }
    for (own, _) in new.subkeys.iter().zip(&subkeys).filter(|own| !own.1) {
        own.key.write(false, &mut out);
        all_of(&own.sigs.iter().collect::<Vec<_>>(), &mut out);
    }
    // What reads the file finds what was meant, or it stays as it is.
    is_same(&block(&out)?, new).then_some(out)
}
/// A part of a key with those of its signatures that it still has, and with the new ones.
fn group(own: &[Piece<'_>], sigs: &[Signature], out: &mut Vec<u8>) {
    let mut left: Vec<Option<&Signature>> = sigs.iter().map(Some).collect();
    let mut kept = Vec::new();
    let mut gone = false;
    let mut first = sigs.len();
    for piece in &own[1..] {
        if piece.tag == tag::SIGNATURE && Signature::read(&piece.body).is_ok() {
            let fits = |own: &Option<&Signature>| own.is_some_and(|own| own.body == *piece.body);
            let at = left.iter().position(fits);
            gone = at.is_none();
            if let Some(at) = at {
                left[at] = None;
                first = first.min(at);
            }
        } else if piece.tag != tag::TRUST {
            gone = false;
        }
        // Behind a signature is what some program knows about it.
        if !gone {
            kept.push(piece);
        }
    }
    out.extend(own[0].raw);
    let trust = kept.iter().take_while(|own| own.tag == tag::TRUST).count();
    kept[..trust].iter().for_each(|own| out.extend(own.raw));
    let write = |all: &[Option<&Signature>], out: &mut Vec<u8>| {
        for own in all.iter().flatten() {
            written(tag::SIGNATURE, &own.body, out);
        }
    };
    let (front, back) = match first == sigs.len() {
        true => (&left[..0], &left[..]),
        false => left.split_at(first),
    };
    write(front, out);
    kept[trust..].iter().for_each(|own| out.extend(own.raw));
    write(back, out);
}
/// Whether two keys have the same parts, in whatever order the signatures are.
fn is_same(one: &Keyblock, other: &Keyblock) -> bool {
    let sigs = |own: &[Signature]| {
        let mut all: Vec<Vec<u8>> = own.iter().map(|own| own.body.clone()).collect();
        all.sort();
        all
    };
    let users = |own: &Keyblock| {
        let all = own.users.iter();
        all.map(|own| (own.is_name, own.name.clone(), sigs(&own.sigs)))
            .collect::<Vec<_>>()
    };
    let subkeys = |own: &Keyblock| {
        let all = own.subkeys.iter();
        all.map(|own| (own.key.fingerprint.clone(), sigs(&own.sigs)))
            .collect::<Vec<_>>()
    };
    one.primary.body == other.primary.body
        && sigs(&one.direct) == sigs(&other.direct)
        && users(one) == users(other)
        && subkeys(one) == subkeys(other)
}

/// The record of a key in a keybox: what a search needs, in front of the packets.
#[derive(Default)]
struct Record {
    flags: [u8; 2],
    /// Whether it has room for fingerprints of 32 bytes.
    long: bool,
    keys: Vec<Row>,
    serial: Vec<u8>,
    /// What is known of each name, and of each signature.
    users: Vec<(Vec<u8>, [u8; 4])>,
    sigs: Vec<(Vec<u8>, [u8; 4])>,
    state: [u8; 12],
    made: u32,
    reserved: Vec<u8>,
    /// What stands between all this and the packets, and behind them.
    gap: Vec<u8>,
    tail: Vec<u8>,
}
#[derive(Clone)]
struct Row {
    print: [u8; 32],
    flags: [u8; 2],
    rest: [u8; 2],
    grip: [u8; 20],
}
/// A fingerprint with room behind it.
fn wide(print: &[u8]) -> [u8; 32] {
    std::array::from_fn(|at| print.get(at).copied().unwrap_or(0))
}
/// The packets within a record.
pub fn packets(raw: &[u8]) -> Option<&[u8]> {
    let mut front = crate::packet::Bytes(raw.get(8..)?);
    let (from, size) = (front.word()? as usize, front.word()? as usize);
    raw.get(from..from.checked_add(size)?)
}
impl Record {
    /// None for one that has other tables than are known here.
    fn read(raw: &[u8]) -> Option<Self> {
        let own = packets(raw)?;
        let from = own.as_ptr() as usize - raw.as_ptr() as usize;
        let mut front = crate::packet::Bytes(raw);
        front.take(5)?;
        let version = front.byte()?;
        let flags = front.take(2)?.try_into().ok()?;
        front.take(8)?;
        let (count, size) = (front.short()?, front.short()?);
        if !matches!((version, size), (1, 28) | (2, 56)) {
            return None;
        }
        let mut keys = Vec::new();
        for _ in 0..count {
            let row = front.take(size.into())?;
            keys.push(match version {
                1 => Row {
                    print: wide(&row[..20]),
                    flags: row[24..26].try_into().ok()?,
                    rest: row[26..28].try_into().ok()?,
                    grip: [0; 20],
                },
                _ => Row {
                    print: wide(&row[..32]),
                    flags: row[32..34].try_into().ok()?,
                    rest: row[34..36].try_into().ok()?,
                    grip: row[36..56].try_into().ok()?,
                },
            });
        }
        let size = front.short()?;
        let serial = front.take(size.into())?.to_vec();
        let (count, size) = (front.short()?, front.short()?);
        if count > 0 && size != 12 {
            return None;
        }
        // The names themselves are few. A table can have many rows about the same bytes.
        let (all, _) = pieces(own);
        let is_name = |own: &&Piece<'_>| matches!(own.tag, tag::USER_ID | tag::ATTRIBUTE);
        let place = |own: &Piece<'_>| from + own.at + own.raw.len() - own.body.len();
        let names: Vec<_> = all.iter().filter(is_name).collect();
        let mut known = vec![None; names.len()];
        for _ in 0..count {
            let (at, size) = (front.word()? as usize, front.word()? as usize);
            raw.get(at..at.checked_add(size)?)?;
            let state: [u8; 4] = front.take(4)?.try_into().ok()?;
            if let Ok(found) = names.binary_search_by_key(&at, |own| place(own)) {
                if names[found].body.len() == size {
                    known[found].get_or_insert(state);
                }
            }
        }
        let users = names.iter().zip(known);
        let users = users
            .filter_map(|(own, state)| Some((own.body.to_vec(), state?)))
            .collect();
        let (count, size) = (front.short()?, front.short()?);
        if count > 0 && size != 4 {
            return None;
        }
        let table = front.take(4 * usize::from(count))?;
        let state = front.take(12)?.try_into().ok()?;
        let made = front.word()?;
        let size = front.word()?;
        let reserved = front.take(size as usize)?.to_vec();
        let at = raw.len() - front.0.len();
        let gap = raw.get(at..from)?.to_vec();
        let tail = raw
            .get(from + own.len()..raw.len().checked_sub(20)?)?
            .to_vec();
        // Which signature a row is about is only known where each has one.
        let all: Vec<_> = all.iter().filter(|own| own.tag == tag::SIGNATURE).collect();
        let sigs = match all.len() == usize::from(count) {
            true => all
                .iter()
                .zip(table.chunks(4))
                .map(|(own, row)| Some((own.body.to_vec(), row.try_into().ok()?)))
                .collect::<Option<_>>()?,
            false => Vec::new(),
        };
        Some(Self {
            flags,
            long: version == 2,
            keys,
            serial,
            users,
            sigs,
            state,
            made,
            reserved,
            gap,
            tail,
        })
    }
    /// The record with other packets. `before` is the key that it had.
    fn write(mut self, own: &[u8], before: Option<&Keyblock>, block: &Keyblock) -> Option<Vec<u8>> {
        let known: Vec<_> = before
            .iter()
            .flat_map(|own| own.keys())
            .map(|own| wide(&own.fingerprint))
            .collect();
        let mut rows = Vec::new();
        for key in block.keys() {
            let print = wide(&key.fingerprint);
            self.long |= key.fingerprint.len() == 32;
            let old = self.keys.iter().find(|own| own.print == print).cloned();
            rows.push(old.unwrap_or(Row {
                print,
                // Whether the fingerprint takes all of its room.
                flags: [0, if key.fingerprint.len() == 32 { 0x80 } else { 0 }],
                rest: [0; 2],
                grip: [0; 20],
            }));
        }
        // Keys that only the program knows that wrote the record.
        rows.extend(
            self.keys
                .iter()
                .filter(|own| !known.contains(&own.print))
                .cloned(),
        );
        let (all, true) = pieces(own) else {
            return None;
        };
        let is_name = |own: &&Piece<'_>| matches!(own.tag, tag::USER_ID | tag::ATTRIBUTE);
        let names: Vec<_> = all.iter().filter(is_name).collect();
        let sigs: Vec<_> = all.iter().filter(|own| own.tag == tag::SIGNATURE).collect();
        let short = |own: usize| u16::try_from(own).ok().map(u16::to_be_bytes);
        let word = |own: usize| u32::try_from(own).ok().map(u32::to_be_bytes);
        let size = if self.long { 56 } else { 28 };
        let from = 20
            + rows.len() * size
            + 2
            + self.serial.len()
            + 4
            + 12 * names.len()
            + 4
            + 4 * sigs.len()
            + 20
            + self.reserved.len()
            + self.gap.len();
        let mut out = vec![0; 4];
        out.extend([2, if self.long { 2 } else { 1 }]);
        out.extend(self.flags);
        out.extend(word(from)?);
        out.extend(word(own.len())?);
        out.extend(short(rows.len())?);
        out.extend(short(size)?);
        for row in &rows {
            let start = out.len();
            if self.long {
                out.extend(row.print);
            } else {
                out.extend(&row.print[..20]);
                out.extend(word(start + 12)?);
            }
            out.extend(row.flags);
            out.extend(row.rest);
            if self.long {
                out.extend(row.grip);
            }
        }
        out.extend(short(self.serial.len())?);
        out.extend(&self.serial);
        out.extend(short(names.len())?);
        out.extend(short(12)?);
        // What was known of a part that is still there, once for each time that it is.
        let take = |all: &mut Vec<(Vec<u8>, [u8; 4])>, body: &[u8]| {
            let at = all.iter().position(|own| own.0 == body);
            at.map_or([0; 4], |at| all.remove(at).1)
        };
        for name in names {
            let Cow::Borrowed(body) = &name.body else {
                return None;
            };
            out.extend(word(from + name.at + name.raw.len() - body.len())?);
            out.extend(word(body.len())?);
            out.extend(take(&mut self.users, body));
        }
        out.extend(short(sigs.len())?);
        out.extend(short(4)?);
        for sig in sigs {
            out.extend(take(&mut self.sigs, &sig.body));
        }
        out.extend(self.state);
        out.extend(self.made.to_be_bytes());
        out.extend(word(self.reserved.len())?);
        out.extend(&self.reserved);
        out.extend(&self.gap);
        out.extend(own);
        out.extend(&self.tail);
        let size = word(out.len() + 20)?;
        out[..4].copy_from_slice(&size);
        let sum = crate::algorithm::Hash::SHA1.of(&[&out]);
        out.extend(sum);
        Some(out)
    }
}
/// The record of a new key.
pub fn record(block: &Keyblock, made: u32) -> Option<Vec<u8>> {
    let mut own = Vec::new();
    block.write(&mut own);
    let new = Record {
        made,
        ..Record::default()
    };
    new.write(&own, None, block)
}
/// The record of a key that has changed. None where it cannot be changed.
pub fn changed_record(raw: &[u8], before: &Keyblock, new: &Keyblock) -> Option<Vec<u8>> {
    let own = changed(packets(raw)?, new)?;
    Record::read(raw)?.write(&own, Some(before), new)
}

/// A table with as many rows as it can have, all of which are about the whole record, takes no
/// memory for them, and what is known of the real names stays.
#[test]
fn a_long_table_of_names() {
    let all = include_str!("../../../gpg/suite/fixtures/show.json");
    let row = all.lines().find(|own| own.contains("\"rosa.key\"")).unwrap();
    let digits = row.split("\"hex\": \"").nth(1).unwrap();
    let digits = digits.split('"').next().unwrap();
    let key = block(&crate::say::unhex(digits.as_bytes()).unwrap()).unwrap();
    let old = record(&key, 1).unwrap();
    let from = packets(&old).unwrap().as_ptr() as usize - old.as_ptr() as usize;
    let count = key.keys().count();
    let table = 20 + count * 28 + 2;
    let names = key.users.len();
    let more = usize::from(u16::MAX) - names;
    let size = |own: usize| (own as u32).to_be_bytes();
    let mut new = old[..table].to_vec();
    new[8..12].copy_from_slice(&size(from + 12 * more));
    new.extend([255, 255, 0, 12]);
    for at in 0..names {
        let own = &old[table + 4 + 12 * at..][..12];
        let place = u32::from_be_bytes(own[..4].try_into().unwrap()) as usize;
        new.extend(size(place + 12 * more));
        new.extend(&own[4..8]);
        new.extend([7, 7, 7, at as u8]);
    }
    let whole = size(old.len() + 12 * more);
    for _ in 0..more {
        new.extend([&[0; 4], &whole[..], &[1; 4]].concat());
    }
    new.extend(&old[table + 4 + 12 * names..]);
    new[..4].copy_from_slice(&whole);
    let own = Record::read(&new).unwrap();
    assert_eq!(own.users.len(), names);
    let again = changed_record(&new, &key, &key).unwrap();
    assert_eq!(again.len(), old.len());
    assert_eq!(again[table + 12..table + 16], [7, 7, 7, 0]);
}
