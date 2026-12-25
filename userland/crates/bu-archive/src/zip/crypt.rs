//! Encrypted members. Traditional PKWARE encryption, APPNOTE §6.1, keeps out a
//! casual reader and nobody else: known plain text gives the keys away. AES is
//! as the AE-1 and AE-2 description of WinZip has it, "AES Encryption
//! Information: Encryption Specification AE-1 and AE-2". Only reading knows it.
use super::*;
use std::cell::OnceCell;

/// The random bytes in front of the data, §6.1.6. The last one checks the
/// password.
pub(super) const HEADER: u64 = 12;
/// §4.4.4 bit 0.
pub(super) const ENCRYPTED: u16 = 1;
/// The method of a member with AES, §4.4.5. Its extra field has the real one.
pub(super) const AES: u16 = 99;

/// §6.1.5.
pub(super) struct Keys([u32; 3]);
impl Keys {
    pub fn new(password: &[u8]) -> Self {
        let mut keys = Self([0x1234_5678, 0x2345_6789, 0x3456_7890]);
        password.iter().for_each(|&b| keys.add(b));
        keys
    }
    fn add(&mut self, plain: u8) {
        // The CRC here is without the inversions around it.
        let step = |old: u32, b: u8| !bu_crc::crc32(!old, &[b]);
        let [a, b, c] = &mut self.0;
        *a = step(*a, plain);
        *b = b
            .wrapping_add(*a & 0xff)
            .wrapping_mul(134_775_813)
            .wrapping_add(1);
        *c = step(*c, (*b >> 24) as u8);
    }
    fn mask(&self) -> u8 {
        let n = (self.0[2] | 2) as u16;
        (n.wrapping_mul(n ^ 1) >> 8) as u8
    }
    fn seal(&mut self, plain: u8) -> u8 {
        let out = plain ^ self.mask();
        self.add(plain);
        out
    }
    pub fn open(&mut self, sealed: u8) -> u8 {
        let out = sealed ^ self.mask();
        self.add(out);
        out
    }
}

/// Encrypts what is written.
pub(super) struct Sealed<W> {
    out: W,
    keys: Keys,
}
impl<W: Write> Sealed<W> {
    /// Start with the header, which ends with `check`.
    pub fn new(out: W, password: &[u8], check: u8) -> Result<Self> {
        let mut head = [0; HEADER as usize];
        let mut filled = 0;
        while filled < head.len() {
            filled += bu_sys::random_bytes(&mut head[filled..])?;
        }
        head[HEADER as usize - 1] = check;
        let keys = Keys::new(password);
        let mut sealed = Self { out, keys };
        sealed.write_all(&head)?;
        Ok(sealed)
    }
}
impl<W: Write> Write for Sealed<W> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let mut packed = [0; 8192];
        let n = data.len().min(packed.len());
        for (to, &from) in packed.iter_mut().zip(data) {
            *to = self.keys.seal(from);
        }
        self.out.write_all(&packed[..n])?;
        Ok(n)
    }
    fn flush(&mut self) -> Result<()> {
        self.out.flush()
    }
}

/// What the extra field 0x9901 says about a member with AES.
#[derive(Clone)]
pub(super) struct Strength {
    /// The method of the data below the encryption.
    pub method: u16,
    /// AE-2 has no CRC, which would tell something about a short member.
    pub unchecked: bool,
    /// The bytes of the key.
    key: usize,
    /// The password that was right, and the keys that it gives with the member's
    /// salt. They take a while to make.
    known: OnceCell<(Vec<u8>, Vec<u8>)>,
}
impl Strength {
    /// The code at the end that proves the data, cut to ten bytes.
    const CODE: usize = 10;

    pub fn read(field: &[u8]) -> Option<Self> {
        let &[version @ 1..=2, 0, b'A', b'E', strength @ 1..=3, low, high] = field else {
            return None;
        };
        Some(Self {
            method: u16::from_le_bytes([low, high]),
            unchecked: version == 2,
            key: 8 + 8 * usize::from(strength),
            known: OnceCell::new(),
        })
    }
    /// The bytes that are not data: the salt, two to check the password, and
    /// the code.
    pub fn overhead(&self) -> u64 {
        (self.key / 2 + 2 + Self::CODE) as u64
    }
}

