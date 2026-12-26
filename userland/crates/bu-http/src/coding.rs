//! The codings of a body: those of its content (RFC 9110 section 8.4), and those
//! of the transfer (RFC 9112 section 7). A sender can apply several, and the last
//! one that it names is undone first.
use std::{
    cell::{Cell, RefCell},
    fmt,
    io::{self, BufRead, BufWriter, Read, Write},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{sync_channel, Receiver, SyncSender},
    },
    thread::{self, Builder},
};

/// Why the codings of a reply cannot be undone.
#[derive(Debug, PartialEq, Eq)]
pub enum Undecoded {
    /// A coding that nothing here undoes.
    Unknown,
    /// More codings than anyone needs, each of which costs memory.
    Many,
    /// A transfer coding that the request did not ask for.
    Unsolicited(String),
    /// A transfer coding that comes after the chunks, when none was asked for.
    After(String),
    /// The same, when one was asked for.
    NotLast,
    /// The data are not what the coding says.
    Broken,
    /// The same for gzip and deflate, with the reason.
    Deflate(&'static str),
    /// The data end before the coding does, though the whole body is here.
    Cut,
    /// There is more after the end of the coding.
    More,
}
impl fmt::Display for Undecoded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str(
                "Unrecognized content encoding type. \
                 libcurl understands deflate, gzip, br, zstd content encodings.",
            ),
            Self::Many => f.write_str("Reject response due to more than 5 content encodings"),
            Self::Unsolicited(name) => write!(f, "Unsolicited Transfer-Encoding ({name}) found"),
            Self::After(name) => write!(f, "A Transfer-Encoding ({name}) was listed after chunked"),
            Self::NotLast => {
                f.write_str("Reject response due to 'chunked' not being the last Transfer-Encoding")
            }
            Self::Broken => f.write_str("Unrecognized or bad HTTP Content or Transfer-Encoding"),
            Self::Deflate(why) => write!(f, "Error while processing content unencoding: {why}"),
            Self::Cut => f.write_str("the compressed data of the response end too early"),
            Self::More => f.write_str("Failed writing received data to disk/application"),
        }
    }
}
impl std::error::Error for Undecoded {}
impl From<Undecoded> for io::Error {
    fn from(why: Undecoded) -> Self {
        Self::other(why)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Coding {
    /// The data as they are.
    Plain,
    Chunked,
    Gzip,
    Deflate,
    Brotli,
    Zstd,
    Unknown,
}
fn coding(name: &[u8]) -> Coding {
    match &name.to_ascii_lowercase()[..] {
        b"identity" | b"none" => Coding::Plain,
        b"chunked" => Coding::Chunked,
        b"gzip" | b"x-gzip" => Coding::Gzip,
        b"deflate" => Coding::Deflate,
        b"br" => Coding::Brotli,
        b"zstd" => Coding::Zstd,
        _ => Coding::Unknown,
    }
}
/// The names in the lines of a field that holds a list.
fn names<'a>(lines: impl Iterator<Item = &'a [u8]>) -> impl Iterator<Item = &'a [u8]> {
    let words = lines.flat_map(|line| line.split(|b| *b == b','));
    words
        .map(<[u8]>::trim_ascii)
        .filter(|name| !name.is_empty())
}

/// Whether the transfer codings of a reply frame its body in chunks. None is for a
/// reply without any. After one that is not chunked, the body lasts until the end
/// of the connection.
pub(crate) fn chunked<'a>(lines: impl Iterator<Item = &'a [u8]>) -> Option<bool> {
    let own = names(lines).map(coding);
    let last = own.filter(|own| *own != Coding::Plain).last()?;
    Some(last == Coding::Chunked)
}

