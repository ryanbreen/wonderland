//! MD5-crypt (`$1$`), from the numbered steps in passlib's documentation of
//! md5_crypt. It is weak, and here only because httpd's configuration holds
//! such passwords. `crypt`, which account passwords go through, refuses it.
use super::{Scratch, ALPHABET, MAX_PASSWORD};

/// `salt` is one to eight characters of the crypt alphabet.
pub fn crypt(password: &[u8], salt: &str) -> Result<String, &'static str> {
    if password.len() > MAX_PASSWORD || password.contains(&0) {
        return Err("invalid password length or NUL");
    }
    let known = salt.bytes().all(|b| ALPHABET.contains(&b));
    if !(1..=8).contains(&salt.len()) || !known {
        return Err("invalid salt");
    }
    let digest = |parts: &[&[u8]]| {
        let mut md5 = bu_hash::new("md5", None).expect("MD5 is always there");
        parts.iter().for_each(|part| md5.update(part));
        Scratch(md5.finish())
    };
    let salted = salt.as_bytes();
    let b = digest(&[password, salted, password]);
    let filler = Scratch(b.iter().copied().cycle().take(password.len()).collect());
    let mut parts = vec![password, b"$1$", salted, &filler];
    let mut length = password.len();
    while length != 0 {
        parts.push(if length & 1 == 1 {
            b"\0"
        } else {
            &password[..1]
        });
        length >>= 1;
    }
    let mut result = digest(&parts);
    for round in 0..1000 {
        let odd = round % 2 == 1;
        let mut parts = vec![if odd { password } else { &result }];
        if round % 3 != 0 {
            parts.push(salted);
        }
        if round % 7 != 0 {
            parts.push(password);
        }
        parts.push(if odd { &result } else { password });
        let next = digest(&parts);
        result = next;
    }
    let mut text = format!("$1${salt}$");
    let order = [12, 6, 0, 13, 7, 1, 14, 8, 2, 15, 9, 3, 5, 10, 4, 11];
    for bytes in order.map(|at: usize| result[at]).chunks(3) {
        // Low byte first, six bits at a time.
        let mut group = bytes.iter().rev().fold(0, |n, &b| n << 8 | u32::from(b));
        for _ in 0..=bytes.len() {
            text.push(ALPHABET[(group & 63) as usize] as char);
            group >>= 6;
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    // The expected hashes come from `openssl passwd -1`.
    #[test]
    fn known_hashes() {
        for (password, salt, hash) in [
            ("pw", "abcdefgh", "IQtUouv7y7Q9dRWkQEPCc."),
            (
                "a much longer password than sixteen",
                "xy",
                "cEHxrWa7fGc1UnMezW.w51",
            ),
        ] {
            let found = super::crypt(password.as_bytes(), salt);
            assert_eq!(found, Ok(format!("$1${salt}${hash}")));
        }
        assert!(super::crypt(b"pw", "ninechars").is_err());
    }
}