/// PBKDF2, RFC 8018 section 5.2, with HMAC-SHA1 and 1000 rounds.
fn stretch(password: &[u8], salt: &[u8], out: &mut [u8]) {
    for (i, part) in (1u32..).zip(out.chunks_mut(20)) {
        let mut round = bu_mac::hmac("sha1", password, &[salt, &i.to_be_bytes()]);
        let mut all = round.clone();
        for _ in 1..1000 {
            round = bu_mac::hmac("sha1", password, &[&round]);
            all.iter_mut().zip(&round).for_each(|(a, b)| *a ^= b);
        }
        part.copy_from_slice(&all[..part.len()]);
    }
}

/// AES in counter mode, with the code over the encrypted data (RFC 2104).
struct Counter {
    cipher: bu_cipher::aes::Aes,
    /// The number of the next block, from 1. It starts with its low byte.
    next: u128,
    stream: [[u8; 16]; 64],
    /// How much of `stream` is used.
    used: usize,
    /// The encrypted bytes that are left.
    left: u64,
    inner: Box<dyn bu_hash::Digest>,
    outer: [u8; 64],
}
impl Counter {
    fn new(cipher: &[u8], code: &[u8], left: u64) -> Self {
        let pad = |byte: u8| {
            let mut pad = [byte; 64];
            pad.iter_mut().zip(code).for_each(|(p, k)| *p ^= k);
            pad
        };
        let mut inner = bu_hash::new("sha1", None).expect("a name that bu-hash has");
        inner.update(&pad(0x36));
        Self {
            cipher: bu_cipher::aes::Aes::new(cipher),
            next: 1,
            stream: [[0; 16]; 64],
            used: 1024,
            left,
            inner,
            outer: pad(0x5c),
        }
    }
    fn open(&mut self, data: &mut [u8]) {
        self.inner.update(data);
        for b in data {
            if self.used == 1024 {
                for block in &mut self.stream {
                    *block = self.next.to_le_bytes();
                    self.next += 1;
                }
                self.cipher.encrypt_blocks(&mut self.stream);
                self.used = 0;
            }
            *b ^= self.stream[self.used / 16][self.used % 16];
            self.used += 1;
        }
    }
}

enum Cipher {
    None,
    Traditional(Keys),
    Aes(Box<Counter>),
}

/// The data are not the ones that were encrypted.
#[derive(Debug)]
pub(super) struct Forged;
impl std::error::Error for Forged {}
impl std::fmt::Display for Forged {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("wrong authentication code")
    }
}

