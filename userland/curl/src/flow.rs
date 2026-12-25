//! Standard input, a pipe, or a device as the body of an upload. Its bytes go
//! out as they come, and only a file has them a second time.
use super::{
    message, trace,
    transfer::{held, UNREAD},
    Error, Result,
};
use bu_sys::accounts::session::{wait_ready, Ready};
use std::{
    fmt,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    os::fd::{AsFd, BorrowedFd},
    sync::{Arc, Mutex},
    time::Duration,
};

/// The most bytes to read at once.
const MOST: usize = 1 << 16;
/// The source has to start again, and cannot.
const SPENT: Error = (65, "seek callback returned error 2");

/// The source, and the shape in which its bytes go out. Every request of a
/// transfer, and every try, has the same state.
#[derive(Clone)]
pub(crate) struct Flow {
    file: Arc<File>,
    /// Where a file was when the transfer began, which can go back there.
    start: Option<u64>,
    /// How many bytes -C leaves out.
    skip: u64,
    /// Whether each end of a line goes out as CR LF.
    text: bool,
    state: Arc<Mutex<State>>,
}
#[derive(Default)]
struct State {
    /// How many bytes were left out, once a request began.
    begun: Option<u64>,
    /// How many bytes went out.
    at: u64,
    /// The end is reached.
    over: bool,
    /// The last byte that came, for `text`.
    last: u8,
    /// What did not fit, as `text` makes the bytes more.
    rest: Vec<u8>,
    /// All of it, for a request that has to name its length.
    whole: Option<Vec<u8>>,
}

impl Flow {
    pub(crate) fn new(mut file: File) -> Self {
        // A pipe has no place, and that of a device means nothing.
        let sized = file.metadata().is_ok_and(|meta| meta.is_file());
        let start = file.stream_position().ok().filter(|_| sized);
        Self {
            file: file.into(),
            start,
            skip: 0,
            text: false,
            state: Arc::default(),
        }
    }
    /// The same source without its first bytes.
    pub(crate) fn after(&self, count: u64) -> Self {
        Self {
            skip: self.skip + count,
            ..self.clone()
        }
    }
    /// The same source as text.
    pub(crate) fn text(&self) -> Self {
        Self {
            text: true,
            ..self.clone()
        }
    }
    /// Get ready for a request that begins with the first byte.
    pub(crate) fn begin(&self) -> Result<()> {
        let mut state = held(&self.state);
        if state.whole.is_some() || state.begun == Some(self.skip) && state.at == 0 {
            return Ok(());
        }
        let mut file = &*self.file;
        if state.begun.is_some() {
            let back = self.start.map(|start| file.seek(SeekFrom::Start(start)));
            if !matches!(back, Some(Ok(_))) {
                trace::info(SPENT.1);
                trace::info("rewind of client reader 'cr-in' failed: 65");
                return Err(SPENT);
            }
        }
        *state = State {
            begun: Some(self.skip),
            ..State::default()
        };
        let skipped = io::copy(&mut file.take(self.skip), &mut io::sink());
        let skipped = skipped.map_err(|_| UNREAD)?;
        if skipped < self.skip {
            let text = format!("Could only read {skipped} bytes from the input");
            trace::info(&text);
            trace::info(&format!("Unable to resume from offset {}", self.skip));
            return Err(message(26, text));
        }
        Ok(())
    }
    /// Whether some of it went out, and it cannot start again.
    pub(crate) fn spent(&self) -> bool {
        let state = held(&self.state);
        state.at > 0 && self.start.is_none() && state.whole.is_none()
    }
    /// Whether a read finds something, or the end, without a wait.
    pub(crate) fn ready(&self) -> bool {
        let state = held(&self.state);
        if state.over || state.whole.is_some() || !state.rest.is_empty() {
            return true;
        }
        let mut look = [Ready::new(self.file.as_fd(), true, false)];
        // What cannot be waited for has its bytes at once.
        !matches!(wait_ready(&mut look, Some(Duration::ZERO)), Ok(0))
    }
    /// What to wait for until `ready`.
    pub(crate) fn fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
    /// The next bytes, for which this waits. `at` is how many there were.
    pub(crate) fn read(&self, at: u64, room: &mut [u8]) -> io::Result<usize> {
        if at == 0 {
            self.begin().map_err(|own| io::Error::other(Broken(own)))?;
        }
        let mut state = held(&self.state);
        if let Some(whole) = &state.whole {
            return whole.get(at as usize..).unwrap_or_default().read(room);
        }
        if at != state.at {
            return Err(io::Error::other(Broken(SPENT)));
        }
        let got = self.next(&mut state, room);
        state.at += got as u64;
        Ok(got)
    }
    fn next(&self, state: &mut State, room: &mut [u8]) -> usize {
        if state.rest.is_empty() && !state.over && !room.is_empty() {
            let most = room.len().min(MOST);
            let mut file = &*self.file;
            let got = loop {
                match file.read(&mut room[..most]) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        let _ = wait_ready(&mut [Ready::new(file.as_fd(), true, false)], None);
                    }
                    // As in the original, a source that fails has ended.
                    Err(_) => break 0,
                    Ok(got) => break got,
                }
            };
            state.over = got == 0;
            if !self.text || got == 0 {
                return got;
            }
            state.rest = lines(&room[..got], &mut state.last);
        }
        let count = state.rest.len().min(room.len());
        room[..count].copy_from_slice(&state.rest[..count]);
        state.rest.drain(..count);
        count
    }
    /// Read all of it, and keep it for every request.
    pub(crate) fn whole(&self) -> Result<Vec<u8>> {
        self.begin()?;
        let mut state = held(&self.state);
        if let Some(whole) = &state.whole {
            return Ok(whole.clone());
        }
        let (mut all, mut room) = (Vec::new(), vec![0; MOST]);
        loop {
            match self.next(&mut state, &mut room) {
                0 => break,
                got => all.extend(&room[..got]),
            }
        }
        state.whole = Some(all.clone());
        Ok(all)
    }
}
/// Every end of a line as CR LF. `last` is the byte before these.
pub(crate) fn lines(text: &[u8], last: &mut u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + text.len() / 16);
    for &byte in text {
        if byte == b'\n' && *last != b'\r' {
            out.push(b'\r');
        }
        out.push(byte);
        *last = byte;
    }
    out
}

