//! The hash of a name, by which the index of a large directory is in order. The kernel.org ext4
//! documentation names the kinds and says that the lowest bit of the first number is 0. The
//! functions are published: MD4 in RFC 1320, and TEA by Wheeler and Needham (1994). How they
//! are used is known from what debugfs says of the hashes of names (dx_hash) that were chosen to
//! show one thing at a time: a name of one letter gives the steps, the constants, and that the
//! state is added at the end; a name of eight words, each of one letter, gives the order of the
//! words, of which one alone fits among all that there are; and names of 1 to 69 bytes give how
//! bytes become words, and what fills the last ones.

/// The kinds that can be worked out. The oldest one is named and nowhere published.
pub(crate) const HALF_MD4: u8 = 1;
pub(crate) const TEA: u8 = 2;
/// What the number of a kind grows by where bytes above 127 are not taken for negative ones.
pub(crate) const UNSIGNED: u8 = 3;

/// The state that MD4 begins with, which stands for a seed of zeros.
const START: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];

/// Up to `N` words of what is left of a name. The words behind its end repeat how much is left.
fn words<const N: usize>(rest: &[u8], unsigned: bool) -> [u32; N] {
    let fill = (rest.len() as u32).wrapping_mul(0x0101_0101);
    std::array::from_fn(|i| {
        let part = rest.get(4 * i..).unwrap_or_default();
        part.iter().take(4).fold(fill, |word, &c| {
            let c = if unsigned {
                u32::from(c)
            } else {
                c as i8 as u32
            };
            (word << 8).wrapping_add(c)
        })
    })
}
/// The rounds of MD4 with half as many words.
fn half_md4(state: &mut [u32; 4], x: [u32; 8]) {
    const ORDER: [[usize; 8]; 3] = [
        [0, 1, 2, 3, 4, 5, 6, 7],
        [1, 3, 5, 7, 0, 2, 4, 6],
        [3, 7, 2, 6, 1, 5, 0, 4],
    ];
    const SHIFT: [[u32; 4]; 3] = [[3, 7, 11, 19], [3, 5, 9, 13], [3, 9, 11, 15]];
    let [mut a, mut b, mut c, mut d] = *state;
    for round in 0..3 {
        for (i, &k) in ORDER[round].iter().enumerate() {
            let mixed = match round {
                0 => b & c | !b & d,
                1 => (b & c | b & d | c & d).wrapping_add(0x5a82_7999),
                _ => (b ^ c ^ d).wrapping_add(0x6ed9_eba1),
            };
            let new = a.wrapping_add(mixed).wrapping_add(x[k]);
            (a, d, c, b) = (d, c, b, new.rotate_left(SHIFT[round][i % 4]));
        }
    }
    for (old, new) in state.iter_mut().zip([a, b, c, d]) {
        *old = old.wrapping_add(new);
    }
}
/// Sixteen cycles of TEA, with the name as the key.
fn tea(state: &mut [u32; 4], k: [u32; 4]) {
    let (mut y, mut z, mut sum) = (state[0], state[1], 0u32);
    for _ in 0..16 {
        sum = sum.wrapping_add(0x9e37_79b9);
        let mix = |v: u32, k: &[u32]| {
            (v << 4).wrapping_add(k[0]) ^ v.wrapping_add(sum) ^ (v >> 5).wrapping_add(k[1])
        };
        y = y.wrapping_add(mix(z, &k[..2]));
        z = z.wrapping_add(mix(y, &k[2..]));
    }
    state[0] = state[0].wrapping_add(y);
    state[1] = state[1].wrapping_add(z);
}

/// The two numbers of a name: the one in an index, and the one that puts those in order whose
/// first is the same. Nothing for a kind that is not known.
pub(crate) fn hash(kind: u8, seed: &[u8; 16], name: &[u8]) -> Option<(u32, u32)> {
    let unsigned = kind >= UNSIGNED;
    let mut state = START;
    if *seed != [0; 16] {
        for (word, bytes) in state.iter_mut().zip(seed.chunks_exact(4)) {
            *word = u32::from_le_bytes(bytes.try_into().unwrap());
        }
    }
    let mut rest = name;
    let (major, minor) = match if unsigned { kind - UNSIGNED } else { kind } {
        HALF_MD4 => {
            while !rest.is_empty() {
                half_md4(&mut state, words(rest, unsigned));
                rest = rest.get(32..).unwrap_or_default();
            }
            (state[1], state[2])
        }
        TEA => {
            while !rest.is_empty() {
                tea(&mut state, words(rest, unsigned));
                rest = rest.get(16..).unwrap_or_default();
            }
            (state[0], state[1])
        }
        _ => return None,
    };
    Some((major & !1, minor))
}

