//! Encrypted packets (RFC 4303), and `-E`, which decrypts those with DES or triple DES (RFC 2405
//! and RFC 2451), AES (RFC 3602), or no cipher (RFC 2410), all in CBC mode.
use super::{
    ip::{Address, Hosts},
    *,
};
use bu_cipher::{aes::Aes, des::Triple};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read},
    os::unix::ffi::OsStrExt,
};

/// The most that is read of a file with keys.
const FILE: u64 = 1 << 20;

enum Cipher {
    Triple(Triple),
    Aes(Aes),
    Clear,
}
impl Cipher {
    /// The size of a block, and of the vector at the start.
    fn sizes(&self) -> (usize, usize) {
        match self {
            Cipher::Triple(_) => (8, 8),
            Cipher::Aes(_) => (16, 16),
            // The last word is filled up all the same.
            Cipher::Clear => (4, 0),
        }
    }
}

struct Key {
    /// Whose packets it opens. Without them, all others.
    whose: Option<(u32, IpAddr)>,
    cipher: Cipher,
    /// How many bytes at the end say that nobody changed the packet. They are not checked.
    check: usize,
}

/// What `-E` said, and the files that it names, which only root may be able to read. What is wrong
/// with them is told when the first such packet comes.
#[derive(Default)]
pub struct Keys {
    text: Vec<u8>,
    /// Of each part that names one, in their order.
    files: Vec<io::Result<Vec<u8>>>,
    list: Vec<Key>,
}
impl Drop for Keys {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.text);
        for file in self.files.iter_mut().flatten() {
            bu_sys::wipe(file);
        }
    }
}
fn parts(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|b| matches!(b, b',' | b'\n'))
}
/// The name in a part of `-E` that has one.
fn file(part: &[u8]) -> Option<&OsStr> {
    part.strip_prefix(b"file ").map(|name| OsStr::from_bytes(name.trim_ascii()))
}
fn load(name: &OsStr) -> io::Result<Vec<u8>> {
    let mut all = Vec::new();
    let read = File::open(name).and_then(|f| f.take(FILE).read_to_end(&mut all));
    if let Err(e) = read {
        bu_sys::wipe(&mut all);
        return Err(e);
    }
    Ok(all)
}
impl Keys {
    /// Read the files. This comes ahead of the end of root's rights.
    pub fn new(text: &OsStr) -> Self {
        let text = text.as_bytes().to_vec();
        Keys {
            files: parts(&text).filter_map(file).map(load).collect(),
            text,
            list: Vec::new(),
        }
    }

    /// The parts go in their order, whether they are keys or name a file.
    /// What it says about wrong keys never has a word of them in it. An error ends the program.
    fn read(&mut self) -> Result<(), (u8, String)> {
        let mut text = std::mem::take(&mut self.text);
        let mut files = std::mem::take(&mut self.files).into_iter();
        let mut done = Ok(());
        for (number, part) in parts(&text).enumerate() {
            let where_ = format!("-E, key {}", number + 1);
            if let Some((name, all)) = file(part).and_then(|name| Some((name, files.next()?))) {
                let shown = bu_diag::option_value(name);
                match all {
                    Err(e) => {
                        let why = bu_sys::errno::reason(&e);
                        done = Err((13, format!("can't open {shown}: {why}")));
                    }
                    Ok(mut all) => {
                        for (number, line) in all.split(|b| *b == b'\n').enumerate() {
                            if !line.starts_with(b"#") && done.is_ok() {
                                done = self.add(line, &format!("{shown}, line {}", number + 1));
                            }
                        }
                        bu_sys::wipe(&mut all);
                    }
                }
            } else {
                done = self.add(part, &where_);
            }
            if done.is_err() {
                break;
            }
        }
        bu_sys::wipe(&mut text);
        for mut rest in files.flatten() {
            bu_sys::wipe(&mut rest);
        }
        done
    }

