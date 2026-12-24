//! Traditional PKWARE encryption, APPNOTE §6.1. It keeps out a casual reader
//! and nobody else: known plain text gives the keys away.
use super::*;

/// The random bytes in front of the data, §6.1.6. The last one checks the
/// password.
pub(super) const HEADER: u64 = 12;
/// §4.4.4 bit 0.
pub(super) const ENCRYPTED: u16 = 1;

/// §6.1.5.
struct Keys([u32; 3]);
impl Keys {
    fn new(password: &[u8]) -> Self {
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
    fn open(&mut self, sealed: u8) -> u8 {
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

/// Decrypts what is read, if the member is encrypted.
pub(super) struct Opened<R> {
    input: R,
    keys: Option<Keys>,
}
impl<R: Read> Opened<R> {
    /// Read and check the header of an encrypted member.
    pub fn new(mut input: R, e: &Member, password: Option<&[u8]>) -> Result<Self> {
        if e.flags & ENCRYPTED == 0 {
            return Ok(Self { input, keys: None });
        }
        let password =
            password.ok_or_else(|| bad("encrypted ZIP member; give its password with -P"))?;
        let mut keys = Keys::new(password);
        let mut head = [0; HEADER as usize];
        input
            .read_exact(&mut head)
            .map_err(|_| bad("incorrect ZIP member size"))?;
        let last = head.map(|b| keys.open(b))[HEADER as usize - 1];
        if last != e.check() {
            return Err(bad("incorrect password"));
        }
        Ok(Self {
            input,
            keys: Some(keys),
        })
    }
}
impl<R: Read> Read for Opened<R> {
    fn read(&mut self, data: &mut [u8]) -> Result<usize> {
        let n = self.input.read(data)?;
        if let Some(keys) = &mut self.keys {
            data[..n].iter_mut().for_each(|b| *b = keys.open(*b));
        }
        Ok(n)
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
