//! Inputs that are not the text itself: compressed, in another encoding, or made by a program.
use bu_locale::charset::{Charset, Decoder};
use std::{
    fs::File,
    io::{self, BufReader, Read, Write},
};

/// The set that a name of the web's standard for encodings stands for.
pub fn known(name: &str) -> Option<Charset> {
    let small = name.trim().to_ascii_lowercase();
    // The standard gives these names to the sets that their texts are really in.
    let real = match &small[..] {
        "ascii" | "us-ascii" | "latin1" | "l1" | "iso-8859-1" | "iso8859-1" | "iso88591"
        | "iso_8859-1" | "iso-ir-100" | "csisolatin1" | "cp819" | "ibm819" | "windows-1252"
        | "x-cp1252" | "cp1252" => "CP1252",
        "latin5" | "iso-8859-9" | "iso8859-9" | "iso88599" | "l5" | "windows-1254" => "CP1254",
        "tis-620" | "iso-8859-11" | "windows-874" | "dos-874" => "CP874",
        "utf-16" | "utf-16le" | "unicode" | "ucs-2" | "iso-10646-ucs-2" => "UTF-16LE",
        "utf-8" | "utf8" | "unicode-1-1-utf-8" | "x-unicode20utf8" => "UTF-8",
        "sjis" | "shift_jis" | "shift-jis" | "x-sjis" | "ms_kanji" | "windows-31j" | "ms932" => {
            "CP932"
        }
        "gb2312" | "gbk" | "chinese" | "x-gbk" | "gb_2312-80" => "GBK",
        "euc-kr" | "korean" | "ks_c_5601-1987" | "ksc5601" | "windows-949" => "CP949",
        "x-euc-jp" => "EUC-JP",
        "macintosh" | "mac" | "x-mac-roman" => "MACINTOSH",
        "logical" => "ISO-8859-8",
        "arabic" => "ISO-8859-6",
        "greek" => "ISO-8859-7",
        "cyrillic" => "ISO-8859-5",
        "hebrew" => "ISO-8859-8",
        other => {
            let sets = [
                "utf-16be", "big5", "big5-hkscs", "euc-jp", "iso-2022-jp", "gb18030", "koi8-r",
                "koi8-u", "ibm866", "cp866",
            ];
            let numbered = ["iso-8859-", "iso8859-", "windows-125", "cp125", "x-cp125"];
            if !sets.contains(&other) && !numbered.iter().any(|start| other.starts_with(start)) {
                return None;
            }
            other
        }
    };
    let real = real.strip_prefix("x-").unwrap_or(real).replace("windows-", "cp");
    Charset::parse(&real)
}

/// An input in another encoding, as UTF-8.
pub struct Recoded<R> {
    from: R,
    decoder: Decoder,
    raw: Vec<u8>,
    done: usize,
    ready: Vec<u8>,
    given: usize,
    ended: bool,
}

impl<R: Read> Recoded<R> {
    /// HEAD was read from FROM before.
    pub fn new(from: R, head: Vec<u8>, charset: Charset) -> Self {
        Self {
            from,
            decoder: Decoder::new(charset),
            raw: head,
            done: 0,
            ready: Vec::new(),
            given: 0,
            ended: false,
        }
    }

    fn fill(&mut self) -> io::Result<()> {
        self.raw.drain(..self.done);
        self.done = 0;
        let old = self.raw.len();
        // What was given at the start is enough for once.
        if old < 64 && !self.ended {
            self.raw.resize(1 << 16, 0);
            let n = self.from.read(&mut self.raw[old..]);
            self.raw.truncate(old + *n.as_ref().unwrap_or(&0));
            self.ended = n? == 0;
        }
        self.ready.clear();
        self.given = 0;
        let mut text = String::new();
        while self.done < self.raw.len() {
            let rest = &self.raw[self.done..];
            // A character may go on in what is not read yet.
            if rest.len() < 16 && !self.ended {
                break;
            }
            match self.decoder.next(rest) {
                Ok((c, width)) => {
                    text.extend(c);
                    if width == 0 && c.is_none() {
                        self.done += 1;
                    }
                    self.done += width;
                }
                Err(_) => {
                    text.push(char::REPLACEMENT_CHARACTER);
                    self.done += 1;
                }
            }
        }
        self.done = self.done.min(self.raw.len());
        self.ready = text.into_bytes();
        Ok(())
    }
}

impl<R: Read> Read for Recoded<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.given == self.ready.len() {
            if self.ended && self.done >= self.raw.len() {
                return Ok(0);
            }
            self.fill()?;
        }
        let n = out.len().min(self.ready.len() - self.given);
        out[..n].copy_from_slice(&self.ready[self.given..self.given + n]);
        self.given += n;
        Ok(n)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Packed {
    Gzip,
    Bzip2,
    Xz,
    Lzma,
    Lz4,
    Brotli,
    Zstd,
    Compress,
}

/// The format that a file's name says it has.
pub fn packed(path: &[u8]) -> Option<Packed> {
    let name = path.rsplit(|&b| b == b'/').next()?;
    let dot = name.iter().rposition(|&b| b == b'.')?;
    Some(match &name[dot + 1..] {
        b"gz" | b"tgz" => Packed::Gzip,
        b"bz2" | b"tbz2" => Packed::Bzip2,
        b"xz" | b"txz" => Packed::Xz,
        b"lzma" => Packed::Lzma,
        b"lz4" => Packed::Lz4,
        b"br" => Packed::Brotli,
        b"zst" | b"zstd" => Packed::Zstd,
        b"Z" => Packed::Compress,
        _ => return None,
    })
}

fn unpack(packed: Packed, file: File, mut out: &mut dyn Write) -> io::Result<()> {
    let mut input = BufReader::with_capacity(1 << 16, file);
    let xz = |format| bu_xz::Options {
        format,
        ..bu_xz::Options::default()
    };
    match packed {
        Packed::Gzip => {
            let mut work = bu_flate::Work::default();
            bu_flate::decode(&mut input, &mut out, bu_flate::Format::Gzip, &mut work)?;
        }
        Packed::Bzip2 => match bu_bzip2::decode(input, out, &mut bu_bzip2::Meter::default()) {
            Ok(_) => {}
            Err(bu_bzip2::DecodeError::Io(error)) => return Err(error),
            Err(bu_bzip2::DecodeError::Truncated) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Err(_) => {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "this is no bzip2 data"))
            }
        },
        Packed::Xz => bu_xz::decode(input, out, xz(bu_xz::Format::Xz), &mut Default::default())?,
        Packed::Lzma => bu_xz::decode(input, out, xz(bu_xz::Format::Lzma), &mut Default::default())?,
        Packed::Lz4 => bu_lz4::decode_all(&mut input, out)?,
        Packed::Brotli => {
            bu_brotli::decode(input, out)?;
        }
        Packed::Zstd => {
            bu_zstd::decode(input, out)?;
        }
        Packed::Compress => {
            bu_lzw::decode(&mut input, &mut out, |_| Ok(()))?;
        }
    }
    Ok(())
}

/// A pipe with the text of a packed FILE, and the thread that writes it.
pub fn open(packed: Packed, file: File) -> io::Result<(File, Unpacker)> {
    let (reader, writer) = io::pipe()?;
    let thread = std::thread::spawn(move || {
        let mut out = io::BufWriter::with_capacity(1 << 16, writer);
        unpack(packed, file, &mut out)?;
        out.flush()
    });
    let reader: std::os::fd::OwnedFd = reader.into();
    Ok((reader.into(), thread))
}

pub type Unpacker = std::thread::JoinHandle<io::Result<()>>;
