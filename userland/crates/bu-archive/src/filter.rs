//! GNU tar 1.35 §8.1.1. The pipe bounds the queue between the push
//! and pull APIs. Extraction stays on the caller's thread. The compressors
//! are those of our gzip, bzip2, xz, and zstd, so what their environment
//! variables ask for applies, as with the programs that the original starts.
use super::*;
mod lzip;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{BufReader, BufWriter, ErrorKind, Seek};
use std::process::{Child, Command, Stdio};
use std::thread;

#[derive(PartialEq, Eq, Clone)]
pub enum Codec {
    Zstd,
    Gzip,
    Bzip,
    Xz,
    Lzma,
    Lzip,
    Compress,
    Program(Vec<u8>),
}
use Codec::*;

pub(super) fn suffix(name: &[u8]) -> Option<Codec> {
    let dot = name.iter().rposition(|&b| b == b'.')?;
    Some(match &name[dot + 1..] {
        b"gz" | b"tgz" | b"taz" => Gzip,
        b"Z" | b"taZ" => Compress,
        b"bz2" | b"tz2" | b"tbz2" | b"tbz" => Bzip,
        b"xz" | b"txz" => Xz,
        b"lzma" | b"tlz" => Lzma,
        b"lz" => Lzip,
        b"lzo" => Program(b"lzop".to_vec()),
        b"zst" | b"tzst" => Zstd,
        _ => return None,
    })
}

pub(super) fn detect(prefix: &[u8], name: &[u8]) -> Option<Codec> {
    // A real tar header can itself begin with a filter signature.
    if let Ok(h) = prefix.try_into() {
        if tar::valid(h) || *h == [0; 512] {
            return None;
        }
    }
    Some(match prefix {
        [0x1f, 0x8b, ..] => Gzip,                     // RFC 1952 §2.3
        [0x1f, 0x9d, ..] => Compress,                 // compress(1), extract-compress
        [b'B', b'Z', b'h', ..] => Bzip,               // Tsai §2.2.2
        _ if prefix.starts_with(b"\xfd7zXZ\0") => Xz, // .xz §2.1
        _ if prefix.starts_with(b"LZIP") => Lzip,     // lzip manual, File format
        // bcapture --linux, tar 1.35: this prefix padded to 512 bytes
        // on stdin produced the --lzop hint with -tf -.
        _ if prefix.starts_with(b"\x89LZO\0\r\n\x1a\n") => Program(b"lzop".to_vec()),
        _ if prefix.starts_with(&0xfd2fb528u32.to_le_bytes()) => Zstd, // RFC 8878 §3.1
        // The legacy LZMA header has no magic. Use the codec's bounded
        // property and dictionary probe before falling back to the suffix.
        _ if bu_xz::check_format(prefix, Default::default()).is_ok() => Lzma,
        _ => return suffix(name),
    })
}

