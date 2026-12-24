//! Find and read logs, those of the original too.
use crate::{Entry, Info, Stream};
use bu_flate::{Format, Work};
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::{
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc,
    },
    time::Duration,
};

/// How often a log that is still being written is looked at.
const TICK: Duration = Duration::from_millis(100);
/// More than the arguments and the environments of a command can have.
const HEAD: u64 = 1 << 26;
/// How a file of gzip(1) starts: RFC 1952.
const GZIP: [u8; 2] = [31, 139];
/// No line of `timing` is longer.
const LINE: usize = 4096;

/// The logs below a directory, in the order of their names: the path of each,
/// and the ID that it has in records. A link is not followed.
pub fn sessions(root: &Path) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut out = Vec::new();
    let mut open = vec![PathBuf::new()];
    while let Some(dir) = open.pop() {
        let entries = match fs::read_dir(root.join(&dir)) {
            // Another user's log, or one that is gone.
            Err(_) if dir.as_os_str() != "" => continue,
            entries => entries?,
        };
        let (mut log, mut below) = (false, Vec::new());
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if entry.file_type()?.is_dir() {
                below.push(dir.join(name));
            } else {
                log |= name == "log" || name == "log.json";
            }
        }
        if log && dir.as_os_str() != "" {
            out.push((root.join(&dir), id(&dir)));
            continue;
        }
        below.sort();
        open.extend(below.into_iter().rev());
    }
    Ok(out)
}
/// `00/00/01` is written 000001, and any other path as it is.
fn id(path: &Path) -> Vec<u8> {
    let text = path.as_os_str().as_bytes();
    let parts: Vec<_> = text.split(|&b| b == b'/').collect();
    let digits = |part: &&[u8]| part.len() == 2 && part.iter().all(|b| digit(*b));
    if parts.len() == 3 && parts.iter().all(digits) {
        return parts.concat();
    }
    text.to_vec()
}
fn digit(b: u8) -> bool {
    b.is_ascii_digit() || b.is_ascii_uppercase()
}
/// The directory of a log that a user named by its ID or its path.
pub fn directory(root: &Path, named: &[u8]) -> PathBuf {
    if named.len() == 6 && named.iter().all(|b| digit(*b)) {
        let parts = [&named[..2], &named[2..4], &named[4..]].join(&b'/');
        return root.join(Path::new(std::ffi::OsStr::from_bytes(&parts)));
    }
    root.join(Path::new(std::ffi::OsStr::from_bytes(named)))
}

impl Info {
    /// What the files of a log say about it. `log.json` goes first, since `log`
    /// has the command without the ends of its words.
    pub fn read(dir: &Path) -> Result<Self, String> {
        let text = |name: &str| {
            let mut text = Vec::new();
            let file = File::open(dir.join(name))?;
            file.take(HEAD).read_to_end(&mut text).map(|_| text)
        };
        let named = |why: String| format!("{}/{why}", dir.display());
        let failed = |name, e| named(format!("{name}: {}", bu_diag::file_error(&e)));
        match text("log.json") {
            Ok(text) => Self::from_json(&text).map_err(named),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let text = text("log").map_err(|e| failed("log", e))?;
                Self::from_plain(&text).ok_or_else(|| named("log: invalid log file".into()))
            }
            Err(e) => Err(failed("log.json", e)),
        }
    }
}

/// One log, read from the start. All of its files are open from then on, so a new
/// log in the same place does not get into this one.
pub struct Reader {
    /// Whether the files are compressed, once that is known.
    packed: Option<bool>,
    timing: Source,
    streams: [Option<Source>; 5],
}
impl Reader {
    /// `live` is for a log that is still being written: its end is the end of
    /// the command. A stream without a file is empty.
    pub fn open(dir: &Path, live: bool) -> io::Result<Self> {
        let timing = Arc::new(File::open(dir.join("timing"))?);
        let source = |file| Source::new(file, live.then(|| timing.clone()));
        let mut streams = [const { None }; 5];
        for stream in Stream::ALL {
            streams[stream as usize] = match File::open(dir.join(stream.name())) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                opened => Some(source(Arc::new(opened?))),
            };
        }
        let mut timing = source(timing.clone());
        timing.start(None)?;
        Ok(Self {
            packed: None,
            timing,
            streams,
        })
    }
    /// Whether the files of the log are compressed. All of them are, or none, and
    /// `timing` tells: its text starts with a digit. The bytes of a stream do not,
    /// since the command can have written a compressed file.
    fn packed(&mut self) -> io::Result<bool> {
        if let Some(packed) = self.packed {
            return Ok(packed);
        }
        let mut first = [0];
        self.timing.file.read_exact_at(&mut first, 0)?;
        Ok(*self.packed.insert(first[0] == GZIP[0]))
    }
    /// The next event. The error is a line that is not right, or what went wrong
    /// in reading it.
    pub fn next(&mut self) -> Result<Option<Entry>, String> {
        let line = self.timing.line().map_err(|e| bu_diag::file_error(&e))?;
        let Some(line) = line else {
            return Ok(None);
        };
        Entry::parse(&line).map(Some).ok_or_else(|| {
            let line = String::from_utf8_lossy(&line);
            format!("invalid timing file line: {line}")
        })
    }
    /// So many bytes of a stream, or what is left of it. The next event may need
    /// those behind them, so they are taken from a stream that nobody shows too.
    pub fn take(
        &mut self,
        stream: Stream,
        mut count: usize,
        mut show: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let packed = self.packed()?;
        let Some(source) = &mut self.streams[stream as usize] else {
            return Ok(());
        };
        if count > 0 && source.feed.is_none() {
            source.start(Some(packed))?;
        }
        while count > 0 {
            let bytes = source.fill()?;
            if bytes.is_empty() {
                break;
            }
            let part = count.min(bytes.len());
            show(&bytes[..part])?;
            source.at += part;
            count -= part;
        }
        Ok(())
    }
}

