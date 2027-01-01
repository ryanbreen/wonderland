//! SHA-crypt from Drepper, Unix crypt using SHA-256 and SHA-512, steps 1–22.
//! Settings and cost bounds follow crypt(5). Passwords are limited to 1024 bytes.
//!
//! [`check`] is how a program compares a typed password with a stored hash. It
//! computes most methods of crypt(5) here, and has a program of its own compute
//! yescrypt. Nobody here has gost-yescrypt, SunMD5, and SHA1-crypt.
#![forbid(unsafe_code)]
mod bcrypt;
mod older;
mod scrypt;
mod yescrypt;
pub use yescrypt::{LONGEST_YESCRYPT, PROGRAM as YESCRYPT_PROGRAM};
use yescrypt::Refusal;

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
    /// This crate, which has SHA-crypt ($5$ and $6$), MD5-crypt ($1$), bcrypt
    /// ($2a$, $2b$, and $2y$), the NT hash ($3$), scrypt ($7$), and DES.
    Own,
    /// The program yescrypt-hash, for yescrypt ($y$).
    Program,
}

/// What came of one typed password and one stored hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The password is the one that was hashed.
    pub matches: bool,
    /// Who checked it, or nobody: the field holds no hash, or the program that has the
    /// method is not there or does not take the hash. Nothing matches then.
    pub by: Option<By>,
    /// Nobody did, for want of the program.
    pub lacks: bool,
}
impl Checked {
    /// What to tell a caller whose stored hash nobody checked.
    pub fn unchecked(self) -> &'static str {
        if self.lacks { LACKING } else { UNCHECKED }
    }
}

/// Compare a typed password with the password field of an account or a group.
/// An empty field, a locked one, and one that nobody can check match nothing.
pub fn check(stored: &[u8], password: &[u8]) -> Checked {
    let mut lacks = false;
    let (matches, by) = match maker(stored) {
        Some(By::Own) => {
            let setting = own_setting(stored).unwrap_or_default();
            match hash(password, setting).map(|made| Scratch(made.into_bytes())) {
                Ok(made) => (same(&made, stored), Some(By::Own)),
                Err(PHRASE) => (false, Some(By::Own)),
                Err(_) => (false, None),
            }
        }
        // crypt(5): the whole hash is the setting that makes it again.
        Some(By::Program) => match yescrypt::hash(password, stored) {
            Ok(made) => (same(&made.0, stored), Some(By::Program)),
            Err(Refusal::Phrase) => (false, Some(By::Program)),
            Err(why) => {
                lacks = why == Refusal::Program;
                (false, None)
            }
        },
        None => (false, None),
    };
    Checked { matches, by, lacks }
}

/// Compare a password with a hash that starts with `$apr1$`, the form of MD5-crypt that files
/// of web servers have, and no account.
pub fn check_apr1(stored: &[u8], password: &[u8]) -> bool {
    let setting = std::str::from_utf8(stored).unwrap_or_default();
    if password.len() > MAX_PASSWORD {
        return false;
    }
    let made = older::md5_with("$apr1$", password, setting);
    made.is_some_and(|made| same(&Scratch(made.into_bytes()), stored))
}

/// MD5-crypt with a salt of up to 8 characters. The name is `$1$`, `$apr1$` for the files of web
/// servers, or nothing at all for those of AIX. None for a salt with a character that it cannot
/// have.
pub fn md5(name: &str, password: &[u8], salt: &str) -> Option<String> {
    let fits = password.len() <= MAX_PASSWORD && !password.contains(&0) && !salt.contains('$');
    fits.then(|| older::md5_with(name, password, &format!("{name}{salt}")))?
}

/// Whether some password could match the field, as far as its form tells. This
/// may hash one with yescrypt, and then takes as long as a check.
pub fn can_check(stored: &[u8]) -> bool {
    match maker(stored) {
        Some(By::Own) => true,
        Some(By::Program) => check(stored, b"").by.is_some(),
        None => false,
    }
}

