//! yescrypt ($y$), which has no published specification that is enough to write it from. A
//! port of the original is in a program of its own, <https://github.com/ryanbreen/yescrypt-hash>,
//! which this crate knows only by its manual page. The password, the setting, and the hash go
//! through pipes, and nowhere else.
use crate::{digits, ALPHABET, PHRASE};
use bu_sys::{accounts::session::Secret, helper};

/// The program that computes yescrypt.
pub const PROGRAM: &str = "/usr/libexec/yescrypt-hash";
/// crypt(3) takes no longer password, and none with a zero byte.
pub const LONGEST_YESCRYPT: usize = 511;
/// The most characters of a hash that the program can make: those of a setting, and more.
const MOST: usize = 512;

/// Why there is no hash.
#[derive(Debug, PartialEq)]
pub(crate) enum Refusal {
    Phrase,
    Setting,
    /// The program is missing, others can change it, or it failed.
    Program,
}
impl From<Refusal> for &'static str {
    fn from(why: Refusal) -> Self {
        match why {
            Refusal::Phrase => PHRASE,
            Refusal::Setting => "invalid setting",
            Refusal::Program => crate::NO_PROGRAM,
        }
    }
}

/// Whether the program is there, and only root can change it.
pub(crate) fn is_there() -> bool {
    helper::find(PROGRAM).is_ok()
}
/// Whether the text has the form of a whole hash.
pub(crate) fn whole(stored: &[u8]) -> bool {
    let parts: Vec<_> = stored.split(|&b| b == b'$').collect();
    matches!(parts[..], [b"", b"y", rules, salt, hash]
        if !rules.is_empty() && hash.len() == 43 && [rules, salt, hash].into_iter().all(digits))
}
/// The hash of a password. A whole hash is a setting too.
pub(crate) fn hash(password: &[u8], setting: &[u8]) -> Result<Secret, Refusal> {
    if password.len() > LONGEST_YESCRYPT || password.contains(&0) {
        return Err(Refusal::Phrase);
    }
    // With all its room from the start, so that no copy of the password stays elsewhere.
    let mut request = Secret(Vec::with_capacity(8 + password.len() + setting.len()));
    for part in [password, setting] {
        request.0.extend((part.len() as u32).to_be_bytes());
    }
    request.0.extend(password);
    request.0.extend(setting);
    let program = helper::find(PROGRAM).map_err(|_| Refusal::Program)?;
    let said = helper::ask(&program, &[], &[], &request.0, MOST, None).map_err(|_| Refusal::Program)?;
    match said.status {
        // Without a status, what came is a hash or it is not.
        Some(0) | None if whole(&said.output.0) => Ok(said.output),
        // Its manual page: the setting is damaged, has a wrong length, or asks for too much.
        Some(4..=6) => Err(Refusal::Setting),
        _ => Err(Refusal::Program),
    }
}

/// The start of a new setting with this cost, 1 to 11, as Debian's programs make it.
pub(crate) fn setting(cost: u32) -> Result<String, &'static str> {
    // The number of blocks, as a power of two, and their size.
    let rules = ["75", "85", "7T", "8T", "9T", "AT", "BT", "CT", "DT", "ET", "FT"];
    let rules = rules[cost.clamp(1, 11) as usize - 1];
    let mut salt = (super::salt()? + &super::salt()?).into_bytes();
    salt.truncate(22);
    // The last character stands for two bits.
    if let Some(last) = salt.last_mut() {
        *last = ALPHABET[crate::value(&[*last]) as usize & 3];
    }
    Ok(format!("$y$j{rules}${}", String::from_utf8_lossy(&salt)))
}
