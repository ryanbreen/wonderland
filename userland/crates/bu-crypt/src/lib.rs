//! SHA-crypt from Drepper, Unix crypt using SHA-256 and SHA-512, steps 1–22.
//! Settings and cost bounds follow crypt(5). Passwords are limited to 1024 bytes.
//!
//! [`check`] is how a program compares a typed password with a stored hash. It
//! computes SHA-crypt here, and asks the system's library for other methods.
#![forbid(unsafe_code)]
use bu_sys::libcrypt::{self, Refusal};

const ALPHABET: &[u8; 64] = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
pub const MAX_PASSWORD: usize = 1024;
/// SHA-512-crypt cost for newly set account passwords.
pub const DEFAULT_ROUNDS: u32 = 500_000;
// Breenix's own password writers use libbreenix's constant; both must agree.
#[cfg(target_os = "breenix")]
const _: () = assert!(DEFAULT_ROUNDS == libbreenix::accounts::DEFAULT_ROUNDS);

struct Scratch(Vec<u8>);

impl Drop for Scratch {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.0);
        #[cfg(test)]
        {
            assert!(self.0.iter().all(|&b| b == 0));
            tests::WIPED.set(tests::WIPED.get() + 1);
        }
    }
}

impl std::ops::Deref for Scratch {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

pub fn salt() -> Result<String, &'static str> {
    let mut bytes = [0; 16];
    if bu_sys::random_bytes(&mut bytes).ok() != Some(bytes.len()) {
        return Err("cannot obtain 96 random salt bits");
    }
    Ok(bytes
        .iter()
        .map(|b| ALPHABET[(b & 63) as usize] as char)
        .collect())
}

/// Who checks a typed password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    /// This crate, which has SHA256 ($5$) and SHA512 ($6$).
    Own,
    /// The system's libcrypt, for every other method.
    System,
}

/// What came of one typed password and one stored hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The password is the one that was hashed.
    pub matches: bool,
    /// Who checked it, or nobody: the field holds no hash, or the system's
    /// library is not there or does not take the hash. Nothing matches then.
    pub by: Option<By>,
}

/// Compare a typed password with the password field of an account or a group.
/// An empty field, a locked one, and one that nobody can check match nothing.
pub fn check(stored: &[u8], password: &[u8]) -> Checked {
    let (matches, by) = match maker(stored) {
        Some(By::Own) => {
            let made = own_setting(stored).and_then(|setting| crypt(password, setting).ok());
            let made = made.map(|made| Scratch(made.into_bytes()));
            (made.is_some_and(|made| same(&made, stored)), Some(By::Own))
        }
        // crypt(5): the whole hash is the setting that makes it again.
        Some(By::System) => match libcrypt::crypt(password, stored) {
            Ok(made) if made.0.len() == stored.len() || is_bigcrypt(stored) => {
                (same(&made.0, stored), Some(By::System))
            }
            // The stored hash is cut short, or has more behind it.
            Ok(_) | Err(Refusal::Setting) => (false, None),
            Err(Refusal::Phrase) => (false, Some(By::System)),
        },
        None => (false, None),
    };
    Checked { matches, by }
}

/// Whether some password could match the field, as far as its form tells. This
/// may hash one with the system's library, and then takes as long as a check.
pub fn can_check(stored: &[u8]) -> bool {
    match maker(stored) {
        Some(By::Own) => true,
        Some(By::System) => check(stored, b"").by.is_some(),
        None => false,
    }
}

/// What to tell a caller whose stored password is a hash that nobody checked.
pub const UNCHECKED: &str =
    "cannot check the password: its hash is damaged, or of a method that is not supported here";

/// Whether the field looks like a hash, also one that nobody here can check.
pub fn is_hash(stored: &[u8]) -> bool {
    stored.starts_with(b"$") || is_des(stored)
}

/// Who would check this field. A field that is no whole hash has nobody, as
/// far as its form tells.
fn maker(stored: &[u8]) -> Option<By> {
    if stored.starts_with(b"$5$") || stored.starts_with(b"$6$") {
        return own_setting(stored).map(|_| By::Own);
    }
    // crypt(5): the characters that no hash has, and those of its last part.
    let printable = |b: &u8| b.is_ascii_graphic() && !b":;*!\\".contains(b);
    let known = match stored {
        [b'$', rest @ ..] => {
            rest.iter().all(printable) && rest.rsplit(|&b| b == b'$').next().is_some_and(digits)
        }
        _ => is_des(stored),
    };
    (known && libcrypt::LOADS).then_some(By::System)
}

fn digits(text: &[u8]) -> bool {
    text.iter().all(|b| ALPHABET.contains(b))
}

