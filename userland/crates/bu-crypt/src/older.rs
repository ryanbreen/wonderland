//! The older methods of crypt(5): MD5-crypt, the three forms of DES, and the
//! NT hash. Their settings are those of crypt(5). The steps of MD5-crypt are in
//! Provos and Mazières, A Future-Adaptable Password Scheme (1999), section 5,
//! and those of the DES forms in crypt(3). The documentation of Passlib
//! describes the first two and BSDI's form step by step.
use crate::{digits, push, value, Scratch};

/// The setting of a whole MD5-crypt hash, or a setting itself.
fn md5_salt<'a>(setting: &'a str, magic: &str) -> Option<&'a str> {
    let salt = setting.strip_prefix(magic)?.split('$').next()?;
    let fits = |b: u8| b.is_ascii_graphic() && !b":;*!\\".contains(&b);
    (salt.len() <= 8 && salt.bytes().all(fits)).then_some(salt)
}
pub(crate) fn is_md5(stored: &str) -> bool {
    let end = md5_salt(stored, "$1$").map(|salt| &stored[3 + salt.len()..]);
    end.and_then(|end| end.strip_prefix('$'))
        .is_some_and(|hash| hash.len() == 22 && digits(hash.as_bytes()))
}
pub(crate) fn md5(password: &[u8], setting: &str) -> Option<String> {
    md5_with("$1$", password, setting)
}
/// MD5-crypt, whose digests also take in the name of the method.
pub(crate) fn md5_with(magic: &str, password: &[u8], setting: &str) -> Option<String> {
    let salt = md5_salt(setting, magic)?;
    let digest = |parts: &[&[u8]]| {
        let mut state = bu_hash::new("md5", None).expect("fixed digest name");
        parts.iter().for_each(|part| state.update(part));
        Scratch(state.finish())
    };
    let bytes = salt.as_bytes();
    let other = digest(&[password, bytes, password]);
    let mut first = vec![password, magic.as_bytes(), bytes];
    first.extend(password.chunks(16).map(|part| &other[..part.len()]));
    // One byte for each bit of the length, the lowest first.
    let mut length = password.len();
    while length != 0 {
        first.push(if length & 1 == 1 { b"\0" } else { &password[..1] });
        length >>= 1;
    }
    let mut last = digest(&first);
    for i in 0..1000 {
        let odd = i & 1 == 1;
        let mut parts: Vec<&[u8]> = vec![if odd { password } else { &last }];
        parts.extend((i % 3 != 0).then_some(bytes));
        parts.extend((i % 7 != 0).then_some(password));
        parts.push(if odd { &last } else { password });
        last = digest(&parts);
    }
    let mut out = format!("{magic}{salt}$");
    for group in [[12, 6, 0], [13, 7, 1], [14, 8, 2], [15, 9, 3], [5, 10, 4]] {
        let bits = group.iter().rev().fold(0, |all, &at| all << 8 | u64::from(last[at]));
        push(&mut out, bits, 4);
    }
    push(&mut out, u64::from(last[11]), 2);
    Some(out)
}

/// Seven bits of each of the first eight bytes, where DES has its key bits.
fn key(password: &[u8]) -> u64 {
    let bytes = password.iter().copied().chain(std::iter::repeat(0));
    bytes.take(8).fold(0, |all, b| all << 8 | u64::from(b << 1))
}
/// A block as 11 characters. The first one has the highest bits.
fn show(block: u64, out: &mut String) {
    let wide = u128::from(block) << 2;
    for at in (0..11).rev() {
        push(out, (wide >> (6 * at)) as u64, 1);
    }
}
/// Traditional DES, for a setting whose first two characters are the salt.
/// It takes eight characters of the password.
pub(crate) fn des(password: &[u8], setting: &str) -> Option<String> {
    let salt = setting.get(..2).filter(|salt| digits(salt.as_bytes()))?;
    let mut out = salt.to_string();
    let bits = value(salt.as_bytes()) as u32;
    show(bu_cipher::des::salted(key(password), 0, bits, 25), &mut out);
    Some(out)
}
/// bigcrypt: a hash of each eight characters, up to 128. From the second one
/// on, the salt is the first two characters of the hash before.
pub(crate) fn big(password: &[u8], setting: &str) -> Option<String> {
    let mut parts = password.chunks(8).take(16);
    let mut out = des(parts.next().unwrap_or_default(), setting)?;
    for part in parts {
        let next = des(part, &out[out.len() - 11..])?;
        out.push_str(&next[2..]);
    }
    Some(out)
}
/// BSDI's DES. A setting has four characters for the number of rounds, and
/// four for the salt.
pub(crate) fn bsdi(password: &[u8], setting: &str) -> Option<String> {
    let setting = setting.get(..9).filter(|s| s.starts_with('_') && digits(&s.as_bytes()[1..]))?;
    let (rounds, salt) = setting.as_bytes()[1..].split_at(4);
    let (rounds, salt) = (value(rounds) as u32, value(salt) as u32);
    if rounds == 0 {
        return None;
    }
    let mut all = key(password);
    for part in password.chunks(8).skip(1) {
        all = bu_cipher::des::salted(all, all, 0, 1) ^ key(part);
    }
    let mut out = setting.to_string();
    show(bu_cipher::des::salted(all, 0, salt, rounds), &mut out);
    Some(out)
}

/// The NT hash, which has no salt. It is MD4 of the password in UTF-16, where
/// the library that crypt(5) describes makes a character of each byte.
pub(crate) fn nt(password: &[u8], setting: &str) -> Option<String> {
    setting.strip_prefix("$3$")?;
    let wide = Scratch(password.iter().flat_map(|b| [*b, 0]).collect());
    let mut hash = bu_ntlm::md4(&wide);
    let mut out = String::from("$3$$");
    out.extend(hash.iter().map(|b| format!("{b:02x}")));
    bu_sys::wipe(&mut hash);
    Some(out)
}
pub(crate) fn is_nt(stored: &str) -> bool {
    let small = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    stored.strip_prefix("$3$$").is_some_and(|hash| hash.len() == 32 && hash.bytes().all(small))
}