/// The codings to undo, the first one first.
pub(crate) struct Codings {
    all: Vec<Coding>,
    /// How many of them are of the transfer.
    transfer: usize,
}
/// How many codings a reply can name, whatever they are.
const MOST: usize = 4;
impl Codings {
    /// `asked` tells whether the request asked for transfer codings.
    pub(crate) fn new<'a>(
        transfer: impl Iterator<Item = &'a [u8]>,
        content: impl Iterator<Item = &'a [u8]>,
        asked: bool,
    ) -> Result<Self, Undecoded> {
        let mut all = Vec::new();
        let mut chunks = false;
        for name in names(transfer) {
            match coding(name) {
                Coding::Chunked => {
                    chunks = true;
                    continue;
                }
                Coding::Plain => (),
                _ if chunks && asked => return Err(Undecoded::NotLast),
                _ if asked => (),
                _ => {
                    let name = String::from_utf8_lossy(name).into_owned();
                    return Err(match chunks {
                        true => Undecoded::After(name),
                        false => Undecoded::Unsolicited(name),
                    });
                }
            }
            all.insert(0, coding(name));
        }
        let content: Vec<_> = names(content).map(coding).collect();
        if all.len() + content.len() > MOST {
            return Err(Undecoded::Many);
        }
        all.retain(|own| *own != Coding::Plain);
        let transfer = all.len();
        all.extend(
            content
                .into_iter()
                .rev()
                .filter(|own| *own != Coding::Plain),
        );
        Ok(Self { all, transfer })
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    /// Undo the codings. The result is the length of the content without the
    /// transfer codings, if there were any.
    pub(crate) fn undo(
        &self,
        mut input: impl BufRead,
        mut out: impl Write,
    ) -> io::Result<Option<u64>> {
        // A reply to HEAD, and an empty one, has nothing to undo.
        if input.fill_buf()?.is_empty() {
            return Ok(None);
        }
        if self.all.contains(&Coding::Unknown) || self.all.contains(&Coding::Chunked) {
            return Err(Undecoded::Unknown.into());
        }
        let size = AtomicU64::new(0);
        let count = |at: usize| (at + 1 == self.transfer).then_some(&size);
        let [first, rest @ ..] = &self.all[..] else {
            io::copy(&mut input, &mut out)?;
            return Ok(None);
        };
        if rest.is_empty() {
            undo(*first, input, Tally(&mut out, count(0)))?;
        } else {
            thread::scope(|scope| {
                // The first decoder runs here, where the connection and the output
                // are, and the others beside it. This side alone writes what comes
                // out of the last one, so no more than a few parts wait.
                let (asks, asked) = sync_channel(1);
                let (next, mut take) = sync_channel(1);
                let mut ask = Some(asks.clone());
                let mut last = Some(asks);
                let mut stages = Vec::new();
                for (i, coding) in rest.iter().enumerate() {
                    let input = Pull {
                        take,
                        ask: ask.take(),
                        data: Vec::new(),
                        at: 0,
                    };
                    let (give, following) = sync_channel(1);
                    take = following;
                    let to = match last.take_if(|_| i + 1 == rest.len()) {
                        Some(asks) => To::Output(asks),
                        None => To::Decoder(give),
                    };
                    let out = Tally(BufWriter::with_capacity(1 << 16, to), count(i + 1));
                    let run = move || undo(*coding, input, out);
                    stages.push(Builder::new().spawn_scoped(scope, run)?);
                }
                drop(last);
                let stuck = Cell::new(false);
                let feed = Feed {
                    next,
                    asked: &asked,
                    out: &mut out,
                    stuck: &stuck,
                };
                let mut result = undo(*first, input, Tally(feed, count(0)));
                // What came before an error goes out too.
                for ask in asked {
                    if stuck.get() {
                        break;
                    }
                    if let Ask::Output(data) = ask {
                        if let Err(e) = out.write_all(&data) {
                            result = Err(e);
                            stuck.set(true);
                        }
                    }
                }
                for stage in stages {
                    let own = stage.join().unwrap_or_else(|_| Err(gone()));
                    // One that lost the next one failed because of it.
                    let open = result.as_ref().map_or_else(is_gone, |_| true);
                    if open && own.is_err() {
                        result = own;
                    }
                }
                result
            })?;
        }
        Ok((self.transfer > 0).then(|| size.load(Relaxed)))
    }
}

/// Undo one coding. An error of the input or the output comes back as it is, and
/// one of the data as `Undecoded`.
fn undo(coding: Coding, input: impl BufRead, out: impl Write) -> io::Result<()> {
    let failed = RefCell::new(None);
    let mut input = Watched(input, &failed);
    let mut out = Watched(out, &failed);
    let Some(&first) = input.fill_buf()?.first() else {
        return Ok(());
    };
    let whole = match coding {
        Coding::Brotli => bu_brotli::decode(&mut input, &mut out),
        Coding::Zstd => {
            bu_zstd::decode_with(&mut input, &mut out, &Default::default()).map(|_| true)
        }
        _ => {
            // Deflate is a zlib stream (RFC 9110 section 8.4.1.2), but some servers
            // send bare DEFLATE data. A zlib stream starts with method 8.
            let format = match first {
                _ if coding == Coding::Gzip => bu_flate::Format::Gzip,
                first if first & 15 == 8 => bu_flate::Format::Zlib,
                _ => bu_flate::Format::Raw,
            };
            let work = &mut Default::default();
            let stats = bu_flate::decode_live(&mut input, &mut out, format, work);
            stats.and_then(|stats| Ok(!stats.trailing && input.fill_buf()?.is_empty()))
        }
    };
    let whole = whole.and_then(|whole| out.flush().map(|()| whole));
    if let Some(error) = failed.take() {
        return Err(error);
    }
    match whole {
        Ok(true) => Ok(()),
        Ok(false) => Err(Undecoded::More.into()),
        Err(error) => Err(reason(coding, &error).into()),
    }
}
/// What was wrong with the data.
fn reason(coding: Coding, error: &io::Error) -> Undecoded {
    use bu_zstd::Fault::{Short, Truncated};
    let cut = matches!(bu_zstd::fault_of(error), Some(Short | Truncated));
    if cut || error.kind() == io::ErrorKind::UnexpectedEof {
        return Undecoded::Cut;
    }
    if !matches!(coding, Coding::Gzip | Coding::Deflate) {
        return Undecoded::Broken;
    }
    Undecoded::Deflate(match &error.to_string()[..] {
        "not in gzip format" => "incorrect header check",
        text if text.starts_with("unknown method ") => "unknown compression method",
        text if text.ends_with(" -- not supported") => "unknown header flags set",
        text if text.starts_with("header checksum ") => "header crc mismatch",
        "invalid compressed data--crc error" | "Adler-32 mismatch" => "incorrect data check",
        "invalid compressed data--length error" => "incorrect length check",
        _ => "invalid compressed data",
    })
}