/// The three forms that crypt(5) gives for DES: BSDI's, the traditional one,
/// and bigcrypt.
fn is_des(stored: &[u8]) -> bool {
    match stored {
        [b'_', rest @ ..] => rest.len() == 19 && digits(rest),
        _ => stored.len() == 13 && digits(stored) || is_bigcrypt(stored),
    }
}

/// A bigcrypt hash has 2 characters of salt, and 11 for each 8 characters of
/// the password, up to 128. So its length depends on the password, and a hash of
/// another length says that the password is wrong, not that the hash is damaged.
/// The library takes one of 13 characters for traditional DES.
fn is_bigcrypt(stored: &[u8]) -> bool {
    (24..=178).contains(&stored.len()) && (stored.len() - 2) % 11 == 0 && digits(stored)
}

/// The setting of a whole SHA-crypt hash, which is what comes before its last
/// `$`. After it are 43 characters for SHA256, and 86 for SHA512.
fn own_setting(stored: &[u8]) -> Option<&str> {
    let (setting, hash) = std::str::from_utf8(stored).ok()?.rsplit_once('$')?;
    let length = if parse(setting).ok()?.bits == 256 { 43 } else { 86 };
    (hash.len() == length && digits(hash.as_bytes())).then_some(setting)
}

/// Compare each byte, so the time does not tell where the two differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    let differ = |all: u8, (a, b): (&u8, &u8)| std::hint::black_box(all | (a ^ b));
    a.len() == b.len() && a.iter().zip(b).fold(0, differ) == 0
}

/// What a SHA-crypt setting says.
struct Setting<'a> {
    bits: usize,
    rounds: u32,
    salt: &'a [u8],
}

fn parse(setting: &str) -> Result<Setting<'_>, &'static str> {
    let (bits, tail) = if let Some(t) = setting.strip_prefix("$5$") {
        (256, t)
    } else if let Some(t) = setting.strip_prefix("$6$") {
        (512, t)
    } else {
        return Err("unsupported method");
    };
    let (rounds, salt) = if let Some(cost) = tail.strip_prefix("rounds=") {
        let (n, s) = cost.split_once('$').ok_or("missing salt")?;
        let rounds = n
            .parse::<u32>()
            .ok()
            .filter(|v| (1000..=999_999_999).contains(v) && v.to_string() == n)
            .ok_or("invalid rounds")?;
        (rounds, s)
    } else {
        (5000, tail)
    };
    let salt = salt.as_bytes();
    if !(1..=16).contains(&salt.len()) || !digits(salt) {
        return Err("invalid salt");
    }
    Ok(Setting { bits, rounds, salt })
}

