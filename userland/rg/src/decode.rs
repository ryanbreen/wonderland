//! Inputs that are not the text itself: compressed, in another encoding, or made by a program.
use bu_locale::charset::{Charset, Decoder, Error};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, BufReader, Read, Write},
    os::unix::ffi::OsStrExt,
    process::{Child, ChildStdout, Command, Stdio},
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
    /// Nothing can be made of what was read so far.
    stuck: bool,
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
            stuck: head.is_empty(),
            raw: head,
            done: 0,
            ready: Vec::new(),
            given: 0,
            ended: false,
        }
    }

    fn fill(&mut self) -> io::Result<()> {
        if self.stuck && !self.ended {
            let old = self.raw.len();
            self.raw.resize(old + (1 << 16), 0);
            let n = self.from.read(&mut self.raw[old..]);
            self.raw.truncate(old + *n.as_ref().unwrap_or(&0));
            self.ended = n? == 0;
        }
        self.ready.clear();
        self.given = 0;
        self.done = 0;
        let mut text = String::new();
        while self.done < self.raw.len() {
            let rest = &self.raw[self.done..];
            // A character may go on in what is not read yet, but not over the end of a line.
            let near = !self.ended && rest.len() < 16;
            if near && !self.decoder.is_plain() && !rest.contains(&b'\n') {
                break;
            }
            match self.decoder.next(rest) {
                Err(Error::Short) if near => break,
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
        self.stuck = self.done == 0;
        self.raw.drain(..self.done);
        self.ready = text.into_bytes();
        Ok(())
    }
}

impl<R: Read> Read for Recoded<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.given == self.ready.len() {
            if self.ended && self.raw.is_empty() {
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

/// What is in a packed file. If something is wrong with that, the last read says so.
pub struct Unpacked {
    from: io::PipeReader,
    thread: Option<std::thread::JoinHandle<io::Result<()>>>,
}

impl Read for Unpacked {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.from.read(out)?;
        if n == 0 && !out.is_empty() {
            if let Some(Ok(result)) = self.thread.take().map(|thread| thread.join()) {
                result?;
            }
        }
        Ok(n)
    }
}

/// The text of a packed FILE, by a thread that ends when nobody reads any more.
pub fn open(packed: Packed, file: File) -> io::Result<Unpacked> {
    let (reader, writer) = io::pipe()?;
    let thread = std::thread::Builder::new().spawn(move || {
        let mut out = io::BufWriter::with_capacity(1 << 16, writer);
        unpack(packed, file, &mut out)?;
        out.flush()
    })?;
    Ok(Unpacked {
        from: reader,
        thread: Some(thread),
    })
}

/// What a program prints about a file. If the program fails, the last read says so.
pub struct Prepared {
    child: Child,
    out: Option<ChildStdout>,
    errors: Option<std::thread::JoinHandle<Vec<u8>>>,
    /// The command, for messages.
    words: String,
}

impl Prepared {
    /// Run COMMAND with PATH as its argument and FILE as its input.
    pub fn new(command: &OsStr, path: &[u8], file: File) -> io::Result<Self> {
        let path = OsStr::from_bytes(path);
        let words = format!("{command:?} {path:?}");
        let mut child = Command::new(command)
            .arg(path)
            .stdin(Stdio::from(file))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                let reason = super::reason(&error);
                io::Error::other(format!("preprocessor command could not start: '{words}': {reason}"))
            })?;
        let errors = child.stderr.take();
        let errors = std::thread::Builder::new().spawn(move || {
            let mut text = Vec::new();
            if let Some(mut errors) = errors {
                // The start of them tells what is wrong, and the program is to get rid of the rest.
                let _ = errors.by_ref().take(1 << 16).read_to_end(&mut text);
                let _ = io::copy(&mut errors, &mut io::sink());
            }
            text
        });
        if errors.is_err() {
            child.kill()?;
            child.wait()?;
        }
        Ok(Self {
            out: child.stdout.take(),
            child,
            errors: Some(errors?),
            words,
        })
    }

    /// Wait for the end of the program. ALL says that its text was read to the end. If not, one
    /// that fails without a word has only missed its reader.
    pub fn end(&mut self, all: bool) -> io::Result<()> {
        self.out = None;
        let Some(errors) = self.errors.take() else {
            return Ok(());
        };
        let status = self.child.wait()?;
        let errors = errors.join().unwrap_or_default();
        let text = errors.trim_ascii();
        if status.success() || !all && text.is_empty() {
            return Ok(());
        }
        let text = match text {
            b"" => "<stderr is empty>".into(),
            text => String::from_utf8_lossy(text),
        };
        Err(io::Error::other(format!("preprocessor command failed: '{}': {text}", self.words)))
    }
}

impl Read for Prepared {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = match &mut self.out {
            Some(from) => from.read(out)?,
            None => 0,
        };
        if n == 0 && !out.is_empty() {
            self.end(true)?;
        }
        Ok(n)
    }
}
