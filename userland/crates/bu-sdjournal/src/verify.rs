//! Whether a file is whole: that its objects are what they say, and that all of them are found.
use crate::{
    file::{File, ARRAY, DATA, DATA_TABLE, ENTRY, FIELD, FIELD_TABLE, TAG, TAIL_BOOT},
    hash::lookup3,
};
use std::{collections::HashMap, io};

struct Data {
    hash: u64,
    users: Users,
}

/// The messages that have a value: how many, and what stands for their places in this order.
#[derive(Clone, Copy, Default, PartialEq)]
struct Users(u64, u64);
impl Users {
    fn add(self, at: u64) -> Self {
        let mixed = (self.1 ^ at).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        Self(self.0 + 1, mixed.rotate_left(29))
    }
}

/// Whether a message can have this hash. A field that a program sent more than once is in the message once, and in the hash
/// as often as it was sent: so any of them may be missing from it.
fn repeated(difference: u64, hashes: &[u64]) -> bool {
    let mut basis = [0u64; 64];
    let reduce = |mut value: u64, basis: &[u64; 64]| {
        while value != 0 {
            let top = basis[value.ilog2() as usize];
            if top == 0 {
                break;
            }
            value ^= top;
        }
        value
    };
    for &hash in hashes {
        let left = reduce(hash, &basis);
        if left != 0 {
            basis[left.ilog2() as usize] = left;
        }
    }
    reduce(difference, &basis) == 0
}