/// Whether this system knows the method of a hash, whole or not.
pub fn knows(stored: &[u8]) -> bool {
    let own = ["$1$", "$2a$", "$2b$", "$2y$", "$3$", "$5$", "$6$", "$7$"];
    own.iter().any(|kind| stored.starts_with(kind.as_bytes()))
        || !stored.starts_with(b"$")
        || stored.starts_with(b"$y$") && yescrypt::is_there()
}

/// For a hash that is damaged, or of an unknown method.
pub const UNCHECKED: &str =
    "cannot check the password: its hash is damaged, or of a method that is not supported here";

/// Why there is no yescrypt.
pub const NO_PROGRAM: &str =
    "/usr/libexec/yescrypt-hash is missing, fails, or is not root's alone to change";
/// The same for a yescrypt hash without the program that has the method.
pub const LACKING: &str = "cannot check the password: this needs /usr/libexec/yescrypt-hash, \
     which is missing, fails, or is not root's alone to change";

/// Whether the field looks like a hash, also one that nobody here can check.
pub fn is_hash(stored: &[u8]) -> bool {
    stored.starts_with(b"$") || is_des(stored)
}

/// Who would check this field. A field that is no whole hash has nobody, as
/// far as its form tells.
fn maker(stored: &[u8]) -> Option<By> {
    if own_setting(stored).is_some() {
        return Some(By::Own);
    }
    yescrypt::whole(stored).then_some(By::Program)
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
/// One of 13 characters is of traditional DES.
fn is_bigcrypt(stored: &[u8]) -> bool {
    (24..=178).contains(&stored.len()) && (stored.len() - 2) % 11 == 0 && digits(stored)
}

/// The setting that makes a whole hash of our own methods again. For SHA-crypt
/// it is what comes before the last `$`, with 43 characters after it for
/// SHA256, and 86 for SHA512. For the others it is the hash itself.
fn own_setting(stored: &[u8]) -> Option<&str> {
    let stored = std::str::from_utf8(stored).ok().filter(|text| text.is_ascii())?;
    if !stored.starts_with("$5$") && !stored.starts_with("$6$") {
        // BSDI's form with no rounds is a setting that nobody can use.
        let whole = is_des(stored.as_bytes()) && !stored.starts_with("_....")
            || older::is_md5(stored)
            || older::is_nt(stored)
            || bcrypt::whole(stored)
            || scrypt::whole(stored);
        return whole.then_some(stored);
    }
    let (setting, hash) = stored.rsplit_once('$')?;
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

/// The number that some characters stand for, the lowest six bits first.
fn value(text: &[u8]) -> u64 {
    let one = |b: &u8| ALPHABET.iter().position(|known| known == b).unwrap_or(0) as u64;
    text.iter().rev().fold(0, |all, b| all << 6 | one(b))
}
/// The lowest bits of a number as `n` characters, the lowest six bits first.
fn push(out: &mut String, mut bits: u64, n: usize) {
    for _ in 0..n {
        out.push(ALPHABET[(bits & 63) as usize] as char);
        bits >>= 6;
    }
}

const PHRASE: &str = "invalid password length or NUL";

/// Whether this system can make a yescrypt hash: the program that has the method is there.
pub fn has_yescrypt() -> bool {
    yescrypt::is_there()
}
/// A yescrypt hash of a password, with a new salt. The cost is 1 to 11, and Debian's is 5.
pub fn yescrypt(password: &[u8], cost: u32) -> Result<String, &'static str> {
    hash(password, &yescrypt_setting(cost)?)
}
/// The setting that such a hash starts with.
pub fn yescrypt_setting(cost: u32) -> Result<String, &'static str> {
    yescrypt::setting(cost)
}