/// Decrypts what is read, if the member is encrypted.
pub(super) struct Opened<R> {
    input: R,
    cipher: Cipher,
}
impl<R: Read> Opened<R> {
    /// Read and check the header of an encrypted member.
    pub fn new(input: R, e: &Member, password: Option<&[u8]>) -> Result<Self> {
        if e.flags & ENCRYPTED == 0 {
            let cipher = Cipher::None;
            return Ok(Self { input, cipher });
        }
        let password =
            password.ok_or_else(|| bad("encrypted ZIP member; give its password with -P"))?;
        match &e.aes {
            Some(aes) => Self::aes(input, aes, e.compressed, password),
            None => Self::traditional(input, e.check(), password),
        }
    }
    /// The header of a member whose first byte of the CRC, or of the time, is
    /// `check`.
    fn traditional(mut input: R, check: u8, password: &[u8]) -> Result<Self> {
        let mut keys = Keys::new(password);
        let mut head = [0; HEADER as usize];
        input
            .read_exact(&mut head)
            .map_err(|_| bad("incorrect ZIP member size"))?;
        let last = head.map(|b| keys.open(b))[HEADER as usize - 1];
        if last != check {
            return Err(bad("incorrect password"));
        }
        let cipher = Cipher::Traditional(keys);
        Ok(Self { input, cipher })
    }
    fn aes(mut input: R, aes: &Strength, compressed: u64, password: &[u8]) -> Result<Self> {
        let short = || bad("incorrect ZIP member size");
        let left = compressed.checked_sub(aes.overhead()).ok_or_else(short)?;
        let mut salt = vec![0; aes.key / 2];
        let mut check = [0; 2];
        input.read_exact(&mut salt).map_err(|_| short())?;
        input.read_exact(&mut check).map_err(|_| short())?;
        let known = aes.known.get().filter(|known| known.0 == password);
        let keys = known.map_or_else(
            || {
                let mut keys = vec![0; 2 * aes.key + 2];
                stretch(password, &salt, &mut keys);
                keys
            },
            |known| known.1.clone(),
        );
        let (cipher, rest) = keys.split_at(aes.key);
        let (code, wanted) = rest.split_at(aes.key);
        if wanted != check {
            return Err(bad("incorrect password"));
        }
        let cipher = Cipher::Aes(Box::new(Counter::new(cipher, code, left)));
        aes.known.get_or_init(|| (password.to_vec(), keys));
        Ok(Self { input, cipher })
    }
    /// All data are read. Check the code behind those with AES.
    pub fn finish(mut self) -> Result<()> {
        let Cipher::Aes(counter) = self.cipher else {
            return Ok(());
        };
        let mut code = [0; Strength::CODE];
        if counter.left != 0 {
            return Err(decode::WrongSize::error());
        }
        self.input.read_exact(&mut code)?;
        let whole = bu_mac::digest("sha1", &[&counter.outer, &counter.inner.finish()]);
        if !bu_mac::same(&whole[..Strength::CODE], &code) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, Forged));
        }
        Ok(())
    }
}
impl<R: Read> Read for Opened<R> {
    fn read(&mut self, data: &mut [u8]) -> Result<usize> {
        match &mut self.cipher {
            Cipher::None => self.input.read(data),
            Cipher::Traditional(keys) => {
                let n = self.input.read(data)?;
                data[..n].iter_mut().for_each(|b| *b = keys.open(*b));
                Ok(n)
            }
            Cipher::Aes(counter) => {
                let n = (&mut self.input).take(counter.left).read(data)?;
                counter.left -= n as u64;
                counter.open(&mut data[..n]);
                Ok(n)
            }
        }
    }
}

impl Member {
    /// The byte that ends the encryption header. With a descriptor behind the
    /// data the CRC isn't known in time, and Info-ZIP takes the time's byte.
    pub(super) fn check(&self) -> u8 {
        if self.flags & directory::DESCRIPTOR != 0 {
            (self.dos >> 8) as u8
        } else {
            (self.crc >> 24) as u8
        }
    }
    /// The method of the data, below any encryption.
    pub(super) fn packing(&self) -> u16 {
        self.aes.as_ref().map_or(self.method, |aes| aes.method)
    }
    /// The bytes that the encryption adds.
    pub(super) fn overhead(&self) -> u64 {
        match &self.aes {
            Some(aes) => aes.overhead(),
            None if self.flags & ENCRYPTED != 0 => HEADER,
            None => 0,
        }
    }
}

/// Ask for a password on the terminal, without echo.
pub(super) fn ask(prompt: &[u8]) -> Result<Vec<u8>> {
    use bu_sys::terminal::{lflag::ECHO, TCSAFLUSH, TCSANOW};
    use std::{io::BufRead, os::fd::AsFd};
    let mut tty = File::options().read(true).write(true).open("/dev/tty")?;
    let saved = bu_sys::terminal_attributes(tty.as_fd())?;
    let mut hidden = saved;
    hidden.c_lflag &= !ECHO;
    bu_sys::set_terminal_attributes(tty.as_fd(), TCSAFLUSH, &hidden)?;
    let mut line = Vec::new();
    let result = tty
        .write_all(prompt)
        .and_then(|()| io::BufReader::new(&tty).read_until(b'\n', &mut line));
    bu_sys::set_terminal_attributes(tty.as_fd(), TCSANOW, &saved)?;
    tty.write_all(b"\n")?;
    result?;
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    Ok(line)
}

/// RFC 6070 has no vector with 1000 rounds. Python's hashlib made this one.
#[test]
fn a_password_is_stretched() {
    let mut out = [0; 34];
    stretch(b"password", b"saltsalt", &mut out);
    let want = "e9febff54bfce668fde301acc85563cc9dc71ef6f8d7aaef067365be0e5e6522ef61";
    assert_eq!(bu_mac::hex(&out), want);
}