/// What is wrong with a file, and where. The seals of a sealed file are not checked, which takes the key. None if it is whole.
pub fn verify(file: &mut File) -> io::Result<Option<(u64, String)>> {
    let mut data: HashMap<u64, Data> = HashMap::new();
    let mut entries = Vec::new();
    let mut counts = [0u64; 8];
    let mut wrong = None;
    let mut tail = 0;
    let mut number = 0;
    let mut seal = (0, 0);
    // The number and the time of the first message, and those of the last one.
    let mut ends = [None, None];
    if !file.is_all_there() {
        let text = "the file ends before the last of its objects";
        return Ok(Some((file.header.size, text.into())));
    }
    if !file.has_known_header() {
        let text = "the header has something that is not known";
        return Ok(Some((0, text.into())));
    }
    let mut end = 0;
    let walked = file.objects(&mut |file, at, kind, size| {
        tail = at;
        end = at.saturating_add(size);
        counts[usize::from(kind).min(7)] += 1;
        let found = match kind {
            DATA | FIELD if !file.leads_on(at) => Ok(Some("no value is where it says".into())),
            DATA | FIELD => match file.whole(at, kind) {
                Ok(true) if kind == DATA => file.data(at).map(|bytes| {
                    let hash = lookup3(&bytes);
                    data.insert(
                        at,
                        Data {
                            hash,
                            users: Users::default(),
                        },
                    );
                    None
                }),
                Ok(true) => Ok(None),
                Ok(false) => Ok(Some("the hash is not that of the contents".into())),
                Err(e) => Err(e),
            },
            ENTRY => file.entry(at).map(|entry| {
                entries.push(at);
                let end = (entry.number, entry.real, entry.mono, entry.boot);
                ends[0].get_or_insert(end);
                let before = ends[1].replace(end);
                if before.is_some_and(|(.., mono, boot)| boot == entry.boot && mono > entry.mono) {
                    return Some("the times of the messages do not go up".into());
                }
                let mut hashes = Vec::with_capacity(entry.items.len());
                for item in &entry.items {
                    let Some(data) = data.get_mut(item) else {
                        return Some(format!(
                            "a message has a field at {item}, where there is none"
                        ));
                    };
                    data.users = data.users.add(at);
                    hashes.push(data.hash);
                }
                let hash = hashes.iter().fold(0, |all, hash| all ^ hash);
                let before = std::mem::replace(&mut number, entry.number);
                if entry.number <= before {
                    Some("the numbers of the messages do not go up".into())
                } else if entry.real == 0 || entry.boot == [0; 16] {
                    Some("a message has no time or no start of the system".into())
                } else if hash != entry.hash && !repeated(hash ^ entry.hash, &hashes) {
                    Some("a message's hash is not that of its fields".into())
                } else {
                    None
                }
            }),
            // Whether a seal is genuine takes its key. That none is left out can be seen without.
            TAG => file.seal(at).map(|(number, epoch)| {
                let before = std::mem::replace(&mut seal, (number, epoch));
                (number <= before.0 || epoch < before.1)
                    .then(|| "the seals are not in their order".into())
            }),
            DATA_TABLE | FIELD_TABLE | ARRAY => Ok(None),
            _ => Ok(Some("an object of an unknown kind".into())),
        };
        wrong = found
            .unwrap_or_else(|e| Some(e.to_string()))
            .map(|text| (at, text));
        wrong.is_none()
    });
    if wrong.is_some() {
        return Ok(wrong);
    }
    if let Err(e) = walked {
        return match e.kind() {
            io::ErrorKind::InvalidData => Ok(Some((tail, e.to_string()))),
            _ => Err(e),
        };
    }
    let header = file.header.clone();
    let start = header.size;
    let all: u64 = counts.iter().sum();
    let said = [
        ("objects", Some(header.objects), all),
        ("messages", Some(header.entries), counts[usize::from(ENTRY)]),
        ("values", header.data, counts[usize::from(DATA)]),
        ("fields", header.fields, counts[usize::from(FIELD)]),
        ("seals", header.tags, counts[usize::from(TAG)]),
        ("lists", header.arrays, counts[usize::from(ARRAY)]),
    ];
    for (name, said, found) in said {
        if said.is_some_and(|said| said != found) {
            return Ok(Some((
                start,
                format!("it has {found} {name}, and says another number"),
            )));
        }
    }
    let (first, last) = (ends[0].unwrap_or_default(), ends[1].unwrap_or_default());
    // An older file keeps the start of the system at its own beginning there.
    let same = last.3 == header.tail_boot && header.compatible & TAIL_BOOT != 0;
    // Measured: the numbers go on from the file before, so a file without a message can have one in its header.
    let numbered = (header.head_number, header.tail_number) == (first.0, last.0);
    if !(numbered || entries.is_empty())
        || (header.head_real, header.tail_real) != (first.1, last.1)
        || same && header.tail_mono != last.2
        || (header.tail_entry)
            .is_some_and(|at| at != 0 && entries.last().is_none_or(|&last| at != last))
    {
        let text = "the first or the last message is not the one that the file says";
        return Ok(Some((start, text.into())));
    }
    // A file without a message names none, and no start of the system.
    let named =
        header.array != 0 || header.compatible & TAIL_BOOT != 0 && header.tail_boot != [0; 16];
    if entries.is_empty() && named {
        let text = "it has no message, and names one";
        return Ok(Some((start, text.into())));
    }
    if end > start.saturating_add(header.arena) {
        let text = "the last object ends after the place that the file says";
        return Ok(Some((tail, text.into())));
    }
    if tail != header.tail_object {
        return Ok(Some((
            tail,
            "the last object is not where the file says".into(),
        )));
    }
    if file.all() != entries {
        return Ok(Some((
            header.array,
            "the list of the messages is not whole".into(),
        )));
    }
    for (kind, at, size) in [
        (DATA, header.data_table, header.data_table_size),
        (FIELD, header.field_table, header.field_table_size),
    ] {
        // A file that was just begun is a header, and has no table yet.
        let begun = all == 0 && at == 0 && size == 0;
        if !begun && !file.is_whole_table(kind) {
            return Ok(Some((at, "a chain of a hash table is not whole".into())));
        }
    }
    let found = file.all_data();
    if found.len() != data.len() || found.iter().any(|at| !data.contains_key(at)) {
        return Ok(Some((
            header.data_table,
            "the table of the values is not whole".into(),
        )));
    }
    for at in found {
        let users = data.get(&at).map(|data| data.users).unwrap_or_default();
        let listed = file.with(at).into_iter().fold(Users::default(), Users::add);
        if file.count(at) != Some(users.0) || listed != users {
            return Ok(Some((at, "a value's list of messages is not whole".into())));
        }
    }
    Ok(None)
}

#[test]
fn a_field_sent_twice_is_in_the_hash_twice() {
    let hashes = [
        0xdead_beef_0123_4567,
        0x1357_9bdf_2468_ace0,
        0x0f0f_1234_5678_9abc,
    ];
    assert!(repeated(0, &hashes));
    assert!(repeated(hashes[1], &hashes));
    assert!(repeated(hashes[0] ^ hashes[2], &hashes));
    assert!(!repeated(hashes[1] ^ 1, &hashes));
    assert!(!repeated(1, &[]));
}
