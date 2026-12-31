//! One-time codes: HOTP by RFC 4226 and TOTP by RFC 6238, with the SHA-1 that both start from,
//! and the letters of base 32 (RFC 4648) in which people see a secret.
use crate::Secret;

/// The code of a count, with 6, 7, or 8 digits.
pub fn hotp(key: &[u8], count: u64, digits: usize) -> String {
    let hash = bu_mac::hmac("sha1", key, &[&count.to_be_bytes()]);
    let at = usize::from(hash.last().copied().unwrap_or(0) & 15);
    let number = hash.iter().skip(at).take(4).fold(0u32, |all, &byte| all << 8 | u32::from(byte)) & 0x7fff_ffff;
    let digits = digits.clamp(6, 8);
    format!("{:0digits$}", number % 10u32.pow(digits as u32))
}

const LETTERS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// The letters of a secret, without the signs that only fill up the last group.
pub fn to_letters(bytes: &[u8]) -> Secret {
    let bit = |at: usize| bytes.get(at / 8).map_or(0, |byte| byte >> (7 - at % 8) & 1);
    let letter = |at: usize| (0..5).fold(0, |all, next| all << 1 | bit(at * 5 + next));
    Secret((0..(bytes.len() * 8).div_ceil(5)).map(|at| LETTERS[usize::from(letter(at))]).collect())
}

/// The bytes of a secret in letters, or nothing if something else is in it. Spaces, dashes, and
/// the size of the letters mean nothing, and the digits that people take for a letter are it.
pub fn from_letters(text: &[u8]) -> Option<Secret> {
    let (mut bytes, mut held, mut bits) = (Secret(Vec::with_capacity(text.len())), 0u32, 0);
    for sign in text {
        let sign = match sign.to_ascii_uppercase() {
            b' ' | b'-' | b'\r' => continue,
            b'0' => b'O',
            b'1' => b'L',
            b'8' => b'B',
            sign => sign,
        };
        let value = LETTERS.iter().position(|&letter| letter == sign)?;
        held = held << 5 | value as u32;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.0.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    (!bytes.0.is_empty()).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_examples_of_the_standards() {
        // RFC 4226, appendix D, and RFC 6238, appendix B, for SHA-1.
        let key = b"12345678901234567890";
        let counted = ["755224", "287082", "359152", "969429", "338314", "254676", "287922", "162583", "399871", "520489"];
        for (count, code) in counted.iter().enumerate() {
            assert_eq!(hotp(key, count as u64, 6), *code);
        }
        for (time, code) in [(59, "94287082"), (1_111_111_109, "07081804"), (1_111_111_111, "14050471"), (1_234_567_890, "89005924"), (2_000_000_000, "69279037"), (20_000_000_000, "65353130")] {
            assert_eq!(hotp(key, time / 30, 8), code);
        }
        assert_eq!(hotp(key, 59 / 30, 7), "4287082");
    }

    #[test]
    fn letters_and_back() {
        // RFC 4648, section 10.
        for (bytes, letters) in [("f", "MY"), ("fo", "MZXQ"), ("foo", "MZXW6"), ("foob", "MZXW6YQ"), ("fooba", "MZXW6YTB"), ("foobar", "MZXW6YTBOI")] {
            assert_eq!(to_letters(bytes.as_bytes()).0, letters.as_bytes());
            assert_eq!(from_letters(letters.as_bytes()).unwrap().0, bytes.as_bytes());
        }
        assert_eq!(from_letters(b"mzxw-6ytb oi\r").unwrap().0, b"foobar");
        assert_eq!(from_letters(b"0181").unwrap().0, from_letters(b"OLBL").unwrap().0);
        for wrong in [&b""[..], b"M", b"MZXW6===", b"MZ9", b"M!", b"\xff\xff"] {
            assert!(from_letters(wrong).is_none(), "{}", wrong.escape_ascii());
        }
    }
}
