//! scrypt (RFC 7914) in the `$7$` form of crypt(5): one character for the
//! logarithm of N, five for r, five for p, and the salt, whose characters are
//! the salt of scrypt as they stand.
use crate::{digits, push, value, Scratch};

/// The memory that a hash may ask for: what the highest cost of crypt(5) needs.
const MOST: u64 = 1 << 30;

struct Setting<'a> {
    text: &'a str,
    n: usize,
    r: usize,
    p: usize,
    salt: &'a [u8],
}
fn parse(setting: &str) -> Option<Setting<'_>> {
    let rest = setting.strip_prefix("$7$")?.split('$').next()?;
    let bytes = rest.as_bytes();
    if !(11..=97).contains(&bytes.len()) || !digits(bytes) {
        return None;
    }
    let [n, r, p] = [&bytes[..1], &bytes[1..6], &bytes[6..11]].map(value);
    let size = 128u64.checked_mul(r)?;
    let fits = |many: u64| size.checked_mul(many).is_some_and(|all| (1..=MOST).contains(&all));
    let many = 1u64.checked_shl(n as u32).filter(|many| *many > 1)?;
    (fits(many) && fits(p)).then_some(Setting {
        text: &setting[..3 + rest.len()],
        n: many as usize,
        r: r as usize,
        p: p as usize,
        salt: &bytes[11..],
    })
}
pub(crate) fn whole(stored: &str) -> bool {
    let end = parse(stored).map(|setting| &stored[setting.text.len()..]);
    end.and_then(|end| end.strip_prefix('$'))
        .is_some_and(|hash| hash.len() == 43 && digits(hash.as_bytes()))
}

fn sha(parts: &[&[u8]]) -> Scratch {
    let mut state = bu_hash::new("sha2", Some(256)).expect("fixed SHA-2 size");
    parts.iter().for_each(|part| state.update(part));
    Scratch(state.finish())
}
/// PBKDF2 with HMAC-SHA-256 and one iteration.
fn stretch(password: &[u8], salt: &[u8], length: usize) -> Scratch {
    let short = (password.len() > 64).then(|| sha(&[password]));
    let key = short.as_deref().unwrap_or(password);
    let pad = |byte: u8| {
        let bytes = key.iter().copied().chain(std::iter::repeat(0));
        Scratch(bytes.take(64).map(|b| b ^ byte).collect())
    };
    let (inner, outer) = (pad(0x36), pad(0x5c));
    let mut out = Scratch(Vec::with_capacity(length + 31));
    for at in 1..=length.div_ceil(32) as u32 {
        let inside = sha(&[&inner, salt, &at.to_be_bytes()]);
        out.0.extend_from_slice(&sha(&[&outer, &inside]));
    }
    out.0.truncate(length);
    out
}

type Block = [u32; 16];
/// Salsa20/8 of the exclusive or of `last` and `with`, into `last`.
fn salsa(last: &mut Block, with: &[u32]) {
    last.iter_mut().zip(with).for_each(|(x, y)| *x ^= y);
    let mut x = *last;
    let mut turn = |a: usize, b: usize, c: usize, d: usize| {
        x[b] ^= x[a].wrapping_add(x[d]).rotate_left(7);
        x[c] ^= x[b].wrapping_add(x[a]).rotate_left(9);
        x[d] ^= x[c].wrapping_add(x[b]).rotate_left(13);
        x[a] ^= x[d].wrapping_add(x[c]).rotate_left(18);
    };
    for _ in 0..4 {
        turn(0, 4, 8, 12);
        turn(5, 9, 13, 1);
        turn(10, 14, 2, 6);
        turn(15, 3, 7, 11);
        turn(0, 1, 2, 3);
        turn(5, 6, 7, 4);
        turn(10, 11, 8, 9);
        turn(15, 12, 13, 14);
    }
    last.iter_mut().zip(x).for_each(|(sum, x)| *sum = sum.wrapping_add(x));
}
/// scryptBlockMix: the even blocks go to the first half, and the odd ones to
/// the second.
fn mix(text: &[u32], out: &mut [u32]) {
    let half = text.len() / 2;
    let mut last: Block = text[text.len() - 16..].try_into().expect("16 words");
    for (at, block) in text.chunks_exact(16).enumerate() {
        salsa(&mut last, block);
        let to = at / 2 * 16 + (at % 2) * half;
        out[to..to + 16].copy_from_slice(&last);
    }
}

pub(crate) fn crypt(password: &[u8], setting: &str) -> Option<String> {
    let Setting { text, n, r, p, salt } = parse(setting)?;
    let mut block = stretch(password, salt, 128 * r * p);
    let words = 32 * r;
    let mut memory = Vec::new();
    memory.try_reserve_exact(words * n).ok()?;
    memory.resize(words * n, 0u32);
    let mut other = vec![0; words];
    for part in block.0.chunks_exact_mut(128 * r) {
        let word = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let mut now: Vec<u32> = part.chunks_exact(4).map(word).collect();
        for row in memory.chunks_exact_mut(words) {
            row.copy_from_slice(&now);
            mix(row, &mut now);
        }
        for _ in 0..n {
            let row = now[words - 16] as usize % n * words;
            now.iter_mut().zip(&memory[row..]).for_each(|(x, y)| *x ^= y);
            mix(&now, &mut other);
            std::mem::swap(&mut now, &mut other);
        }
        part.chunks_exact_mut(4).zip(&now).for_each(|(b, x)| b.copy_from_slice(&x.to_le_bytes()));
        bu_sys::wipe(&mut now);
    }
    bu_sys::wipe(&mut other);
    bu_sys::wipe(&mut memory);
    let hash = stretch(password, &block, 32);
    let mut out = format!("{text}$");
    for part in hash.chunks(3) {
        let bits = part.iter().rev().fold(0, |all, b| all << 8 | u64::from(*b));
        push(&mut out, bits, part.len() + 1);
    }
    Some(out)
}