impl Codec {
    fn flag(&self) -> &'static str {
        match self {
            Gzip => "-z",
            Bzip => "-j",
            Xz => "-J",
            Lzma => "--lzma",
            Compress => "-Z",
            Lzip => "--lzip",
            Program(p) if p == b"lzop" => "--lzop",
            Zstd | Program(_) => "--zstd",
        }
    }
    fn encode(&self, mut r: impl Read + Send + 'static, w: impl Write) -> Result<()> {
        let mut w = BufWriter::new(w);
        match self {
            Gzip => accepted(gzip::compress(&mut r, &mut w))??,
            Zstd => accepted(zstd::compress(r, &mut w))??,
            Bzip => accepted(bzip2::piped(false, r, &mut w))??,
            Xz => accepted(xz::filter::compress("xz", r, &mut w))??,
            Lzma => accepted(xz::filter::compress("lzma", r, &mut w))??,
            Lzip => lzip::encode(r, &mut w)?,
            _ => return Err(bad("expected an internal compressor")),
        }
        w.flush()
    }
    fn decode(&self, r: impl Read, w: impl Write) -> Result<()> {
        let mut r = BufReader::new(r);
        let mut w = BufWriter::new(w);
        match self {
            Gzip => {
                let quiet = accepted(gzip::quiet())?;
                let stats = bu_flate::decode(
                    &mut r,
                    &mut w,
                    bu_flate::Format::Gzip,
                    &mut bu_flate::Work::default(),
                )
                .map_err(|e| decoder_error("\ngzip: stdin", e))?;
                if stats.trailing {
                    w.flush()?;
                    if !quiet {
                        bu_sys::eprintln!(
                            "\ngzip: stdin: decompression OK, trailing garbage ignored"
                        );
                    }
                    return Err(child_error(2));
                }
            }
            // zstd takes what is packed in the other formats, too.
            Zstd => zstd::filter::expand(&mut r, &mut w, &Default::default(), false)
                .map(drop)
                .map_err(zstd_error)?,
            Bzip => match bzip2::piped(true, r, &mut w) {
                Err(0) => {} // It showed its help, and the archive is empty.
                done => accepted(done)??,
            },
            // These flags read through xz's format probe. A forced legacy
            // decoder could interpret a plain member name as a dictionary.
            Xz | Lzma => accepted(xz::filter::decompress(r, &mut w))??,
            Lzip => {
                let mut meter = bu_xz::Meter::default();
                bu_xz::decode(r, &mut w, Default::default(), &mut meter).map_err(lzip::error)?;
            }
            Compress => {
                // Distinguish a missing compress header from corrupt LZW codes.
                let mut header = [0; 3];
                match r.read_exact(&mut header) {
                    Ok(()) if header[..2] == [0x1f, 0x9d] => {}
                    Err(e) if e.kind() != ErrorKind::UnexpectedEof => return Err(e),
                    _ => {
                        bu_sys::eprintln!("stdin: not in compressed format");
                        return Err(child_error(1));
                    }
                }
                bu_lzw::decode(&mut header.as_slice().chain(r), &mut w, |_| Ok(()))
                    .map_err(|e| decoder_error("stdin", e))?;
            }
            Program(_) => return Err(bad("expected an internal decompressor")),
        }
        w.flush()
    }
}

/// What a compressor did, or the end of tar after a fault that it has reported.
fn accepted<T>(run: std::result::Result<T, u8>) -> Result<T> {
    run.map_err(|status| child_error(status.into()))
}

// Match the filter's stderr and tar's exit tail. Preserve transport errors,
// especially BrokenPipe when the archive reader has already failed.
fn decoder_error(label: &str, err: io::Error) -> io::Error {
    match err.kind() {
        ErrorKind::UnexpectedEof => bu_sys::eprintln!("{label}: unexpected end of file"),
        ErrorKind::InvalidData => bu_sys::eprintln!("{label}: {err}"),
        _ => return err,
    }
    child_error(1)
}

fn zstd_error(err: io::Error) -> io::Error {
    use bu_zstd::Fault::*;
    let reason = match bu_zstd::fault_of(&err) {
        Some(Truncated) => "Read error (39) : premature end",
        Some(Checksum) => "Decoding error (36) : Restored data doesn't match checksum",
        Some(Corrupt) => "Decoding error (36) : Data corruption detected",
        Some(Short) => {
            bu_sys::eprintln!("zstd: /*stdin*\\: unknown header ");
            return child_error(1);
        }
        Some(Unsupported | Trailing) => {
            bu_sys::eprintln!("zstd: /*stdin*\\: unsupported format ");
            return child_error(1);
        }
        _ => return err,
    };
    bu_sys::eprintln!("/*stdin*\\ : {reason} ");
    child_error(1)
}