/// The hash of a password by any method that this crate has. The setting is
/// one of crypt(5), or a whole hash of a method other than SHA-crypt.
pub fn hash(password: &[u8], setting: &str) -> Result<String, &'static str> {
    if password.len() > MAX_PASSWORD || password.contains(&0) {
        return Err(PHRASE);
    }
    let made = match setting.as_bytes() {
        [b'$', b'5' | b'6', b'$', ..] => return crypt(password, setting),
        [b'$', b'1', ..] => older::md5(password, setting),
        [b'$', b'2', ..] => bcrypt::crypt(password, setting),
        [b'$', b'3', ..] => older::nt(password, setting),
        [b'$', b'7', ..] => scrypt::crypt(password, setting),
        [b'$', b'y', b'$', ..] => {
            let made = yescrypt::hash(password, setting.as_bytes())?;
            String::from_utf8(made.0.clone()).ok()
        }
        [b'$', ..] => return Err("unsupported method"),
        [b'_', ..] => older::bsdi(password, setting),
        whole if is_bigcrypt(whole) => older::big(password, setting),
        _ => older::des(password, setting),
    };
    made.ok_or("invalid setting")
}

pub fn crypt(password: &[u8], setting: &str) -> Result<String, &'static str> {
    if password.len() > MAX_PASSWORD || password.contains(&0) {
        return Err(PHRASE);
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
    let mut emit = |v: u32, n| push(&mut result, u64::from(v), n);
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

    /// From `first-secret`, by mkpasswd 5.6.3 with Debian 13's libcrypt.
    const YESCRYPT: &[u8] =
        b"$y$j9T$9kcwJPSXjMavx2ZMUOzuF0$Qjl0a6NvpI3.OMS9k9mbcThr3EsBtFgsK3v0ugCshh0";
    /// The same for methods that nobody here has.
    const FOREIGN: [&[u8]; 2] = [
        b"$gy$j9T$IE0JEh26BsiFE4Iy/KcWo.$Fjlx/zRETBSyBM4emcu9vCxbYOP.0LTDyaFN8UVqt..",
        b"$md5,rounds=73301$hDHJZZGl$$lK2c2/Q1HgpuiXddzrRt9/",
    ];
    /// Our own methods, from the same program.
    const OWN: [&[u8]; 9] = [
        b"$7$CU..../....VNr59YlrkaenvUsXN/hYd/$f.eWM2DAVGnBNctlXBMOHYKFtD6SYzsnMZPOegdshn9",
        b"$2b$05$wkypjhhDy9FA9DUSMDVUl.RMb0stHe98qEdTXOl7O641JRq0FQLs2",
        b"$2a$05$3w1Gxn3rH/WUXuhdQV10JuMwU082D5.EV47A/CU18syQNMtJmWsSK",
        b"$1$bFue63Lk$k.T0dlHLkoGG7mf/ZG.52.",
        b"_J9..PiynaZFfEEVWh3I",
        b"lMMxgM7rFDDAU",
        b"$3$$4a0d0a0fb8c88a2889bbe3cde541c2e3",
        b"$6$KGgCXse6NbBAv8e/$LbwP4CZoJKaSMSrwZhpJcxDBONeLLCRNLyEDmsjG2Xbsw.CI3JemlzR8Ok9urq6kAZiyuBk33EbqHeVDo4qxN0",
        b"$5$LPYQlCCVPRw7WlJU$EPxTRHuFTwE3mUip6fi51wweFVemA14hsFPHwfrCg49",
    ];
    /// bigcrypt from crypt_r(3) of the same library: `first-secret`, and 128
    /// characters, which are `first-secret` again and again.
    const BIGCRYPT: [&[u8]; 2] = [
        b"xYSrLTdUgwAjAH0zD0v57iI.",
        b"xYSrLTdUgwAjAlnfOZU6ZJLg6.NcNWPbYN./1L.OlJKHCchAXkxJmzUqUBRacvIeXdes6xv/diFf3kwNNwV6zwCTgwqeY9sE5B4S.lWR45fcTdSE5bLG4FI8Zbk1FuujT1.Yjo.VbY6fODz/UC83JvNbJYtgTflzOLgrmGkvkpTERuhJ.s",
    ];
    const NOBODY: Checked = Checked { matches: false, by: None, lacks: false };
    fn by(by: By, matches: bool) -> Checked {
        Checked { matches, by: Some(by), lacks: false }
    }

    #[test]
    fn our_own_methods_need_no_program() {
        for hash in OWN {
            assert_eq!(check(hash, b"first-secret"), by(By::Own, true));
            // Traditional DES looks at eight characters, so change the first.
            for wrong in [&b"First-secret"[..], b"", b"first-secret\0", &[b'a'; 1025]] {
                assert_eq!(check(hash, wrong), by(By::Own, false));
            }
            assert!(can_check(hash) && is_hash(hash));
        }
        for hash in FOREIGN {
            assert_eq!(check(hash, b"first-secret"), NOBODY);
            assert!(!can_check(hash) && is_hash(hash) && !knows(hash));
        }
    }

    /// The program is where it was installed, and then it does all of this.
    #[test]
    fn the_program_checks_yescrypt() {
        let there = has_yescrypt();
        assert_eq!((can_check(YESCRYPT), knows(YESCRYPT)), (there, there));
        // No password of crypt(3), so nobody asks the program.
        for wrong in [&b"first-secret\0"[..], &[b'a'; 512]] {
            assert_eq!(check(YESCRYPT, wrong), by(By::Program, false));
        }
        if !there {
            let lacking = Checked { lacks: true, ..NOBODY };
            assert_eq!(check(YESCRYPT, b"first-secret"), lacking);
            assert_eq!(lacking.unchecked(), LACKING);
            assert_eq!(yescrypt(b"first-secret", 5), Err(NO_PROGRAM));
            return;
        }
        assert_eq!(check(YESCRYPT, b"first-secret"), by(By::Program, true));
        for wrong in [&b"First-secret"[..], b"", &[b'a'; 511]] {
            assert_eq!(check(YESCRYPT, wrong), by(By::Program, false));
        }
        for (cost, start) in [(0, "$y$j75$"), (1, "$y$j75$"), (5, "$y$j9T$")] {
            let made = yescrypt(b"p\xffq", cost).unwrap();
            assert!(made.starts_with(start) && made.len() == 73, "{made}");
            assert_eq!(check(made.as_bytes(), b"p\xffq"), by(By::Program, true));
        }
    }

    /// Settings and results of mkpasswd 5.6.3 on Debian 13: long and short
    /// passwords, bytes that are no ASCII, and each part of a setting.
    #[test]
    fn hashes_of_the_original() {
        let long = [b'a'; 511];
        for (password, setting, end) in [
            (&b"pw"[..], "$1$abcdefgh", "$IQtUouv7y7Q9dRWkQEPCc."),
            (b"", "$1$abcdefgh", "$M55TzYaaccxVGbptZWaxX/"),
            (b"pw", "$1$ab", "$b2XAKzcGJvTR.javvk3280"),
            (b"pw", "$1$", "$F0Fc2lbYpzr3KKdKkM0Wj."),
            (b"\xc3\xa4\xffq", "$1$abcdefgh", "$WUehUtq00twSoqab9CX6T0"),
            (&long, "$1$abcdefgh", "$1TXlUD6fgRMLJlFdcj1JG/"),
            (b"", "ab", "mF1QH4PEr.E"),
            (b"\xc3\xa4\xffq", "ab", "JPujzGlbyT."),
            (b"pw", "_/...0mdQ", ".dVfiuSWzAY"),
            (b"\xc3\xa4\xffq", "$2b$05$abcdefghijklmnopqrstuu", "1HAwwUuQuNReFro2/DYdEhQSbkYsYNa"),
            (b"\xff\xffa3", "$2a$05$abcdefghijklmnopqrstuu", "BhqaHnIb6T7xc79kkPXrGoO5O8/xG0m"),
            (b"pw", "$2y$05$abcdefghijklmnopqrstuu", "HIrMEWpUCQe2YqFR3sXwQ75u4od..9q"),
            (b"pw", "$7$BU..../....abc.x/z", "$WETpyeO.c2Bb8yOE3BAAwZ02qTHRrmDiaGIzJlw3U4D"),
            (b"", "$3$$", "31d6cfe0d16ae931b73c59d7e0c089c0"),
            (b"p\xc3\xa4ssword", "$3$$", "fb6e130d5e5aa1b62bcd1e0c06f2a9fa"),
            (b"p\xffq", "$3$$", "21530aa1e969458b5da6d3ac78436ab6"),
        ] {
            assert_eq!(hash(password, setting), Ok(format!("{setting}{end}")), "{password:?}");
        }
        for bad in ["$2b$05$abcdefghijklmnopqrstuv", "$2b$03$abcdefghijklmnopqrstuu", "$2b$32$abcdefghijklmnopqrstuu",
                    "$2b$5$abcdefghijklmnopqrstuuu", "$1$abcdefghi", "a", "a!", "_....abcd", "$7$zU..../....abcd", "$y$j9T$abc"] {
            assert!(hash(b"pw", bad).is_err(), "{bad}");
        }
    }

    /// One of openssl passwd -apr1 of Debian 13.
    #[test]
    fn hashes_of_web_servers() {
        let hash = b"$apr1$abcd$U58jG9.8EC5154yQ9gkD5.";
        assert!(check_apr1(hash, b"apr1"));
        assert!(!check_apr1(hash, b"apr2"));
        assert!(!check_apr1(b"$1$abcd$x", b"x"));
        let made = |name, salt| md5(name, b"password", salt);
        assert_eq!(made("$apr1$", "abcdefgh").unwrap(), "$apr1$abcdefgh$FBwExRW4dCc8aL.OvjpIE1");
        assert_eq!(made("", "abcdefgh").unwrap(), "abcdefgh$7S6ixsNlLbWUNlgqOmWN8/");
        assert_eq!(made("$apr1$", "a$b"), None);
        assert_eq!(made("$apr1$", "abcdefghi"), None);
    }

    /// The length of a hash follows the typed password here.
    #[test]
    fn a_password_of_another_length_is_wrong_and_the_hash_is_whole() {
        let long = b"first-secret".repeat(11);
        for (hash, right) in [(BIGCRYPT[0], &long[..12]), (BIGCRYPT[1], &long[..128])] {
            assert!(can_check(hash) && is_hash(hash));
            assert_eq!(check(hash, right), by(By::Own, true));
            for wrong in [&b""[..], &long[..8], &long[..11], &long[..13], &long[..24], &long[..100]] {
                assert_eq!(check(hash, wrong), by(By::Own, false), "{wrong:?}");
            }
            for end in [14, 20, hash.len() - 1] {
                assert!(!can_check(&hash[..end]) && !is_hash(&hash[..end]), "{end}");
            }
        }
    }

    /// A program that locks a terminal asks can_check first.
    #[test]
    fn a_damaged_hash_cannot_be_checked() {
        for hash in [YESCRYPT].into_iter().chain(OWN) {
            let end = hash.len();
            for cut in [end - 1, end - 2, end - 9] {
                assert!(!can_check(&hash[..cut]), "{:?}", &hash[..cut]);
                assert_eq!(check(&hash[..cut], b"first-secret"), NOBODY);
            }
            assert!(!can_check(&[hash, b"."].concat()));
            // A character that no hash has there.
            assert!(!can_check(&[&hash[..end - 1], b"-"].concat()));
        }
        // No password makes these: unused bits in the salt of bcrypt, and no rounds.
        for hash in ["$2b$05$wkypjhhDy9FA9DUSMDVUl/RMb0stHe98qEdTXOl7O641JRq0FQLs2", "_....PiynaZFfEEVWh3I"] {
            assert!(!can_check(hash.as_bytes()), "{hash}");
            assert_eq!(check(hash.as_bytes(), b"first-secret"), NOBODY);
        }
        let tail = OWN[7].rsplit(|&b| b == b'$').next().unwrap();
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
        for hash in [YESCRYPT].into_iter().chain(OWN) {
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