/// The source ends the transfer.
#[derive(Debug)]
struct Broken(Error);
impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0 .1)
    }
}
impl std::error::Error for Broken {}
/// The error of a transfer whose source has to start again, or is too short.
pub(crate) fn broken(error: &io::Error) -> Option<Error> {
    Some(error.get_ref()?.downcast_ref::<Broken>()?.0)
}

#[test]
fn a_file_starts_again_and_a_pipe_does_not() {
    use std::io::Write;
    let read = |flow: &Flow, at| {
        let mut room = [0; 4];
        let got = flow.read(at, &mut room);
        got.map(|got| room[..got].to_vec())
            .map_err(|error| broken(&error).map(|error| error.0))
    };
    let path = std::env::temp_dir().join(format!("curl-flow-{}", std::process::id()));
    std::fs::write(&path, "head\na\r\nb\nc").unwrap();
    let mut file = File::open(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    // Someone read the first line before.
    file.read_exact(&mut [0; 5]).unwrap();
    let flow = Flow::new(file);
    for _ in 0..2 {
        flow.begin().unwrap();
        assert_eq!(read(&flow, 0), Ok(b"a\r\nb".to_vec()));
        assert_eq!(read(&flow, 4), Ok(b"\nc".to_vec()));
        assert_eq!(read(&flow, 6), Ok(Vec::new()));
    }
    assert!(!flow.spent());
    let later = flow.after(3).text();
    assert_eq!(read(&later, 0), Ok(b"b\r\nc".to_vec()));
    assert_eq!(later.after(9).begin().map_err(|error| error.0), Err(26));

    let (out, mut input) = io::pipe().unwrap();
    let flow = Flow::new(std::os::fd::OwnedFd::from(out).into());
    assert!(!flow.ready());
    input.write_all(b"abc").unwrap();
    assert!(flow.ready());
    flow.begin().unwrap();
    // Nothing is lost before the first byte goes out.
    flow.begin().unwrap();
    assert_eq!(read(&flow, 0), Ok(b"abc".to_vec()));
    assert!(flow.spent());
    assert_eq!(flow.begin().map_err(|error| error.0), Err(65));
    assert_eq!(read(&flow, 0), Err(Some(65)));
    drop(input);
    assert!(flow.ready());
    assert_eq!(read(&flow, 3), Ok(Vec::new()));
}
