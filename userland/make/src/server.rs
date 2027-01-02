//! The jobserver: a fifo or a pipe with one byte for each job that may run besides the first one
//! of each make. Whoever takes a byte puts it back when its job is done.
use bu_messages::{tr, Message};
use crate::text::seen;
use crate::tree::{remove, Maker};
use bu_sys::{
    events::{Interest, Poller},
    shell, SignalSet,
};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

/// O_NONBLOCK of open(2).
const NONBLOCK: i32 = if cfg!(any(target_os = "macos", target_os = "freebsd")) { 0x4 } else { 0o4000 };

pub struct Server {
    reader: File,
    writer: File,
    /// Whether a read comes back at once where there is no byte.
    at_once: bool,
    /// The numbers that programs below know the pipe by. A fifo has none.
    numbers: Option<[i32; 2]>,
    /// The fifo, if this make has made it.
    own: Option<PathBuf>,
    /// Whether the make above has made it.
    joined: bool,
    /// The fifo that could not be made, where a pipe took its place.
    pub refused: Option<(PathBuf, io::Error)>,
    pub auth: Vec<u8>,
    poller: Poller,
}

impl Server {
    /// Make one with so many bytes.
    pub fn new(tokens: usize, pipe: bool) -> io::Result<Self> {
        let mut refused = None;
        if !pipe {
            let mut path = crate::out::directory().to_owned();
            path.push(format!("/GMfifo{}", std::process::id()));
            let path = PathBuf::from(path);
            // Nobody else can have this name there: a new one is made, or none.
            match bu_sys::make_node(&path, bu_sys::S_IFIFO | 0o600, 0) {
                Ok(()) => {
                    let opened = Self::open_fifo(&path);
                    if opened.is_err() {
                        let _ = remove(path.as_os_str().as_bytes(), Maker::Make);
                    }
                    let mut server = opened?;
                    server.own = Some(path);
                    server.fill(tokens)?;
                    return Ok(server);
                }
                Err(error) => refused = Some((path, error)),
            }
        }
        let (reader, writer) = io::pipe()?;
        let mut server = Self::with_pipe(OwnedFd::from(reader).into(), OwnedFd::from(writer).into())?;
        server.refused = refused;
        server.fill(tokens)?;
        Ok(server)
    }

    fn fill(&mut self, tokens: usize) -> io::Result<()> {
        let bytes = vec![b'+'; tokens.min(4096)];
        self.writer.write_all(&bytes)
    }

    fn open_fifo(path: &Path) -> io::Result<Self> {
        // For both ways, so that this does not wait for another program.
        let reader = OpenOptions::new().read(true).write(true).custom_flags(NONBLOCK).open(path)?;
        let writer = OpenOptions::new().read(true).write(true).open(path)?;
        let auth = [b"fifo:", path.as_os_str().as_bytes()].concat();
        let mut poller = Poller::new()?;
        poller.add(reader.as_fd(), 0, Interest::Read)?;
        Ok(Self { reader, writer, at_once: true, numbers: None, own: None, joined: false, refused: None, auth, poller })
    }

    fn with_pipe(reader: File, writer: File) -> io::Result<Self> {
        let numbers = [reader.as_raw_fd(), writer.as_raw_fd()];
        let auth = format!("{},{}", numbers[0], numbers[1]).into_bytes();
        Self::on_pipe(reader, writer, numbers, auth)
    }

    fn on_pipe(reader: File, writer: File, numbers: [i32; 2], auth: Vec<u8>) -> io::Result<Self> {
        // The other makes share this pipe, and one that does not wait would surprise them. Linux
        // gives this process an end of its own.
        let own = OpenOptions::new().read(true).custom_flags(NONBLOCK).open(format!("/proc/self/fd/{}", numbers[0]));
        let mut poller = Poller::new()?;
        // Where the pipe was made here, the numbers stay open as long as the server.
        let (reader, at_once) = match own {
            Ok(own) => {
                std::mem::forget(reader);
                (own, true)
            }
            Err(_) => (reader, false),
        };
        poller.add(reader.as_fd(), 0, Interest::Read)?;
        Ok(Self { reader, writer, at_once, numbers: Some(numbers), own: None, joined: false, refused: None, auth, poller })
    }

    /// Use the one that the make above names. An error with a text is worth a message.
    pub fn join(auth: &[u8]) -> Result<Self, Option<Message>> {
        let shown = String::from_utf8_lossy(auth).into_owned();
        if let Some(path) = auth.strip_prefix(b"fifo:") {
            let path = Path::new(OsStr::from_bytes(path));
            let mut server = Self::open_fifo(path)
                .map_err(|error| Some(tr!("cannot open jobserver %s: %s", seen(path.as_os_str().as_bytes()), crate::functions::reason_of(&error))))?;
            server.auth = auth.to_vec();
            server.joined = true;
            return Ok(server);
        }
        let numbers: Option<Vec<i32>> = shown.split(',').map(|number| number.parse().ok()).collect();
        let Some([reader, writer]) = numbers.as_deref().and_then(|numbers| <[i32; 2]>::try_from(numbers).ok()) else {
            return Err(Some(tr!("invalid --jobserver-auth string '%s'", seen(shown))));
        };
        // They are closed if the recipe above did not say that this is a make.
        if reader < 0 || writer < 0 || shell::access(reader).is_err() || shell::access(writer).is_err() {
            return Err(None);
        }
        let open = |number| shell::duplicate_number(number).map(File::from);
        let (Ok(own_reader), Ok(own_writer)) = (open(reader), open(writer)) else { return Err(None) };
        let mut server = Self::on_pipe(own_reader, own_writer, [reader, writer], auth.to_vec()).map_err(|_| None)?;
        server.joined = true;
        Ok(server)
    }

    /// This process begins again: it keeps the pipe of the make above, and leaves its own one.
    pub fn pass_on(self) {
        self.share(self.joined);
    }

    /// Let the next program use the pipe, or keep it from it.
    pub fn share(&self, shared: bool) {
        for number in self.numbers.into_iter().flatten() {
            let _ = bu_sys::launch::inherit(number, !shared);
        }
    }

    /// Take a byte if there is one now.
    pub fn take(&mut self) -> io::Result<Option<u8>> {
        if !self.at_once && !bu_sys::terminal::poll_inputs(&[self.reader.as_fd()], 0)?.first().copied().unwrap_or(false) {
            return Ok(None);
        }
        let mut byte = [0];
        match self.reader.read(&mut byte) {
            Ok(1) => Ok(Some(byte[0])),
            Ok(_) => Err(io::ErrorKind::UnexpectedEof.into()),
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Put a byte back.
    pub fn give(&mut self, token: u8) {
        let _ = self.writer.write_all(&[token]);
    }

    /// Wait for a byte or one of these signals, which the caller has blocked.
    pub fn wait(&mut self, signals: SignalSet, most: Option<std::time::Duration>) {
        let mut events = Vec::new();
        let _ = self.poller.wait(&mut events, most, signals);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(path) = &self.own {
            let _ = remove(path.as_os_str().as_bytes(), Maker::Make);
        }
    }
}
