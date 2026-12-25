//! bcrypt, from Provos and Mazières, A Future-Adaptable Password Scheme (USENIX,
//! 1999), over the Blowfish of Schneier's description (1993), whose tables are
//! the digits of pi. A setting is as in crypt(5): `$2b$`, the cost, `$`, and 22
//! characters of salt. `$2y$` and `$2a$` give the same hashes.
use std::sync::OnceLock;

const ALPHABET: &[u8; 64] = b"./ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
const WORDS: usize = 18 + 4 * 256;

/// `times` / `inverse` - `times` / (3 `inverse`^3) + ..., which is `times` times
/// the angle whose tangent is 1 / `inverse`. The first word is the whole part.
fn angle(inverse: u32, times: u32) -> Vec<u32> {
    fn divide(x: &mut [u32], by: u32) {
        x.iter_mut().fold(0u64, |rest, word| {
            let all = rest << 32 | u64::from(*word);
            *word = (all / u64::from(by)) as u32;
            all % u64::from(by)
        });
    }
    let mut power = vec![0; WORDS + 3];
    power[0] = times;
    divide(&mut power, inverse);
    let mut sum = power.clone();
    let (mut from, mut odd) = (0, 1);
    loop {
        while power.get(from) == Some(&0) {
            from += 1;
        }
        if from == power.len() {
            return sum;
        }
        divide(&mut power[from..], inverse * inverse);
        odd += 2;
        let mut term = vec![0; power.len()];
        term[from..].copy_from_slice(&power[from..]);
        divide(&mut term[from..], odd);
        combine(&mut sum, &term, odd % 4 == 1);
    }
}
/// Add `other`, or take it away. Neither passes what the first word holds.
fn combine(sum: &mut [u32], other: &[u32], add: bool) {
    let mut carry = i64::from(!add);
    for (word, other) in sum.iter_mut().zip(other).rev() {
        let other = if add { *other } else { !*other };
        let all = i64::from(*word) + i64::from(other) + carry;
        *word = all as u32;
        carry = all >> 32;
    }
}
/// The first 32-bit words of the fraction of pi, by Machin's formula.
fn digits_of_pi() -> &'static [u32] {
    static PI: OnceLock<Vec<u32>> = OnceLock::new();
    PI.get_or_init(|| {
        let mut pi = angle(5, 16);
        combine(&mut pi, &angle(239, 4), false);
        pi[1..=WORDS].to_vec()
    })
}

/// The key schedule of Blowfish: 18 words, and then four tables of 256.
struct State(Vec<u32>);
impl Drop for State {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.0);
    }
}
impl State {
    fn encrypt(&self, mut left: u32, mut right: u32) -> (u32, u32) {
        let (keys, boxes) = self.0.split_at(18);
        let (one, rest) = boxes.split_at(256);
        let (two, rest) = rest.split_at(256);
        let (three, four) = rest.split_at(256);
        let mix = |x: u32| {
            let [a, b, c, d] = x.to_be_bytes().map(usize::from);
            (one[a].wrapping_add(two[b]) ^ three[c]).wrapping_add(four[d])
        };
        for pair in keys[..16].chunks_exact(2) {
            left ^= pair[0];
            right ^= mix(left) ^ pair[1];
            left ^= mix(right);
        }
        (right ^ keys[17], left ^ keys[16])
    }
    /// ExpandKey of the paper.
    fn expand(&mut self, salt: [u32; 4], key: &[u32; 18]) {
        self.0.iter_mut().zip(key).for_each(|(word, key)| *word ^= key);
        let (mut left, mut right) = (0, 0);
        for at in (0..WORDS).step_by(2) {
            (left, right) = self.encrypt(left ^ salt[at % 4], right ^ salt[at % 4 + 1]);
            (self.0[at], self.0[at + 1]) = (left, right);
        }
    }
}

/// The cost, and the 22 characters of salt.
fn parse(setting: &str) -> Option<(u32, &str)> {
    let rest = ["$2b$", "$2y$", "$2a$"].iter().find_map(|kind| setting.strip_prefix(kind))?;
    let (cost, rest) = rest.split_once('$')?;
    let salt = rest.get(..22).filter(|salt| crate::digits(salt.as_bytes()))?;
    let two = cost.len() == 2 && cost.bytes().all(|b| b.is_ascii_digit());
    let cost = cost.parse().ok().filter(|cost| two && (4..=31).contains(cost))?;
    Some((cost, salt))
}
pub(crate) fn whole(stored: &str) -> bool {
    parse(stored).is_some() && stored.len() == 60 && crate::digits(&stored.as_bytes()[29..])
}

/// Bytes as characters of six bits, the highest first.
fn show(bytes: &[u8], out: &mut String) {
    for part in bytes.chunks(3) {
        let bits = part.iter().fold(0, |all, b| all << 8 | usize::from(*b)) << (24 - 8 * part.len());
        out.extend((0..=part.len()).map(|at| char::from(ALPHABET[bits >> (18 - 6 * at) & 63])));
    }
}
fn read(text: &str) -> [u8; 16] {
    let value = |b: u8| ALPHABET.iter().position(|&one| one == b).unwrap_or(0) as u128;
    // 22 characters have 132 bits, of which the last four are unused.
    let first = text.bytes().take(21).fold(0, |all, b| all << 6 | value(b));
    let last = value(text.as_bytes()[21]);
    (first << 2 | last >> 4).to_be_bytes()
}

pub(crate) fn crypt(password: &[u8], setting: &str) -> Option<String> {
    let (cost, salt) = parse(setting)?;
    let bytes = read(salt);
    let mut out = setting[..7].to_string();
    show(&bytes, &mut out);
    if out != setting[..29] {
        return None; // One of the unused bits is set.
    }
    let words = |bytes: &mut dyn Iterator<Item = u8>| -> u32 {
        bytes.take(4).fold(0, |all, b| all << 8 | u32::from(b))
    };
    // A zero ends the password, and the key is the two again and again.
    let mut endless = password.iter().copied().chain([0]).cycle();
    let mut key: [u32; 18] = std::array::from_fn(|_| words(&mut endless));
    let mut endless = bytes.into_iter().cycle();
    let salted: [u32; 18] = std::array::from_fn(|_| words(&mut endless));
    let mut state = State(digits_of_pi().to_vec());
    state.expand([salted[0], salted[1], salted[2], salted[3]], &key);
    for _ in 0..1u64 << cost {
        state.expand([0; 4], &key);
        state.expand([0; 4], &salted);
    }
    bu_sys::wipe(&mut key);
    let mut hash = Vec::new();
    for block in b"OrpheanBeholderScryDoubt".chunks_exact(8) {
        let mut bytes = block.iter().copied();
        let mut pair = (words(&mut bytes), words(&mut bytes));
        for _ in 0..64 {
            pair = state.encrypt(pair.0, pair.1);
        }
        hash.extend(pair.0.to_be_bytes());
        hash.extend(pair.1.to_be_bytes());
    }
    show(&hash[..23], &mut out);
    Some(out)
}

/// The first words that Schneier prints for the keys and the last table.
#[test]
fn the_tables_are_pi() {
    let pi = digits_of_pi();
    assert_eq!(pi[..4], [0x243f_6a88, 0x85a3_08d3, 0x1319_8a2e, 0x0370_7344]);
    assert_eq!(pi[WORDS - 2..], [0x578f_dfe3, 0x3ac3_72e6]);
}
