//! The client side of NTLM, as Microsoft publishes it in [MS-NLMP]: the three
//! messages, and the responses of versions 1 and 2 to a challenge. Section
//! numbers here are those of that document. Its protocols carry the messages
//! in their own ways: HTTP in base64 (RFC 4559), and SMB in its session setup.
//!
//! NTLM is weak: version 1 rests on DES and MD4, and whoever records an
//! exchange can try passwords against it. It is here for servers that take
//! nothing else.
#![forbid(unsafe_code)]
mod des;
mod md4;
use bu_mac::hmac;
pub use md4::{md4, Md4};

/// The start of each message.
const SIGN: &[u8; 8] = b"NTLMSSP\0";

/// The flags of section 2.2.2.5 that matter here.
pub mod flags {
    /// Names are in UTF-16.
    pub const UNICODE: u32 = 1;
    /// Names are in the character set of the client.
    pub const OEM: u32 = 1 << 1;
    /// The server names itself in its challenge.
    pub const REQUEST_TARGET: u32 = 1 << 2;
    pub const NTLM: u32 = 1 << 9;
    pub const ALWAYS_SIGN: u32 = 1 << 15;
    /// Extended session security, which goes with version 2.
    pub const EXTENDED: u32 = 1 << 19;
    /// The challenge has a list of facts about the server.
    pub const TARGET_INFO: u32 = 1 << 23;
}

/// What the first message of [`negotiate`] offers for names in ASCII.
pub const OFFER: u32 =
    flags::OEM | flags::REQUEST_TARGET | flags::NTLM | flags::ALWAYS_SIGN | flags::EXTENDED;

/// The first message (section 2.2.1.1), without a domain and a workstation.
/// It asks for UTF-16 when the names need it, as a server and a client can
/// have different character sets.
pub fn negotiate(login: &Login) -> Vec<u8> {
    let plain = login.user.is_ascii() && login.domain.is_ascii();
    let offer = OFFER | if plain { 0 } else { flags::UNICODE };
    let mut out = [&SIGN[..], &1u32.to_le_bytes(), &offer.to_le_bytes()].concat();
    out.resize(32, 0);
    out
}

/// What is wrong with a server's message.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wrong {
    /// It is no challenge.
    Message,
    /// It says that the facts about the server are where they cannot be.
    Info,
}

/// The second message, from the server (section 2.2.1.2).
#[derive(Clone, Debug, PartialEq)]
pub struct Challenge {
    pub flags: u32,
    pub nonce: [u8; 8],
    /// The facts about the server, which a response of version 2 repeats.
    pub info: Vec<u8>,
}
impl Challenge {
    /// Read the message. Its length bounds what it says of its parts.
    ///
    /// # Errors
    ///
    /// For a message that is no challenge.
    pub fn read(message: &[u8]) -> Result<Self, Wrong> {
        /// The end of the fields that every server sends.
        const LEAST: usize = 32;
        /// The end of the fields of a server that tells facts about itself.
        const WHOLE: usize = 48;
        let bytes = |at: usize| message.get(at..at + 4)?.try_into().ok();
        let word = |at| bytes(at).map(u32::from_le_bytes).ok_or(Wrong::Message);
        if message.len() < LEAST || !message.starts_with(SIGN) || word(8)? != 2 {
            return Err(Wrong::Message);
        }
        let flags = word(20)?;
        let nonce = message[24..32].try_into().map_err(|_| Wrong::Message)?;
        let mut info = Vec::new();
        if flags & flags::TARGET_INFO != 0 && message.len() >= WHOLE {
            let (size, at) = ((word(40)? & 0xffff) as usize, word(44)? as usize);
            if size > 0 {
                let end = at.checked_add(size).filter(|_| at >= WHOLE);
                let found = end.and_then(|end| message.get(at..end));
                info = found.ok_or(Wrong::Info)?.to_vec();
            }
        }
        Ok(Self { flags, nonce, info })
    }
    /// Whether the answer is one of version 2.
    pub fn modern(&self) -> bool {
        self.flags & flags::EXTENDED != 0
    }
}