// GNU tar manual §3.11. Only the explicit -I command is shell text.
// Archive paths remain descriptors. Bare programs use PATH directly.
fn launch(program: &[u8], input: Stdio, output: Stdio, reading: bool, pipe: bool) -> Result<Child> {
    if program.is_empty() {
        return Err(bad("empty compression program"));
    }
    let mut cmd = if program
        .iter()
        .any(|c| c.is_ascii_whitespace() || b"'\"\\".contains(c))
    {
        let mut cmd = Command::new("/bin/sh");
        let mut script = program.to_vec();
        if reading {
            script.extend_from_slice(b" -d");
        }
        cmd.arg("-c").arg(OsStr::from_bytes(&script));
        cmd
    } else {
        let mut cmd = Command::new(OsStr::from_bytes(program));
        if reading {
            cmd.arg("-d");
        }
        cmd
    };
    match cmd.stdin(input).stdout(output).spawn() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Pinned Linux captures missing-program and missing-read.
            let mut err = io::stderr().lock();
            if reading {
                let who = if pipe { "grandchild" } else { "child" };
                write!(err, "tar ({who}): ")?;
                err.write_all(program)?;
                writeln!(err,": Cannot exec: No such file or directory\ntar ({who}): Error is not recoverable: exiting now")?;
                Err(child_error(2))
            } else {
                err.write_all(b"/bin/sh: 1: ")?;
                err.write_all(program)?;
                err.write_all(b": not found\n")?;
                Err(child_error(127))
            }
        }
        result => result,
    }
}

fn child_error(code: i32) -> io::Error {
    io::Error::other(format!(
        "Child returned status {code}\ntar: Error is not recoverable: exiting now"
    ))
}
fn wait(mut child: Child) -> Result<()> {
    let status = child.wait()?;
    if status.success() {
        Ok(())
    } else {
        Err(child_error(status.code().unwrap_or(2)))
    }
}

