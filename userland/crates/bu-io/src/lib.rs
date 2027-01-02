//! Byte-oriented standard streams. Finish explicitly so a deferred I/O
//! error (including EPIPE) reaches the command before it chooses its status.
#![forbid(unsafe_code)]
mod streams;
use std::io::{self, BufRead, BufWriter, Read, Write};
use std::os::fd::AsFd;
pub use streams::{standard_output, stderr, stdin, stdout, Output};

/// Each dash borrows the same buffered stdin, including interleaved paste operands.
pub fn input(path: impl AsRef<std::path::Path>) -> io::Result<Box<dyn io::BufRead>> {
    let path = path.as_ref().as_os_str();
    if path == "-" {
        stdin()
    } else {
        Ok(Box::new(io::BufReader::new(std::fs::File::open(path)?)))
    }
}

/// Whether what is written there is lost: it is the device /dev/null, under any name.
pub fn goes_nowhere(out: impl AsFd) -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let file = out.as_fd().try_clone_to_owned().map(std::fs::File::from);
    let device = |m: std::fs::Metadata| m.file_type().is_char_device().then(|| m.rdev());
    let here = file.and_then(|file| file.metadata()).ok().and_then(device);
    here.is_some() && here == std::fs::metadata("/dev/null").ok().and_then(device)
}

/// An input that is over when it has ended once. Without this, a terminal waits for more text
/// after the end that was typed, and gives it.
pub struct ToEnd<R> {
    input: R,
    ended: bool,
}
impl<R: BufRead> ToEnd<R> {
    pub fn new(input: R) -> Self {
        Self {
            input,
            ended: false,
        }
    }
}
impl<R: BufRead> BufRead for ToEnd<R> {
    #[inline]
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.ended {
            return Ok(&[]);
        }
        let ready = self.input.fill_buf()?;
        self.ended = ready.is_empty();
        Ok(ready)
    }
    #[inline]
    fn consume(&mut self, count: usize) {
        self.input.consume(count)
    }
}
impl<R: BufRead> Read for ToEnd<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.fill_buf()?.read(buf)?;
        self.consume(count);
        Ok(count)
    }
}