/// Who the client is.
#[derive(Clone, Copy, Debug)]
pub struct Login<'a> {
    pub domain: &'a [u8],
    pub user: &'a [u8],
    pub password: &'a [u8],
}
impl<'a> Login<'a> {
    /// A user written DOMAIN\USER, DOMAIN/USER, or USER.
    pub fn new(name: &'a [u8], password: &'a [u8]) -> Self {
        let mark = |mark| name.iter().position(|b| *b == mark);
        let (domain, user) = match mark(b'\\').or_else(|| mark(b'/')) {
            Some(at) => (&name[..at], &name[at + 1..]),
            None => (&b""[..], name),
        };
        Self {
            domain,
            user,
            password,
        }
    }
}

/// The characters of a text. One that is not UTF-8 counts as Latin-1, where
/// each byte is one.
fn characters(text: &[u8]) -> Vec<char> {
    match std::str::from_utf8(text) {
        Ok(text) => text.chars().collect(),
        Err(_) => text.iter().map(|b| char::from(*b)).collect(),
    }
}
/// Text in UTF-16, which is how a server knows names and passwords.
fn wide(text: &[u8]) -> Vec<u8> {
    let text: String = characters(text).into_iter().collect();
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}
/// A text in capitals, in UTF-16. A letter whose capital is more than one
/// character stays, as it does in Windows.
fn capitals(text: &[u8]) -> Vec<u8> {
    let capital = |c: char| {
        let mut all = c.to_uppercase();
        all.next().filter(|_| all.next().is_none()).unwrap_or(c)
    };
    let text: String = characters(text).into_iter().map(capital).collect();
    wide(text.as_bytes())
}

/// The key that stands for a password (NTOWFv1 of section 3.3.1).
pub fn password_key(password: &[u8]) -> [u8; 16] {
    md4(&wide(password))
}
/// The key that stands for a login (NTOWFv2 of section 3.3.2).
pub fn login_key(login: &Login) -> [u8; 16] {
    let name = [capitals(login.user), wide(login.domain)].concat();
    let key = hmac("md5", &password_key(login.password), &[&name]);
    let mut out = [0; 16];
    out.copy_from_slice(&key);
    out
}

/// Encrypt a block with 7 bytes, which make a key of DES with room for the
/// parity bits that nothing here looks at.
fn seal(key: &[u8], block: [u8; 8]) -> [u8; 8] {
    let bits = key.iter().fold(0u64, |all, b| all << 8 | u64::from(*b));
    let mut wide = [0; 8];
    for (at, byte) in wide.iter_mut().enumerate() {
        *byte = (bits >> (49 - 7 * at)) as u8 & 127;
        *byte <<= 1;
    }
    des::encrypt(wide, block)
}
/// The key of the LAN Manager, which knows 14 characters and no small letters
/// (LMOWFv1 of section 3.3.1).
fn old_key(password: &[u8]) -> [u8; 16] {
    let mut text = password.to_ascii_uppercase();
    text.resize(14, 0);
    let mut out = [0; 16];
    for (half, key) in out.chunks_exact_mut(8).zip(text.chunks_exact(7)) {
        half.copy_from_slice(&seal(key, *b"KGS!@#$%"));
    }
    out
}
/// A response of version 1: the challenge under three keys (DESL of section
/// 6).
fn old_response(key: [u8; 16], nonce: [u8; 8]) -> Vec<u8> {
    let mut wide = key.to_vec();
    wide.resize(21, 0);
    let parts = wide.chunks_exact(7).map(|key| seal(key, nonce));
    parts.flatten().collect()
}

/// The answers to a challenge (section 3.3), and the key that both sides know
/// afterwards, for protocols that sign with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Proof {
    pub lm: Vec<u8>,
    pub nt: Vec<u8>,
    pub key: [u8; 16],
}