pub fn crypt(password: &[u8], setting: &str) -> Result<String, &'static str> {
    if password.len() > MAX_PASSWORD || password.contains(&0) {
        return Err("invalid password length or NUL");
    }
    let Setting { bits, rounds, salt } = parse(setting)?;
    let start = || bu_hash::new("sha2", Some(bits)).expect("fixed SHA-2 size");
    let mut a = start();
    a.update(password);
    a.update(salt);
    let mut b = start();
    for bytes in [password, salt, password] {
        b.update(bytes)
    }
    let alternate = Scratch(b.finish());
    let expand = |v: &[u8], n| Scratch(v.iter().copied().cycle().take(n).collect());
    a.update(&expand(&alternate, password.len()));
    let mut length = password.len();
    while length != 0 {
        a.update(if length & 1 == 1 {
            &alternate
        } else {
            password
        });
        length >>= 1;
    }
    drop(alternate);
    let mut digest = Scratch(a.finish());
    let sequence = |bytes: &[u8], times: usize| {
        let mut d = start();
        for _ in 0..times {
            d.update(bytes)
        }
        expand(&Scratch(d.finish()), bytes.len())
    };
    let p = sequence(password, password.len());
    let s = sequence(salt, 16 + usize::from(digest[0]));
    for i in 0..rounds {
        let mut c = start();
        c.update(if i & 1 == 1 { &p } else { &digest });
        if i % 3 != 0 {
            c.update(&s)
        }
        if i % 7 != 0 {
            c.update(&p)
        }
        c.update(if i & 1 == 1 { &digest } else { &p });
        digest = Scratch(c.finish());
    }
    let mut result = format!("{setting}$");
    // Step 22 uses three columns. Successive rows rotate in opposite
    // directions for the two sizes. Emit the low six bits first.
    let mut emit = |mut v: u32, n| {
        for _ in 0..n {
            result.push(ALPHABET[(v & 63) as usize] as char);
            v >>= 6
        }
    };
    let rows = digest.len() / 3;
    for row in 0..rows {
        let mut triple = [digest[row], digest[row + rows], digest[row + 2 * rows]];
        if bits == 256 {
            triple.rotate_right(row % 3)
        } else {
            triple.rotate_left(row % 3)
        }
        emit(u32::from_be_bytes([0, triple[0], triple[1], triple[2]]), 4);
        bu_sys::wipe(&mut triple);
    }
    if bits == 256 {
        emit(u16::from_le_bytes([digest[30], digest[31]]) as u32, 3)
    } else {
        emit(u32::from(digest[63]), 2)
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        pub(super) static WIPED: Cell<usize> = const { Cell::new(0) };
    }

    /// What crypt(5) names besides SHA-crypt, each made from `first-secret` by
    /// mkpasswd 5.6.3 with Debian 13's libcrypt.
    const SYSTEM: [&[u8]; 10] = [
        b"$y$j9T$9kcwJPSXjMavx2ZMUOzuF0$Qjl0a6NvpI3.OMS9k9mbcThr3EsBtFgsK3v0ugCshh0",
        b"$gy$j9T$IE0JEh26BsiFE4Iy/KcWo.$Fjlx/zRETBSyBM4emcu9vCxbYOP.0LTDyaFN8UVqt..",
        b"$7$CU..../....VNr59YlrkaenvUsXN/hYd/$f.eWM2DAVGnBNctlXBMOHYKFtD6SYzsnMZPOegdshn9",
        b"$2b$05$wkypjhhDy9FA9DUSMDVUl.RMb0stHe98qEdTXOl7O641JRq0FQLs2",
        b"$2a$05$3w1Gxn3rH/WUXuhdQV10JuMwU082D5.EV47A/CU18syQNMtJmWsSK",
        b"$md5,rounds=73301$hDHJZZGl$$lK2c2/Q1HgpuiXddzrRt9/",
        b"$1$bFue63Lk$k.T0dlHLkoGG7mf/ZG.52.",
        b"_J9..PiynaZFfEEVWh3I",
        b"lMMxgM7rFDDAU",
        b"$3$$4a0d0a0fb8c88a2889bbe3cde541c2e3",
    ];
    /// SHA-crypt from the same program.
    const OWN: [&[u8]; 2] = [
        b"$6$KGgCXse6NbBAv8e/$LbwP4CZoJKaSMSrwZhpJcxDBONeLLCRNLyEDmsjG2Xbsw.CI3JemlzR8Ok9urq6kAZiyuBk33EbqHeVDo4qxN0",
        b"$5$LPYQlCCVPRw7WlJU$EPxTRHuFTwE3mUip6fi51wweFVemA14hsFPHwfrCg49",
    ];
    /// bigcrypt from crypt_r(3) of the same library: `first-secret`, and 128
    /// characters, which are `first-secret` again and again.
    const BIGCRYPT: [&[u8]; 2] = [
        b"xYSrLTdUgwAjAH0zD0v57iI.",
        b"xYSrLTdUgwAjAlnfOZU6ZJLg6.NcNWPbYN./1L.OlJKHCchAXkxJmzUqUBRacvIeXdes6xv/diFf3kwNNwV6zwCTgwqeY9sE5B4S.lWR45fcTdSE5bLG4FI8Zbk1FuujT1.Yjo.VbY6fODz/UC83JvNbJYtgTflzOLgrmGkvkpTERuhJ.s",
    ];
    const NOBODY: Checked = Checked { matches: false, by: None };

    #[test]
    fn our_own_methods_need_no_library() {
        for hash in OWN {
            assert_eq!(check(hash, b"first-secret"), Checked { matches: true, by: Some(By::Own) });
            assert_eq!(check(hash, b"first-secreT"), Checked { matches: false, by: Some(By::Own) });
            assert!(can_check(hash) && is_hash(hash));
        }
    }

    /// Where the library is, the test's container has Debian 13's.
    #[test]
    fn the_system_checks_the_other_methods() {
        let there = libcrypt::crypt(b"", b"ab").is_ok();
        assert!(!there || libcrypt::LOADS);
        let by = there.then_some(By::System);
        for hash in SYSTEM {
            let shown = String::from_utf8_lossy(hash);
            assert_eq!(check(hash, b"first-secret"), Checked { matches: there, by }, "{shown}");
            // Traditional DES looks at eight characters, so change the first.
            for wrong in [&b"First-secret"[..], b"", b"first-secret\0"] {
                assert!(!check(hash, wrong).matches, "{shown}");
            }
            assert_eq!(can_check(hash), there, "{shown}");
            // Too long for the library, which says nothing about the hash.
            assert_eq!(check(hash, &[b'a'; 1024]), Checked { matches: false, by }, "{shown}");
        }
    }

    /// The length of what the library makes follows the typed password here.
    #[test]
    fn a_password_of_another_length_is_wrong_and_the_hash_is_whole() {
        let there = libcrypt::crypt(b"", b"ab").is_ok();
        let by = there.then_some(By::System);
        let long = b"first-secret".repeat(11);
        for (hash, right) in [(BIGCRYPT[0], &long[..12]), (BIGCRYPT[1], &long[..128])] {
            assert!(can_check(hash) == there && is_hash(hash));
            assert_eq!(check(hash, right), Checked { matches: there, by });
            for wrong in [&b""[..], &long[..8], &long[..11], &long[..13], &long[..24], &long[..100]] {
                assert_eq!(check(hash, wrong), Checked { matches: false, by }, "{wrong:?}");
            }
            for end in [14, 20, hash.len() - 1] {
                assert!(!can_check(&hash[..end]) && !is_hash(&hash[..end]), "{end}");
            }
        }
    }

    /// A program that locks a terminal asks can_check first.
    #[test]
    fn a_damaged_hash_cannot_be_checked() {
        for hash in SYSTEM.into_iter().chain(OWN) {
            let end = hash.len();
            for cut in [end - 1, end - 2, end - 9] {
                assert!(!can_check(&hash[..cut]), "{:?}", &hash[..cut]);
                assert_eq!(check(&hash[..cut], b"first-secret"), NOBODY);
            }
            assert!(!can_check(&[hash, b"."].concat()));
            // A character that no hash has there.
            assert!(!can_check(&[&hash[..end - 1], b"-"].concat()));
        }
        let tail = OWN[0].rsplit(|&b| b == b'$').next().unwrap();
        for setting in ["$6$$", "$6$rounds=999$salt$", "$6$rounds=05000$salt$", "$6$rounds=5000$",
                        "$6$seventeen-letters$", "$6$salt$more$", "$5$salt$"] {
            assert!(!can_check(&[setting.as_bytes(), tail].concat()), "{setting}");
        }
    }

    #[test]
    fn nothing_matches_a_field_without_a_whole_hash() {
        for field in [&b""[..], b"!", b"*", b"!!", b"x", b"NP", b"*LK*", b"*0", b"*1", b"ab"] {
            for typed in [&b""[..], field, b"first-secret"] {
                assert_eq!(check(field, typed), NOBODY, "{field:?} {typed:?}");
            }
            assert!(!can_check(field) && !is_hash(field), "{field:?}");
        }
        for hash in SYSTEM.into_iter().chain(OWN) {
            let matches = |field: &[u8]| check(field, b"first-secret").matches;
            for lock in [&b"!"[..], b"*", b"!!"] {
                assert!(!matches(&[lock, hash].concat()));
            }
            // Cut short, with more behind it, or with one byte changed.
            for end in (0..hash.len()).step_by(9).chain([hash.len() - 2, hash.len() - 1]) {
                assert!(!matches(&hash[..end]), "{:?}", &hash[..end]);
            }
            for more in [&b"."[..], b"$", b" ", b"\n", b"\0", b"\xff"] {
                assert!(!matches(&[hash, more].concat()));
            }
            let mut other = hash.to_vec();
            other[hash.len() - 2] ^= 1;
            assert!(!matches(&other));
        }
        for field in [&b"$"[..], b"$$", b"$6$", b"$6$salt", b"$y$", b"$y$j9T$", b"$nobody$salt$hash"] {
            assert!(!check(field, b"first-secret").matches && is_hash(field), "{field:?}");
        }
        assert_eq!(check(b"$nobody$salt$hash", b"first-secret"), NOBODY);
    }

    #[test]
    fn default_hash_verifies_and_wipes_intermediates() {
        let password = b"fixture\xffpassword";
        let setting = format!("$6$rounds={DEFAULT_ROUNDS}$abcdefghijklmnop");
        let hash = crypt(password, &setting).unwrap();
        assert!(hash.starts_with("$6$rounds=500000$"));
        // Alternate digest, expansion, initial digest, two sequence digests,
        // P, S, and the digest of each round.
        assert_eq!(WIPED.get(), 7 + DEFAULT_ROUNDS as usize);
        // Breenix's library verifier checks these hashes in the users suite
        // (suite_users_accounts); here the specification's own example pins
        // the algorithm.
        assert_eq!(
            crypt(b"Hello world!", "$6$saltstring").unwrap(),
            "$6$saltstring$svn8UoSVapNtMuq1ukKS4tPQd8iKwSMHWjl/O817G3uBnIFNjnQJuesI68u4OTLiBFdcbYEdFCoEOfaS35inz1"
        );
        let start = std::time::Instant::now();
        let check = crypt(password, &setting).unwrap();
        bu_sys::eprintln!("one default check took {:?}", start.elapsed());
        assert_eq!(check, hash);
    }
}