/// Add the text up to an end, and the end, to a line, as `BufRead::read_until` does. This is
/// quicker for short lines.
#[inline]
pub fn read_until(input: &mut impl BufRead, end: u8, line: &mut Vec<u8>) -> io::Result<usize> {
    let mut count = 0;
    loop {
        let ready = match input.fill_buf() {
            Ok(ready) => ready,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let found = bu_bytes::find_byte(ready, end);
        let used = found.map_or(ready.len(), |at| at + 1);
        line.extend_from_slice(&ready[..used]);
        input.consume(used);
        count += used;
        if found.is_some() || used == 0 {
            return Ok(count);
        }
    }
}

/// Add a line to what `line` kept, or a piece of it that is long enough, and return how many bytes
/// can be handled now: all at the end of a line or of the input, and otherwise those before the
/// last character, which may not be whole, and before the ones in `kept` that precede it.
/// Nothing is left where the result is 0.
pub fn read_piece(
    input: &mut impl BufRead,
    line: &mut Vec<u8>,
    kept: &[u8],
) -> io::Result<usize> {
    // A line can be longer than the memory, or have no end.
    let mut wanted = PIECE;
    loop {
        let ready = match input.fill_buf() {
            Ok(ready) => ready,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let found = bu_bytes::find_byte(ready, b'\n');
        let used = found.map_or(ready.len(), |at| at + 1);
        line.extend_from_slice(&ready[..used]);
        input.consume(used);
        if found.is_some() || used == 0 {
            return Ok(line.len());
        }
        if line.len() >= wanted {
            let held = |b: &u8| *b & 0xc0 != 0x80;
            let last = line.iter().rposition(held).unwrap_or(line.len());
            let end = line[..last].iter().rposition(|b| !kept.contains(b));
            if let Some(end) = end {
                return Ok(end + 1);
            }
            wanted = line.len() * 2;
        }
    }
}

/// Give all of an input to `each`, piece by piece, and return its length. `buffer` is the room for
/// a piece, and may serve one file after another. For a program that only looks at its input,
/// this takes fewer calls and copies than [`input`].
pub fn pieces(
    path: impl AsRef<std::path::Path>,
    buffer: &mut [u8],
    mut each: impl FnMut(&[u8]),
) -> io::Result<u64> {
    let path = path.as_ref();
    let mut input: Box<dyn Read> = if path.as_os_str() == "-" {
        Box::new(stdin()?)
    } else {
        Box::new(std::fs::File::open(path)?)
    };
    let mut count = 0;
    loop {
        match input.read(buffer) {
            Ok(0) => return Ok(count),
            Ok(n) => {
                each(&buffer[..n]);
                count += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}
/// A good size for the buffer of [`pieces`]: few calls, and still in the caches near the processor.
pub const PIECE: usize = 1 << 16;

/// Write padding without the format machinery's 16-bit width limit.
pub fn pad(out: &mut impl Write, byte: u8, mut count: usize) -> io::Result<()> {
    if count <= 8 {
        return out.write_all(&[byte; 8][..count]);
    }
    let block = [byte; 256];
    while count != 0 {
        let n = count.min(block.len());
        out.write_all(&block[..n])?;
        count -= n;
    }
    Ok(())
}

pub fn buffered<W: Write>(
    sink: W,
    f: impl FnOnce(&mut BufWriter<W>) -> io::Result<()>,
) -> io::Result<()> {
    let mut output = BufWriter::new(sink);
    // Keep completed rows on input errors and preserve the original error.
    let result = f(&mut output).and(output.flush());
    // Never let Drop issue another write after a failed flush.
    let _ = output.into_parts();
    result
}

/// StdinLock is already buffered. Flush prompts before blocking on a tty.
pub fn copy_stdin(out: &mut impl Write) -> io::Result<()> {
    let mut input = stdin()?;
    let interactive = bu_sys::isatty(io::stdin().as_fd());
    let mut buf = [0; 8192];
    loop {
        if interactive {
            out.flush()?
        }
        match input.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => out.write_all(&buf[..n])?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
}

#[test]
fn pieces_are_the_whole_file() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/lib.rs");
    let whole = std::fs::read(path).unwrap();
    for size in [1, 7, whole.len(), whole.len() + 1] {
        let (mut seen, mut most) = (Vec::new(), 0);
        let count = pieces(path, &mut vec![0; size], |piece| {
            seen.extend_from_slice(piece);
            most = most.max(piece.len());
        });
        assert_eq!(count.unwrap(), whole.len() as u64);
        assert!(seen == whole && most <= size);
    }
    assert!(pieces("/nowhere/at/all", &mut [0; 9], |_| ()).is_err());
}

#[test]
fn byte_operand_opens_the_named_file() {
    use std::os::unix::ffi::OsStrExt;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let mut name = bu_bytes::ByteString::from(path.as_os_str());
    let mut data = Vec::new();
    input(&name).unwrap().read_to_end(&mut data).unwrap();
    assert_eq!(data, include_bytes!("../Cargo.toml"));
    name.extend_from_slice(b"\xff");
    assert!(input(&name).is_err());
    assert_eq!(name.as_os_str().as_bytes().last(), Some(&0xff));
}

#[test]
fn an_input_ends_once() {
    /// What is typed at a terminal: some text, the end, and more.
    struct Typed(Vec<&'static [u8]>);
    impl Read for Typed {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.pop().unwrap_or_default().read(buf)
        }
    }
    let typed = Typed(vec![b"more\n", b"", b"abc"]);
    let mut input = ToEnd::new(io::BufReader::new(typed));
    let mut line = Vec::new();
    assert_eq!(read_until(&mut input, b'\n', &mut line).unwrap(), 3);
    assert_eq!(read_until(&mut input, b'\n', &mut line).unwrap(), 0);
    assert_eq!(line, b"abc");
}