    fn add(&mut self, line: &[u8], where_: &str) -> Result<(), (u8, String)> {
        let mut line = line.trim_ascii();
        if line.is_empty() {
            return Ok(());
        }
        let warn = |text: &str| {
            crate::tell(format_args!(
                "{}: WARNING: {where_}: {text}",
                crate::NAME
            ));
            Ok(())
        };
        let mut whose = None;
        if let Some(at) = line.iter().position(|b| *b == b' ') {
            let mut parts = line[..at].splitn(2, |b| *b == b'@');
            let mut word = || std::str::from_utf8(parts.next()?).ok();
            let spi = word().and_then(|text| match text.strip_prefix("0x") {
                Some(hex) => u32::from_str_radix(hex, 16).ok(),
                None => text.parse().ok(),
            });
            let Some(spi) = spi else {
                return warn("the number of the security association is wrong");
            };
            let Some(host) = word().and_then(|text| text.parse().ok()) else {
                return warn("there is no address after the @");
            };
            whose = Some((spi, host));
            line = line[at..].trim_ascii();
        }
        let Some(at) = line.iter().position(|b| *b == b':') else {
            return warn("there is no algorithm and no secret");
        };
        let (name, secret) = (line[..at].to_ascii_lowercase(), &line[at + 1..]);
        let (name, check) = match name.strip_suffix(b"-hmac96") {
            Some(name) => (name, 12),
            None => (&name[..], 0),
        };
        let size = match name {
            b"des-cbc" => 8,
            b"3des-cbc" | b"des-ede3-cbc" => 24,
            b"aes128" | b"aes-128-cbc" => 16,
            b"aes192" | b"aes-192-cbc" => 24,
            b"aes256" | b"aes-256-cbc" => 32,
            b"none" => 0,
            _ => return warn("there is no such algorithm"),
        };
        let mut key = match secret.strip_prefix(b"0x") {
            None => secret.to_vec(),
            Some(hex) => {
                let digit = |b: &u8| char::from(*b).to_digit(16);
                if !hex.iter().all(|b| digit(b).is_some()) {
                    let text = format!("{where_}: the secret has a wrong digit");
                    return Err((15, text));
                }
                hex.chunks(2)
                    .map(|two| two.iter().filter_map(digit).fold(0, |all, d| all << 4 | d as u8))
                    .collect()
            }
        };
        let long = key.len();
        let cipher = match (name, key.get(..size)) {
            (_, None) => None,
            (b"none", _) => Some(Cipher::Clear),
            // Three times the same key is DES itself.
            (b"des-cbc", Some(key)) => Some(Cipher::Triple(Triple::new(&key.repeat(3)))),
            (b"3des-cbc" | b"des-ede3-cbc", Some(key)) => Some(Cipher::Triple(Triple::new(key))),
            (_, Some(key)) => Some(Cipher::Aes(Aes::new(key))),
        };
        bu_sys::wipe(&mut key);
        let Some(cipher) = cipher else {
            return warn(&format!("the secret has {long} bytes, and not {size}"));
        };
        self.list.push(Key {
            whose,
            cipher,
            check,
        });
        Ok(())
    }

    fn find(&self, spi: u32, to: IpAddr) -> Option<&Key> {
        let of = |whose| self.list.iter().find(|key| key.whose == whose);
        of(Some((spi, to))).or_else(|| of(None))
    }
}

/// The vector and all blocks after it, without the check at the end.
fn decrypt(key: &Key, sealed: &[u8]) -> Vec<u8> {
    let (_, vector) = key.cipher.sizes();
    let mut text = sealed[vector..].to_vec();
    match &key.cipher {
        Cipher::Clear => {}
        Cipher::Triple(cipher) => {
            text.as_chunks_mut::<8>()
                .0
                .iter_mut()
                .for_each(|b| cipher.decrypt(b));
        }
        Cipher::Aes(cipher) => cipher.decrypt_blocks(text.as_chunks_mut().0),
    }
    if vector > 0 {
        for (byte, before) in text.iter_mut().zip(sealed) {
            *byte ^= before;
        }
    }
    text
}

impl Show {
    pub(super) fn esp(&mut self, p: Part<'_>, h: &Hosts, hops: u8) -> Done {
        self.proto = "esp";
        if p.len < 8 {
            return Err(Cut);
        }
        p.need(8)?;
        let spi = p.u32(0)?;
        say!(
            self,
            "ESP(spi=0x{spi:08x},seq=0x{:x}), length {}",
            p.u32(4)?,
            p.len
        );
        if !self.keys.text.is_empty() {
            if let Err(wrong) = self.keys.read() {
                self.fatal = Some(wrong);
                return Ok(());
            }
        }
        let to = match h.to {
            Address::Four(a) => a.into(),
            Address::Six(a) => a.into(),
        };
        let Some(key) = self.keys.find(spi, to) else {
            return Ok(());
        };
        let (block, vector) = key.cipher.sizes();
        // Only a whole packet can be opened, for its last bytes say what is in it.
        p.need(p.len)?;
        let sealed = p.skip(8);
        let Some(size) = sealed
            .len
            .checked_sub(key.check)
            .filter(|n| *n >= vector + block && n % block == 0)
        else {
            crate::tell(format_args!(
                "{}: WARNING: a packet of ESP has {} bytes to decrypt, which are no whole blocks of {block}",
                crate::NAME,
                sealed.len.saturating_sub(key.check + vector),
            ));
            return Ok(());
        };
        let text = decrypt(key, &sealed.d[..size]);
        let [data @ .., pad, next] = &text[..] else {
            return Err(Cut);
        };
        let Some(size) = data.len().checked_sub(usize::from(*pad)) else {
            return Err(Cut);
        };
        self.o.s(": ");
        let inner = Part {
            d: &data[..size],
            len: size,
        };
        self.deeper(|show| show.inside(*next, inner, h, true, hops))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_files_go_in_their_order() {
        let path = std::env::temp_dir().join(format!("tcpdump-keys-{}", std::process::id()));
        std::fs::write(&path, "5@192.0.2.5 none:\n6@192.0.2.6 none:\n").unwrap();
        let (one, file) = ("1@192.0.2.1 none:", format!("file {}", path.display()));
        for (text, wanted) in [
            (format!("{one},{file}"), &[1, 5, 6][..]),
            (format!("{file},{one}"), &[5, 6, 1]),
            (format!("{file},{one},{file}"), &[5, 6, 1, 5, 6]),
        ] {
            let mut keys = Keys::new(OsStr::new(&text));
            keys.read().unwrap();
            let found: Vec<u32> = keys.list.iter().map(|key| key.whose.unwrap().0).collect();
            assert_eq!(found, wanted, "{text}");
        }
        std::fs::remove_file(path).unwrap();
    }
}
