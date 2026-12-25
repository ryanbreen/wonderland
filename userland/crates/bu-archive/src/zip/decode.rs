//! APPNOTE §§4.4.4–5, 5.1, 5.3, 5.6, and 5.8. Each decoder sees only its member.
//! Check output before handing each chunk to the destination.
use super::*;
use std::io::{BufReader, SeekFrom};

/// The data has the right size and another CRC. The caller has all of it by then.
#[derive(Debug)]
pub(super) struct Mismatch {
    found: u32,
    wanted: u32,
    sealed: bool,
}
impl std::error::Error for Mismatch {}
impl std::fmt::Display for Mismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("ZIP CRC mismatch")
    }
}
impl Mismatch {
    /// What the reference prints after the name of the member.
    pub(super) fn message(&self) -> String {
        let Self { found, wanted, .. } = self;
        let hint = if self.sealed {
            "    (may instead be incorrect password)\n"
        } else {
            ""
        };
        format!(" bad CRC {found:08x}  (should be {wanted:08x})\n{hint}")
    }
}

/// The data are fine as such, but there are more or fewer than the archive says.
#[derive(Debug)]
pub(super) struct WrongSize;
impl std::error::Error for WrongSize {}
impl std::fmt::Display for WrongSize {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("incorrect ZIP member size")
    }
}
impl WrongSize {
    pub(super) fn error() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, Self)
    }
}

struct Checked<W> {
    out: W,
    left: u64,
    crc: u32,
}
impl<W: Write> Write for Checked<W> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        if data.len() as u64 > self.left {
            return Err(WrongSize::error());
        }
        let n = self.out.write(data)?;
        self.crc = bu_crc::crc32(self.crc, &data[..n]);
        self.left -= n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> Result<()> {
        self.out.flush()
    }
}

impl Member {
    pub(super) fn decode(
        &self,
        r: &mut (impl Read + Seek),
        out: impl Write,
        work: &mut Work,
        password: Option<&[u8]>,
    ) -> Result<()> {
        r.seek(SeekFrom::Start(self.offset))?;
        let mut raw = r.take(self.compressed);
        let mut input = crypt::Opened::new(&mut raw, self, password)?;
        let mut dest = Checked {
            out,
            left: self.size,
            crc: 0,
        };
        match self.packing() {
            0 => {
                work.charge(self.size)?;
                io::copy(&mut input, &mut dest)?;
            }
            1 | 6 => {
                let mut stream = BufReader::new(&mut input);
                if self.packing() == 1 {
                    legacy::unshrink(&mut stream, &mut dest, self.size, work)?;
                } else {
                    legacy::explode(&mut stream, &mut dest, self.size, self.flags, work)?;
                }
                if !stream.buffer().is_empty() {
                    return Err(bad("incorrect compressed size"));
                }
            }
            8 => {
                let mut stream = BufReader::new(&mut input);
                let mut meter = bu_flate::Work::limited(work.left());
                let result =
                    bu_flate::decode(&mut stream, &mut dest, bu_flate::Format::Raw, &mut meter);
                work.charge(meter.steps)?;
                result?;
                if !stream.buffer().is_empty() {
                    return Err(bad("incorrect compressed size"));
                }
            }
            9 => {
                let mut stream = BufReader::new(&mut input);
                deflate64::decode(&mut stream, &mut dest, work)?;
                if !stream.buffer().is_empty() {
                    return Err(bad("incorrect compressed size"));
                }
            }
            12 => {
                use bu_bzip2::DecodeError;
                let mut meter = bu_bzip2::Meter::limited(work.left());
                let result = bu_bzip2::decode(&mut input, &mut dest, &mut meter);
                work.charge(meter.steps)?;
                match result {
                    Ok(false) => (),
                    Ok(true) => return Err(bad("incorrect compressed size")),
                    Err(DecodeError::Io(e)) => return Err(e),
                    Err(DecodeError::Randomised) => {
                        return Err(bad("randomised bzip2 block is not supported"))
                    }
                    Err(_) => return Err(bad("invalid bzip2 data")),
                }
            }
            14 | 95 => {
                let mut prefix = Vec::new();
                let format = if self.packing() == 14 {
                    // §5.8.8. Forward the five properties as an LZMA-alone
                    // header. Bit 1 promises EOS, otherwise supply the size
                    // (Pavlov, LZMA specification, "lzma file format").
                    let mut h = [0; 9];
                    input.read_exact(&mut h)?;
                    if h[2..4] != [5, 0] {
                        return Err(bad("invalid ZIP LZMA properties"));
                    }
                    prefix.extend_from_slice(&h[4..]);
                    let len = if self.flags & 2 != 0 {
                        u64::MAX
                    } else {
                        self.size
                    };
                    prefix.extend_from_slice(&len.to_le_bytes());
                    bu_xz::Format::Lzma
                } else {
                    bu_xz::Format::Xz
                };
                // Local decoder budget, including a 64 MiB preset dictionary.
                let options = bu_xz::Options {
                    format,
                    memory: 72 * bu_xz::MIB,
                    ..Default::default()
                };
                let mut meter = bu_xz::Meter::new(work.left());
                let result = bu_xz::decode(
                    prefix.as_slice().chain(&mut input),
                    &mut dest,
                    options,
                    &mut meter,
                );
                work.charge(meter.steps)?;
                result?;
            }
            method => {
                let text = format!("unsupported ZIP method {method}");
                return Err(io::Error::new(io::ErrorKind::InvalidData, text));
            }
        }
        input.finish()?;
        if raw.limit() != 0 || dest.left != 0 {
            return Err(WrongSize::error());
        }
        let unchecked = self.aes.as_ref().is_some_and(|aes| aes.unchecked);
        if dest.crc != self.crc && !unchecked {
            let mismatch = Mismatch {
                found: dest.crc,
                wanted: self.crc,
                sealed: self.flags & crypt::ENCRYPTED != 0,
            };
            return Err(io::Error::new(io::ErrorKind::InvalidData, mismatch));
        }
        Ok(())
    }
}