/// Prove who the client is, with 8 random bytes of its own and the time. The
/// time counts the tenths of microseconds since 1601, as Windows does.
pub fn prove(challenge: &Challenge, login: &Login, own: [u8; 8], time: u64) -> Proof {
    let mut key = [0; 16];
    if !challenge.modern() {
        let secret = password_key(login.password);
        key.copy_from_slice(&md4(&secret));
        return Proof {
            lm: old_response(old_key(login.password), challenge.nonce),
            nt: old_response(secret, challenge.nonce),
            key,
        };
    }
    let secret = login_key(login);
    let time = time.to_le_bytes();
    // Version 1 of the structure of section 2.2.2.7, which ends with an empty
    // word after the facts.
    let facts = [
        &[1, 1, 0, 0, 0, 0, 0, 0],
        &time[..],
        &own,
        &[0; 4],
        &challenge.info,
        &[0; 4],
    ];
    let facts = facts.concat();
    let answer = hmac("md5", &secret, &[&challenge.nonce, &facts]);
    key.copy_from_slice(&hmac("md5", &secret, &[&answer]));
    let old = hmac("md5", &secret, &[&challenge.nonce, &own]);
    Proof {
        lm: [&old[..], &own].concat(),
        nt: [answer, facts].concat(),
        key,
    }
}

/// The time that [`prove`] takes, from the seconds since 1970.
pub fn time(seconds: u64) -> u64 {
    /// The seconds between the starts of the two calendars.
    const BETWEEN: u64 = 11_644_473_600;
    seconds.saturating_add(BETWEEN).saturating_mul(10_000_000)
}