/// A side of a decoder that keeps the error it gives. A decoder can turn that one
/// into its own.
struct Watched<'a, T>(T, &'a RefCell<Option<io::Error>>);
impl<T> Watched<'_, T> {
    fn keep(&self, error: io::Error) -> io::Error {
        let kind = error.kind();
        if kind != io::ErrorKind::Interrupted {
            self.1.borrow_mut().get_or_insert(error);
        }
        kind.into()
    }
}
impl<T: BufRead> Read for Watched<'_, T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.0.read(buf);
        read.map_err(|e| self.keep(e))
    }
}
impl<T: BufRead> BufRead for Watched<'_, T> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if let Err(e) = self.0.fill_buf() {
            return Err(self.keep(e));
        }
        self.0.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        self.0.consume(n);
    }
}
impl<T: Write> Write for Watched<'_, T> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let written = self.0.write(data);
        written.map_err(|e| self.keep(e))
    }
    fn flush(&mut self) -> io::Result<()> {
        let flushed = self.0.flush();
        flushed.map_err(|e| self.keep(e))
    }
}
/// Counts what goes through, where that is wanted.
struct Tally<'a, W>(W, Option<&'a AtomicU64>);
impl<W: Write> Write for Tally<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.0.write(data)?;
        if let Some(size) = self.1 {
            size.fetch_add(n as u64, Relaxed);
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// The error of a decoder whose next one ended.
#[derive(Debug)]
struct Gone;
impl fmt::Display for Gone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the next decoder ended")
    }
}
impl std::error::Error for Gone {}
fn gone() -> io::Error {
    io::Error::other(Gone)
}
fn is_gone(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<Gone>())
}

/// What the decoders beside the first one ask of its thread.
enum Ask {
    /// The second decoder waits for data.
    Input,
    /// The last decoder has data for the output.
    Output(Vec<u8>),
}
/// The input of a decoder: what the one before it gives.
struct Pull {
    take: Receiver<Vec<u8>>,
    ask: Option<SyncSender<Ask>>,
    data: Vec<u8>,
    at: usize,
}
impl Read for Pull {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.fill_buf()?.read(buf)?;
        self.consume(n);
        Ok(n)
    }
}
impl BufRead for Pull {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.at == self.data.len() {
            if let Some(ask) = &self.ask {
                ask.send(Ask::Input).map_err(|_| gone())?;
            }
            // The end of the sender is the end of the data.
            self.data = self.take.recv().unwrap_or_default();
            self.at = 0;
        }
        Ok(&self.data[self.at..])
    }
    fn consume(&mut self, n: usize) {
        self.at += n;
    }
}
/// The output of a decoder beside the first one.
enum To {
    Decoder(SyncSender<Vec<u8>>),
    Output(SyncSender<Ask>),
}
impl Write for To {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let sent = match self {
            Self::Decoder(next) => next.send(data.to_vec()).is_ok(),
            Self::Output(asks) => asks.send(Ask::Output(data.to_vec())).is_ok(),
        };
        sent.then_some(data.len()).ok_or_else(gone)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
/// The output of the first decoder, which serves the others until one takes it.
struct Feed<'a, W> {
    next: SyncSender<Vec<u8>>,
    asked: &'a Receiver<Ask>,
    out: &'a mut W,
    stuck: &'a Cell<bool>,
}
impl<W: Write> Write for Feed<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        loop {
            match self.asked.recv().map_err(|_| gone())? {
                Ask::Input => {
                    self.next.send(data.to_vec()).map_err(|_| gone())?;
                    return Ok(data.len());
                }
                Ask::Output(part) => {
                    let written = self.out.write_all(&part);
                    written.inspect_err(|_| self.stuck.set(true))?;
                }
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