/// A file of a log, compressed or not. A thread reads it.
struct Source {
    file: Arc<File>,
    /// The `timing` that says when a log is complete.
    live: Option<Arc<File>>,
    complete: bool,
    /// Whether the log is compressed, if the file itself does not say so.
    packed: Option<bool>,
    /// What the thread reads, once there is one.
    feed: Option<Receiver<io::Result<Vec<u8>>>>,
    /// How much has come out of it.
    used: u64,
    chunk: Vec<u8>,
    at: usize,
}
impl Source {
    fn new(file: Arc<File>, live: Option<Arc<File>>) -> Self {
        Self {
            feed: None,
            packed: None,
            file,
            complete: live.as_deref().is_none_or(complete),
            live,
            used: 0,
            chunk: Vec::new(),
            at: 0,
        }
    }
    /// Read it, without what has come out of it already.
    fn start(&mut self, packed: Option<bool>) -> io::Result<()> {
        self.packed = packed;
        let file = FromStart {
            file: self.file.clone(),
            at: 0,
        };
        self.feed = Some(start(file, packed, self.used)?);
        Ok(())
    }
    /// What comes next, which is empty at the end.
    fn fill(&mut self) -> io::Result<&[u8]> {
        while self.at == self.chunk.len() {
            let Some(feed) = &self.feed else {
                break;
            };
            let end = match feed.recv() {
                Ok(Ok(chunk)) => {
                    self.used += chunk.len() as u64;
                    (self.chunk, self.at) = (chunk, 0);
                    continue;
                }
                // It is cut where the writer has not come further.
                Ok(Err(e)) if e.kind() == io::ErrorKind::UnexpectedEof => true,
                Ok(Err(e)) => return Err(e),
                Err(_) => true,
            };
            let Some(timing) = self.live.as_deref().filter(|_| end && !self.complete) else {
                break;
            };
            // What the writer adds now is there for the next pass.
            self.complete = complete(timing);
            if !self.complete {
                std::thread::sleep(TICK);
            }
            self.start(self.packed)?;
        }
        Ok(&self.chunk[self.at..])
    }
    /// The next line, without its line break.
    fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut line = Vec::new();
        loop {
            let bytes = self.fill()?;
            if bytes.is_empty() {
                return Ok(Some(line).filter(|line| !line.is_empty()));
            }
            let end = bytes.iter().position(|&b| b == b'\n');
            let count = end.unwrap_or(bytes.len());
            line.extend(&bytes[..count]);
            self.at += count + usize::from(end.is_some());
            if end.is_some() || line.len() > LINE {
                line.truncate(LINE);
                return Ok(Some(line));
            }
        }
    }
}
/// The writer takes the write bits away at the end.
fn complete(timing: &File) -> bool {
    timing.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o222 == 0)
}

/// A file from its start, whatever was read of it before.
struct FromStart {
    file: Arc<File>,
    at: u64,
}
impl Read for FromStart {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read_at(bytes, self.at)?;
        self.at += count as u64;
        Ok(count)
    }
}
/// Read a file in another thread, without the bytes that are known already.
fn start(
    file: FromStart,
    packed: Option<bool>,
    skip: u64,
) -> io::Result<Receiver<io::Result<Vec<u8>>>> {
    let (sender, feed) = sync_channel(4);
    std::thread::Builder::new().spawn(move || {
        let mut out = Feed { sender, skip };
        if let Err(e) = unpack(file, packed, &mut out) {
            let _ = out.sender.send(Err(e));
        }
    })?;
    Ok(feed)
}
fn unpack(file: FromStart, packed: Option<bool>, out: &mut Feed) -> io::Result<()> {
    let mut input = BufReader::with_capacity(1 << 16, file);
    if packed != Some(false) && input.fill_buf()?.starts_with(&GZIP) {
        bu_flate::decode(&mut input, out, Format::Gzip, &mut Work::default()).map(drop)
    } else {
        io::copy(&mut input, out).map(drop)
    }
}
struct Feed {
    sender: SyncSender<io::Result<Vec<u8>>>,
    skip: u64,
}
impl Write for Feed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let known = self.skip.min(bytes.len() as u64) as usize;
        self.skip -= known as u64;
        if known < bytes.len() {
            let sent = self.sender.send(Ok(bytes[known..].to_vec()));
            sent.map_err(|_| io::ErrorKind::BrokenPipe)?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn names_of_logs() {
    let root = Path::new("/r");
    for (name, path) in [("0000A1", "/r/00/00/A1"), ("0000a1", "/r/0000a1"), ("/x/y", "/x/y")] {
        assert_eq!(directory(root, name.as_bytes()), Path::new(path));
    }
    assert_eq!(id(Path::new("00/00/A1")), b"0000A1");
    assert_eq!(id(Path::new("al/00/00/A1")), b"al/00/00/A1");
}