/// The third message (section 2.2.1.3) with a proof, and what the client calls
/// its machine.
pub fn authenticate(
    challenge: &Challenge,
    login: &Login,
    proof: &Proof,
    workstation: &[u8],
) -> Vec<u8> {
    const HEAD: usize = 64;
    let name = |text: &[u8]| {
        if challenge.flags & flags::UNICODE != 0 {
            wide(text)
        } else {
            text.to_vec()
        }
    };
    let parts = [
        proof.lm.clone(),
        proof.nt.clone(),
        name(login.domain),
        name(login.user),
        name(workstation),
    ];
    let mut head = [&SIGN[..], &3u32.to_le_bytes()].concat();
    let mut at = HEAD;
    for part in &parts {
        let size = (part.len() as u16).to_le_bytes();
        head.extend([size, size].concat());
        head.extend((at as u32).to_le_bytes());
        at += part.len();
    }
    // No key of a session goes along.
    head.extend([0; 8]);
    head.extend(challenge.flags.to_le_bytes());
    [head, parts.concat()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_mac::hex;

    const LOGIN: Login = Login {
        domain: b"Domain",
        user: b"User",
        password: b"Password",
    };
    const NONCE: [u8; 8] = [1, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef];

    /// Section 4.2.2, version 1.
    #[test]
    fn published_version_1() {
        assert_eq!(
            hex(&password_key(b"Password")),
            "a4f49c406510bdcab6824ee7c30fd852"
        );
        assert_eq!(
            hex(&old_key(b"Password")),
            "e52cac67419a9a224a3b108f3fa6cb6d"
        );
        let challenge = Challenge {
            flags: flags::UNICODE | flags::NTLM,
            nonce: NONCE,
            info: Vec::new(),
        };
        let proof = prove(&challenge, &LOGIN, [0xaa; 8], 0);
        assert_eq!(
            hex(&proof.lm),
            "98def7b87f88aa5dafe2df779688a172def11c7d5ccdef13"
        );
        assert_eq!(
            hex(&proof.nt),
            "67c43011f30298a2ad35ece64f16331c44bdbed927841f94"
        );
        assert_eq!(hex(&proof.key), "d87262b0cde4b1cb7499becccdf10784");
    }

    /// Section 4.2.4, version 2.
    #[test]
    fn published_version_2() {
        assert_eq!(hex(&login_key(&LOGIN)), "0c868a403bfd7a93a3001ef22ef02e3f");
        let text = |kind: u8, text: &str| {
            let text = wide(text.as_bytes());
            [&[kind, 0, text.len() as u8, 0], &text[..]].concat()
        };
        let info = [text(2, "Domain"), text(1, "Server"), vec![0; 4]].concat();
        let challenge = Challenge {
            flags: flags::UNICODE | flags::NTLM | flags::EXTENDED | flags::TARGET_INFO,
            nonce: NONCE,
            info,
        };
        let proof = prove(&challenge, &LOGIN, [0xaa; 8], 0);
        assert_eq!(
            hex(&proof.lm),
            "86c35097ac9cec102554764a57cccc19aaaaaaaaaaaaaaaa"
        );
        assert_eq!(hex(&proof.nt[..16]), "68cd0ab851e51c96aabc927bebef6a1c");
        assert_eq!(hex(&proof.key), "8de40ccadbc14a82f15cb0ad0de95ca3");
    }

    /// Letters beyond ASCII are characters, not bytes. The first key is the one
    /// that Samba's smbpasswd stores, and the second is Python's hmac over it.
    #[test]
    fn letters_beyond_ascii() {
        let password = "p\u{e4}ssw\u{f6}rd\u{20ac}".as_bytes();
        assert_eq!(
            hex(&password_key(password)),
            "7f20bf6e69d97371914a8807579cab5c"
        );
        let login = Login {
            domain: "d\u{f6}".as_bytes(),
            user: "\u{df}j\u{f6}rg".as_bytes(),
            password,
        };
        assert_eq!(hex(&login_key(&login)), "488ca41c31637c3024115415b4a8c360");
        let flags = |login| u32::from_le_bytes(negotiate(login)[12..16].try_into().unwrap());
        assert_eq!(flags(&login), OFFER | flags::UNICODE);
        assert_eq!(flags(&LOGIN), OFFER);
        // The same letter in Latin-1, and one beyond 16 bits.
        assert_eq!(wide(b"\xf6"), [0xf6, 0]);
        assert_eq!(wide("\u{1f511}".as_bytes()), [0x3d, 0xd8, 0x11, 0xdd]);
    }

    #[test]
    fn names() {
        for (name, domain, user) in [
            ("u", "", "u"),
            ("d\\u", "d", "u"),
            ("d/u", "d", "u"),
            ("a/b\\c", "a/b", "c"),
            ("a\\b/c", "a", "b/c"),
            ("u@d", "", "u@d"),
        ] {
            let login = Login::new(name.as_bytes(), b"");
            assert_eq!(
                (login.domain, login.user),
                (domain.as_bytes(), user.as_bytes()),
                "{name}"
            );
        }
    }

    /// A message of any length, and one that lies about its parts, is read
    /// within its bounds.
    #[test]
    fn challenges_stay_in_bounds() {
        let mut message = [&SIGN[..], &2u32.to_le_bytes(), &[0; 8]].concat();
        let own = flags::TARGET_INFO | flags::EXTENDED;
        message.extend(own.to_le_bytes());
        message.extend(NONCE);
        message.extend([0; 8]);
        message.extend([3, 0, 3, 0, 48, 0, 0, 0]);
        message.extend(b"abc");
        let read = Challenge::read(&message).unwrap();
        assert_eq!((read.nonce, &read.info[..]), (NONCE, &b"abc"[..]));
        for size in 0..message.len() {
            let found = Challenge::read(&message[..size]);
            match size {
                0..32 => assert_eq!(found, Err(Wrong::Message)),
                32..48 => assert!(found.unwrap().info.is_empty()),
                _ => assert_eq!(found, Err(Wrong::Info)),
            }
        }
        for at in [0u32, 47, 49, u32::MAX] {
            message[44..48].copy_from_slice(&at.to_le_bytes());
            assert_eq!(Challenge::read(&message), Err(Wrong::Info));
        }
    }

    #[test]
    fn messages() {
        assert_eq!(
            hex(&negotiate(&LOGIN)),
            "4e544c4d53535000010000000682080000000000000000000000000000000000"
        );
        let challenge = Challenge {
            flags: flags::OEM | flags::NTLM,
            nonce: NONCE,
            info: Vec::new(),
        };
        let login = Login::new(b"dom\\user", b"pass");
        let proof = prove(&challenge, &login, [0; 8], 0);
        let message = authenticate(&challenge, &login, &proof, b"WORKSTATION");
        assert_eq!(message.len(), 64 + 48 + 18);
        assert_eq!(hex(&message[28..36]), "0300030070000000");
        assert!(message.ends_with(b"domuserWORKSTATION"));
    }
}