pub fn write(
    o: &Options,
    file: Option<File>,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<()> {
    if o.volume.multi {
        return tar::volume::write(o, file, produce);
    }
    let codec = o
        .compression
        .clone()
        .or_else(|| if o.auto { suffix(&o.archive) } else { None });
    let codec = match codec {
        Some(Compress) => Some(Program(b"compress".to_vec())),
        other => other,
    };
    let plain = match &file {
        Some(file) => file.metadata().is_ok_and(|m| m.is_file()),
        // A device can keep each write as a record.
        None => {
            use std::os::{fd::AsFd, unix::fs::FileTypeExt};
            let out = io::stdout().as_fd().try_clone_to_owned();
            let kind = out
                .and_then(|out| File::from(out).metadata())
                .map(|m| m.file_type());
            kind.is_ok_and(|kind| kind.is_file() || kind.is_fifo())
        }
    };
    o.progress.own.set(plain || codec.is_some());
    let lost = || match &file {
        Some(file) => bu_io::goes_nowhere(file),
        None => bu_io::goes_nowhere(io::stdout()),
    };
    let unseen = o.tar && codec.is_none() && !o.needs_data() && lost();
    o.progress.lost.set(unseen);
    match codec {
        None => match file {
            Some(f) => produce(&mut standard::Sink::new(o, f)),
            None => produce(&mut Stdout::archive(o.tar)),
        },
        Some(Program(program)) => {
            let mut child = launch(
                &program,
                Stdio::piped(),
                file.map_or_else(Stdio::inherit, Stdio::from),
                false,
                false,
            )?;
            let result = produce(&mut child.stdin.take().expect("piped input"));
            wait(child).and(result)
        }
        Some(codec) => {
            let (r, mut w) = io::pipe()?;
            let tar = o.tar;
            let file = file.map(|f| standard::Sink::new(o, f));
            let worker = thread::Builder::new().spawn(move || match file {
                Some(f) => codec.encode(r, f),
                None => codec.encode(r, Stdout::archive(tar)),
            })?;
            let result = produce(&mut w);
            drop(w);
            worker
                .join()
                .map_err(|_| bad("compression worker failed"))?
                .and(result)
        }
    }
}

pub fn read(
    o: &Options,
    consume: impl FnOnce(&mut dyn Read, Option<&File>) -> Result<()>,
) -> Result<()> {
    if o.volume.multi {
        return tar::volume::read(o, |r| consume(r, None));
    }
    let mut file = (o.archive != b"-")
        .then(|| File::open(path(&o.archive)).map_err(|err| o.unopened(err)))
        .transpose()?;
    if let Some(file) = &file {
        if file.metadata()?.is_dir() {
            return Err(if o.tar {
                let name = reporting::tar_name(&o.archive);
                let name = String::from_utf8_lossy(&name);
                io::Error::other(format!(
                    "{name}: Cannot read: Is a directory\n\
                     tar: At beginning of tape, quitting now\n\
                     tar: Error is not recoverable: exiting now"
                ))
            } else {
                bad("read error: Is a directory")
            });
        }
    }
    // --seek also permits skipping records on redirected standard input.
    // Read its probe through the same descriptor so stdin buffering cannot
    // move the underlying offset ahead of the archive parser.
    // The next command may read what follows the archive there.
    let mut input = None;
    if file.is_none() && o.compression.is_none() {
        use std::os::fd::AsFd;
        let stdin = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        if o.seek == Some(true) && stdin.metadata()?.is_file() {
            file = Some(stdin);
        } else {
            input = Some(stdin);
        }
    }
    let mut prefix = Vec::new();
    let mut codec = o.compression.clone();
    if o.tar && codec.is_none() {
        // Probe one POSIX block, including short reads. Replay on plain
        // streams so the first header and the btest meter stay intact.
        if let Some(f) = file.as_mut().or(input.as_mut()) {
            f.take(512).read_to_end(&mut prefix)?;
        }
        codec = detect(&prefix, &o.archive);
        // The initial probe reports EOF before a suffix-selected decoder
        // runs. An empty .Z has only the ordinary empty archive diagnostic.
        if prefix.is_empty() {
            match codec {
                Some(Compress) => codec = None,
                Some(Gzip | Bzip | Xz | Lzma) => {
                    bu_sys::eprintln!("tar: This does not look like a tar archive")
                }
                _ => {}
            }
        }
        if let Some(c) = &codec {
            if file.as_mut().is_none_or(|f| f.rewind().is_err()) {
                return Err(io::Error::other(format!(
                    "Archive is compressed. Use {} option\ntar: Error is not recoverable: exiting now",
                    c.flag()
                )));
            }
            prefix.clear();
        }
    }
    // Drain decoded padding through EOF to check trailers and avoid
    // closing a filter's output pipe while it is still writing.
    fn unpack(
        consume: impl FnOnce(&mut dyn Read, Option<&File>) -> Result<()>,
        mut r: impl Read,
        o: &Options,
    ) -> Result<()> {
        o.progress.own.set(true);
        consume(&mut r, None)?;
        io::copy(&mut r, &mut io::sink())?;
        Ok(())
    }
    match codec {
        None => {
            let source: Box<dyn Read> = match file.as_ref().or(input.as_ref()) {
                Some(f) => Box::new(f),
                None => Box::new(io::stdin().lock()),
            };
            let plain = file
                .as_ref()
                .is_some_and(|f| f.metadata().is_ok_and(|m| m.is_file()));
            o.progress.own.set(plain && o.archive != b"-");
            // No filter owns the remaining blocks of an ordinary archive.
            // cpio leaves the offset of its standard input behind the archive.
            let shared = input.as_ref().filter(|_| !o.tar);
            let mut whole = prefix.as_slice().chain(source);
            consume(&mut whole, file.as_ref().or(shared))
        }
        Some(Program(program)) => {
            let pipe = file.is_none();
            let mut child = launch(
                &program,
                file.map_or_else(Stdio::inherit, Stdio::from),
                Stdio::piped(),
                true,
                pipe,
            )?;
            let result = unpack(consume, child.stdout.take().expect("piped output"), o);
            ended(wait(child), result)
        }
        Some(codec) => {
            let (r, w) = io::pipe()?;
            let worker = thread::Builder::new().spawn(move || match file {
                Some(f) => codec.decode(f, w),
                None => codec.decode(io::stdin().lock(), w),
            })?;
            let result = unpack(consume, r, o);
            let decoded = worker
                .join()
                .map_err(|_| bad("decompression worker failed"))?;
            if decoded
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
                && result.is_err()
            {
                result
            } else {
                ended(decoded, result)
            }
        }
    }
}
/// The result of a read through a filter. A filter whose input is cut fails too, but
/// the reference has already ended by then, at the end of what the filter gave it.
fn ended(filter: Result<()>, archive: Result<()>) -> Result<()> {
    let cut = |e: &io::Error| e.get_ref().is_some_and(|e| e.to_string() == CUT);
    match archive {
        Err(e) if cut(&e) => Err(e),
        archive => filter.and(archive),
    }
}
