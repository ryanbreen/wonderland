//! Argon2 (RFC 9106): a key from a password that costs memory to find.
use bu_hash::Digest;

/// How the blocks that are read again are chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// By what the blocks hold.
    D,
    /// By nothing that is secret.
    I,
    /// The second in the first half of the first pass, and the first after it.
    Id,
}
pub struct How<'a> {
    pub kind: Kind,
    pub passes: u32,
    /// In KiB.
    pub memory: u32,
    pub lanes: u32,
    /// 0x13, or 0x10 for the version before the RFC.
    pub version: u32,
    pub secret: &'a [u8],
    pub data: &'a [u8],
}
type Block = [u64; 128];
type Row = [u64; 4];
const EMPTY: Block = [0; 128];

fn hash(size: usize, parts: &[&[u8]]) -> Vec<u8> {
    let mut own = bu_hash::new("blake2b", Some(8 * size)).expect("the sizes are those of BLAKE2b");
    parts.iter().for_each(|part| own.update(part));
    Digest::finish(own)
}
/// The hash of any length (section 3.3).
fn long(size: usize, parts: &[&[u8]]) -> Vec<u8> {
    let front = (size as u32).to_le_bytes();
    let parts = [&[&front[..]], parts].concat();
    if size <= 64 {
        return hash(size, &parts);
    }
    let mut out = Vec::with_capacity(size + 32);
    let mut last = hash(64, &parts);
    while size - out.len() > 64 {
        out.extend(&last[..32]);
        let left = (size - out.len()).min(64);
        last = hash(left, &[&last]);
    }
    out.extend(&last);
    bu_sys::wipe(&mut last);
    out
}
/// Four of GB at once (section 3.6).
#[inline(always)]
fn mix([a, b, c, d]: &mut [Row; 4]) {
    let add = |a: Row, b: Row| -> Row {
        std::array::from_fn(|i| {
            let both = u64::from(a[i] as u32) * u64::from(b[i] as u32);
            a[i].wrapping_add(b[i]).wrapping_add(both << 1)
        })
    };
    let turn = |a: Row, b: Row, by: u32| -> Row {
        std::array::from_fn(|i| (a[i] ^ b[i]).rotate_right(by))
    };
    for (r, s) in [(32, 24), (16, 63)] {
        *a = add(*a, *b);
        *d = turn(*d, *a, r);
        *c = add(*c, *d);
        *b = turn(*b, *c, s);
    }
}
/// P of 16 words, the first of which is at `at`, and each pair of which is `step` words from the
/// one before.
#[inline(always)]
fn permute(block: &mut Block, at: usize, step: usize) {
    let place = |i: usize| at + i / 2 * step + i % 2;
    let mut v: [Row; 4] = std::array::from_fn(|i| std::array::from_fn(|k| block[place(4 * i + k)]));
    mix(&mut v);
    let turned = |row: Row, by: usize| -> Row { std::array::from_fn(|i| row[(i + by) % 4]) };
    v = [v[0], turned(v[1], 1), turned(v[2], 2), turned(v[3], 3)];
    mix(&mut v);
    v = [v[0], turned(v[1], 3), turned(v[2], 2), turned(v[3], 1)];
    for i in 0..16 {
        block[place(i)] = v[i / 4][i % 4];
    }
}
/// G (section 3.5).
fn squeeze(one: &Block, two: &Block) -> Block {
    let first: Block = std::array::from_fn(|i| one[i] ^ two[i]);
    let mut own = first;
    (0..8).for_each(|i| permute(&mut own, 16 * i, 2));
    (0..8).for_each(|i| permute(&mut own, 2 * i, 16));
    std::array::from_fn(|i| own[i] ^ first[i])
}
/// A key of `size` bytes. None for numbers that the RFC does not allow, and for more memory than
/// there is.
pub fn argon2(password: &[u8], salt: &[u8], how: &How, size: usize) -> Option<Vec<u8>> {
    let (lanes, passes) = (how.lanes as usize, how.passes as usize);
    let fits = (1..1 << 24).contains(&lanes) && passes > 0 && how.memory as usize >= 8 * lanes;
    if !fits || size < 4 || u32::try_from(size).is_err() || salt.len() < 8 {
        return None;
    }
    let y = how.kind as u32;
    let words = [
        how.lanes,
        size as u32,
        how.memory,
        how.passes,
        how.version,
        y,
    ];
    let mut front: Vec<u8> = words.iter().flat_map(|own| own.to_le_bytes()).collect();
    for part in [password, salt, how.secret, how.data] {
        front.extend(u32::try_from(part.len()).ok()?.to_le_bytes());
        front.extend(part);
    }
    let mut seed = hash(64, &[&front]);
    bu_sys::wipe(&mut front);
    let segment = how.memory as usize / (4 * lanes);
    let width = 4 * segment;
    let mut memory: Vec<Block> = Vec::new();
    memory.try_reserve_exact(width * lanes).ok()?;
    memory.resize(width * lanes, EMPTY);
    for lane in 0..lanes {
        for at in 0..2 {
            let [at_bytes, lane_bytes] = [at, lane].map(|own| (own as u32).to_le_bytes());
            let mut raw = long(1024, &[&seed, &at_bytes, &lane_bytes]);
            let block = &mut memory[lane * width + at];
            for (word, raw) in block.iter_mut().zip(raw.as_chunks().0) {
                *word = u64::from_le_bytes(*raw);
            }
            bu_sys::wipe(&mut raw);
        }
    }
    bu_sys::wipe(&mut seed);
    for pass in 0..passes {
        for slice in 0..4 {
            let calm = match how.kind {
                Kind::D => false,
                Kind::I => true,
                Kind::Id => pass == 0 && slice < 2,
            };
            for lane in 0..lanes {
                let mut input = EMPTY;
                let numbers = [pass, lane, slice, width * lanes, passes, y as usize];
                input
                    .iter_mut()
                    .zip(numbers)
                    .for_each(|(a, b)| *a = b as u64);
                let mut places = EMPTY;
                let first = if pass == 0 && slice == 0 { 2 } else { 0 };
                for at in first..segment {
                    let own = slice * segment + at;
                    let last = lane * width + (own + width - 1) % width;
                    if calm && (at == first || at % 128 == 0) {
                        input[6] += 1;
                        places = squeeze(&EMPTY, &squeeze(&EMPTY, &input));
                    }
                    let chosen = if calm {
                        places[at % 128]
                    } else {
                        memory[last][0]
                    };
                    let (one, two) = (chosen & 0xffff_ffff, (chosen >> 32) as usize);
                    let from = if first == 2 { lane } else { two % lanes };
                    // How many blocks can be read again, and where they begin (section 3.4.2).
                    let done = if pass == 0 {
                        slice * segment
                    } else {
                        3 * segment
                    };
                    let count = match (from == lane, at) {
                        (true, _) => done + at - 1,
                        (false, 0) => done - 1,
                        (false, _) => done,
                    };
                    let start = if pass == 0 { 0 } else { (slice + 1) * segment };
                    let back = count as u64 * (one * one >> 32) >> 32;
                    let place = (start + count - 1 - back as usize) % width;
                    let mut next = squeeze(&memory[last], &memory[from * width + place]);
                    let block = &mut memory[lane * width + own];
                    if pass > 0 && how.version != 0x10 {
                        next.iter_mut().zip(&*block).for_each(|(a, b)| *a ^= b);
                    }
                    *block = next;
                }
            }
        }
    }
    let mut last = EMPTY;
    for lane in memory.chunks_exact(width) {
        last.iter_mut()
            .zip(&lane[width - 1])
            .for_each(|(a, b)| *a ^= b);
    }
    memory.iter_mut().for_each(|own| bu_sys::wipe(own));
    let mut raw: Vec<u8> = last.iter().flat_map(|own| own.to_le_bytes()).collect();
    let key = long(size, &[&raw]);
    bu_sys::wipe(&mut raw);
    Some(key)
}

/// RFC 9106 section 5.
#[test]
fn vectors() {
    for (kind, tag) in [
        (
            Kind::D,
            "512b391b6f1162975371d30919734294f868e3be3984f3c1a13a4db9fabe4acb",
        ),
        (
            Kind::I,
            "c814d9d1dc7f37aa13f0d77f2494bda1c8de6b016dd388d29952a4c4672b6ce8",
        ),
        (
            Kind::Id,
            "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659",
        ),
    ] {
        let how = |memory| How {
            kind,
            passes: 3,
            memory,
            lanes: 4,
            version: 0x13,
            secret: &[3; 8],
            data: &[4; 12],
        };
        let own = argon2(&[1; 32], &[2; 16], &how(32), 32);
        assert_eq!(own, Some(crate::bytes(tag)), "{kind:?}");
        assert!(argon2(&[1; 32], &[2; 16], &how(31), 32).is_none());
        assert!(argon2(&[1; 32], &[2; 7], &how(32), 32).is_none());
    }
}