/// The hash of an attribute: the bytes of its name, and then the words of its value, each on what
/// was there turned by 5 or by 16 bits. The last word is filled with zeros. This shows in what
/// debugfs writes (ea_set) for names and values of a few bytes.
pub(crate) fn attribute(name: &[u8], value: &[u8]) -> u32 {
    turned(name.iter().map(|&c| u32::from(c)), value)
}
/// The same where bytes above 127 of the name are taken for negative ones.
pub(crate) fn attribute_signed(name: &[u8], value: &[u8]) -> u32 {
    turned(name.iter().map(|&c| c as i8 as u32), value)
}
fn turned(name: impl Iterator<Item = u32>, value: &[u8]) -> u32 {
    let hash = name.fold(0u32, |hash, c| hash.rotate_left(5) ^ c);
    value.chunks(4).fold(hash, |hash, part| {
        let mut word = [0; 4];
        word[..part.len()].copy_from_slice(part);
        hash.rotate_left(16) ^ u32::from_le_bytes(word)
    })
}

/// What debugfs of e2fsprogs 1.47.2 writes.
#[test]
fn the_hash_of_an_attribute_is_that_of_debugfs() {
    let cases: [(&[u8], &[u8], u32); 6] = [
        (b"ab", b"", 0xc42),
        (b"abcdefgh", b"", 0x4073_1798),
        (b"a", b"\x01", 0x61_0001),
        (b"a", &[0; 8], 0x61),
        (b"a", b"\x01\x02\x03\x04\x05", 0x201_0467),
        (b"\xc3\xa9", b"", 0x18c9),
    ];
    for (name, value, hash) in cases {
        assert_eq!(attribute(name, value), hash);
    }
}

/// What debugfs of e2fsprogs 1.47.2 says (dx_hash), on ARM64.
#[test]
fn the_hash_of_a_name_is_that_of_debugfs() {
    const LONG: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHI";
    const HIGH: &str = "éa-ÿþ-€€€€€€-é";
    let seed = *b"\x00\x11\x22\x33\x44\x55\x66\x77\x88\x99\xaa\xbb\xcc\xdd\xee\xff";
    for (kind, seed, name, sum) in [
        (1, [0; 16], "a", (0xd5fa7d7a, 0xacb48187)),
        (1, [0; 16], LONG, (0xca6b4dfa, 0xbe8ff310)),
        (1, [0; 16], HIGH, (0x48b75f3a, 0x6cc52b41)),
        (1, seed, "a", (0x93752ee6, 0x578c30ba)),
        (1, seed, LONG, (0x1415afe4, 0xdec2cfaa)),
        (1, seed, HIGH, (0x3f5e1012, 0xdbde26ff)),
        (2, [0; 16], "a", (0x6d0ea4c0, 0xc18922df)),
        (2, [0; 16], LONG, (0x9fd0ab2e, 0x9c9cc698)),
        (2, [0; 16], HIGH, (0xcebf435a, 0x9811f7a6)),
        (2, seed, "a", (0xf9b90e84, 0x211795e4)),
        (2, seed, LONG, (0x26d84d28, 0xd45a1b89)),
        (2, seed, HIGH, (0xcf968cc0, 0x9336aed8)),
        (4, [0; 16], HIGH, (0xb1482b80, 0xe7191340)),
        (4, seed, HIGH, (0xac9e6a6c, 0xe460619c)),
        (5, [0; 16], HIGH, (0x62cc0f4a, 0xafb4fb29)),
        (5, seed, HIGH, (0xf878a4b0, 0xcf89d89b)),
    ] {
        assert_eq!(
            hash(kind, &seed, name.as_bytes()),
            Some(sum),
            "{kind} {name}"
        );
    }
    assert_eq!(hash(0, &seed, b"a"), None);
    assert_eq!(hash(6, &seed, b"a"), None);
}
