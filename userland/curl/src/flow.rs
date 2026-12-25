//! Standard input, a pipe, or a device as the body of an upload. Its bytes go
//! out as they come, and only a file has them a second time.
use super::{
    body::{self, Place, Saved},
    message, trace,
    transfer::{held, TIME, UNREAD},
    Error, Result,
};
use bu_sys::accounts::session::{wait_ready, Ready};
use std::{
    fmt,
    fs::{File, Metadata},
    io::{self, Read, Seek, SeekFrom},
    os::fd::{AsFd, BorrowedFd},
    path::Path,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

/// The most bytes to read at once.
const MOST: usize = 1 << 16;
/// The source has to start again, and cannot.
const SPENT: Error = (65, "seek callback returned error 2");

/// The source, and the shape in which its bytes go out. Every request of a
/// transfer, and every try, has the same source.
#[derive(Clone)]
pub(crate) struct Flow {
    source: Arc<Source>,
    /// How many bytes -C leaves out.
    skip: u64,
    /// Whether those count as they go out, and not as the source has them.
    sent: bool,
    /// Whether each end of a line goes out as CR LF.
    text: bool,
}
struct Source {
    file: File,
    /// Which file it is. A pipe is none, and cannot go back.
    place: Option<Place>,
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    /// When the transfer has to be over.
    end: Option<Instant>,
    /// Where the file is when the first request begins, and goes back to. What
    /// was read before, such as a password, belongs to someone else.
    start: u64,
    /// What the file has from its start on, once an output takes its place, and how much of that
    /// is read.
    saved: Option<(Saved, u64)>,
    /// Some of it was read, so the source is not at its start.
    touched: bool,
    /// How many bytes were left out, and whether they count as they go out, as
    /// long as none came after them.
    begun: Option<(u64, bool)>,
    /// How many bytes went out.
    at: u64,
    /// The end is reached.
    over: bool,
    /// The last byte that came, for `text`.
    last: u8,
    /// What did not fit, as `text` makes the bytes more.
    rest: Vec<u8>,
    /// All of it, for a request that has to name its length or its digest.
    whole: Option<Vec<u8>>,
}

/// The sources that are files, for `save`.
static FILES: Mutex<Vec<Weak<Source>>> = Mutex::new(Vec::new());
/// Keep the bytes of a file that is about to lose them, or to get more, if some request still
/// sends them.
pub(crate) fn save(path: &Path, file: &Metadata) -> io::Result<()> {
    let mut all = held(&FILES);
    all.retain(|own| own.strong_count() > 0);
    for own in all.iter().filter_map(Weak::upgrade) {
        let mut state = held(&own.state);
        if own.place != Some(body::place(file)) || state.saved.is_some() {
            continue;
        }
        let start = state.start;
        let place = (&own.file).stream_position()?;
        let size = file.len().saturating_sub(start);
        let saved = Saved::new(&own.file, start, size, path)?;
        state.saved = Some((saved, place.saturating_sub(start)));
    }
    Ok(())
}

impl Flow {
    pub(crate) fn new(file: File) -> Self {
        // A pipe has no place, and that of a device means nothing.
        let meta = file.metadata().ok().filter(Metadata::is_file);
        let source = Arc::new(Source {
            place: meta.map(|meta| body::place(&meta)),
            state: Mutex::default(),
            file,
        });
        held(&source.state).start = source.position();
        if source.place.is_some() {
            let mut all = held(&FILES);
            all.retain(|own| own.strong_count() > 0);
            all.push(Arc::downgrade(&source));
        }
        Self {
            source,
            skip: 0,
            sent: false,
            text: false,
        }
    }
    /// The same source without its first bytes.
    pub(crate) fn after(&self, count: u64) -> Self {
        Self {
            skip: self.skip + count,
            ..self.clone()
        }
    }
    /// The same source behind these bytes, which a server has as they went out.
    pub(crate) fn behind(&self, count: u64) -> Self {
        Self {
            sent: true,
            ..self.after(count)
        }
    }
    /// The same source as text.
    pub(crate) fn text(&self) -> Self {
        Self {
            text: true,
            ..self.clone()
        }
    }
    /// Wait for the source no longer than this.
    pub(crate) fn limit(&self, end: Option<Instant>) {
        held(&self.source.state).end = end;
    }
    /// Whether this file has the bytes, and each goes out from its own place.
    pub(crate) fn within(&self, file: &Metadata) -> bool {
        let same = self.source.place == Some(body::place(file));
        same && held(&self.source.state).start == 0 && self.skip == 0 && !self.text
    }
    /// Get ready for a request that begins with the first byte.
    pub(crate) fn begin(&self) -> Result<()> {
        let mut state = held(&self.source.state);
        let start = (self.skip, self.sent && self.text);
        if state.whole.is_some() || state.begun == Some(start) {
            return Ok(());
        }
        if state.touched {
            let first = SeekFrom::Start(state.start);
            let back = match &mut state.saved {
                Some((_, at)) => {
                    *at = 0;
                    true
                }
                None if self.source.place.is_some() => (&self.source.file).seek(first).is_ok(),
                None => false,
            };
            if !back {
                trace::info(SPENT.1);
                trace::info("rewind of client reader 'cr-in' failed: 65");
                return Err(SPENT);
            }
        } else if state.saved.is_none() {
            state.start = self.source.position();
        }
        *state = State {
            end: state.end,
            start: state.start,
            saved: state.saved.take(),
            ..State::default()
        };
        let mut room = vec![0; self.skip.min(MOST as u64) as usize];
        let mut left = self.skip;
        while left > 0 {
            let most = left.min(MOST as u64) as usize;
            let got = match self.sent {
                true => self.next(&mut state, &mut room[..most]),
                false => self.source.take(&mut state, &mut room[..most]),
            };
            match got.map_err(own)? {
                0 => break,
                got => left -= got as u64,
            }
        }
        if left > 0 {
            let text = format!("Could only read {} bytes from the input", self.skip - left);
            trace::info(&text);
            trace::info(&format!("Unable to resume from offset {}", self.skip));
            return Err(message(26, text));
        }
        state.begun = Some(start);
        Ok(())
    }
    /// Whether some of it is gone, and it cannot start again.
    pub(crate) fn spent(&self) -> bool {
        let state = held(&self.source.state);
        let gone = state.touched && state.begun.is_none() && state.whole.is_none();
        gone && self.source.place.is_none()
    }
    /// Whether a read finds something, or the end, without a wait.
    pub(crate) fn ready(&self) -> bool {
        let state = held(&self.source.state);
        let here = state.over || state.whole.is_some() || state.saved.is_some();
        if here || !state.rest.is_empty() {
            return true;
        }
        let mut look = [Ready::new(self.fd(), true, false)];
        // What cannot be waited for has its bytes at once.
        !matches!(wait_ready(&mut look, Some(Duration::ZERO)), Ok(0))
    }
    /// What to wait for until `ready`.
    pub(crate) fn fd(&self) -> BorrowedFd<'_> {
        self.source.file.as_fd()
    }
    /// The next bytes, for which this waits. `at` is how many there were.
    pub(crate) fn read(&self, at: u64, room: &mut [u8]) -> io::Result<usize> {
        if at == 0 {
            self.begin().map_err(|own| io::Error::other(Broken(own)))?;
        }
        let mut state = held(&self.source.state);
        if let Some(whole) = &state.whole {
            return whole.get(at as usize..).unwrap_or_default().read(room);
        }
        if at != state.at {
            return Err(io::Error::other(Broken(SPENT)));
        }
        let got = self.next(&mut state, room)?;
        state.at += got as u64;
        Ok(got)
    }
    fn next(&self, state: &mut State, room: &mut [u8]) -> io::Result<usize> {
        if state.rest.is_empty() && !state.over && !room.is_empty() {
            let most = room.len().min(MOST);
            let got = self.source.take(state, &mut room[..most])?;
            state.over = got == 0;
            if got > 0 {
                state.begun = None;
            }
            if !self.text || got == 0 {
                return Ok(got);
            }
            state.rest = lines(&room[..got], &mut state.last);
        }
        let count = state.rest.len().min(room.len());
        if count > 0 {
            state.begun = None;
        }
        room[..count].copy_from_slice(&state.rest[..count]);
        state.rest.drain(..count);
        Ok(count)
    }
    /// How many bytes there are, once `whole` read them.
    pub(crate) fn known(&self) -> Option<u64> {
        let state = held(&self.source.state);
        state.whole.as_ref().map(|whole| whole.len() as u64)
    }
    /// Read all of it, and keep it for every request.
    pub(crate) fn whole(&self) -> Result<Vec<u8>> {
        self.begin()?;
        let mut state = held(&self.source.state);
        if let Some(whole) = &state.whole {
            return Ok(whole.clone());
        }
        let (mut all, mut room) = (Vec::new(), vec![0; MOST]);
        loop {
            match self.next(&mut state, &mut room).map_err(own)? {
                0 => break,
                got => all.extend(&room[..got]),
            }
        }
        state.whole = Some(all.clone());
        Ok(all)
    }
}
impl Source {
    /// Where a file is now.
    fn position(&self) -> u64 {
        let file = Some(&self.file).filter(|_| self.place.is_some());
        file.map_or(0, |mut file| file.stream_position().unwrap_or(0))
    }
    /// The next bytes as they are, and none only at the end. A source that fails
    /// has no end: what the server has by then is not all of it.
    fn take(&self, state: &mut State, room: &mut [u8]) -> io::Result<usize> {
        let got = self.next(state, room)?;
        state.touched |= got > 0;
        Ok(got)
    }
    fn next(&self, state: &mut State, room: &mut [u8]) -> io::Result<usize> {
        if let Some((saved, at)) = &mut state.saved {
            let got = saved.read(*at, room)?;
            *at += got as u64;
            return Ok(got);
        }
        loop {
            self.wait(state.end)?;
            match (&self.file).read(room) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let time = state
                        .end
                        .map(|end| end.saturating_duration_since(Instant::now()));
                    let _ = wait_ready(&mut [Ready::new(self.file.as_fd(), true, false)], time);
                }
                Err(_) => return Err(io::Error::other(Broken(UNREAD))),
                got => return got,
            }
        }
    }
    /// Wait until a read finds something, if there is a time limit.
    fn wait(&self, end: Option<Instant>) -> io::Result<()> {
        while let Some(end) = end {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match wait_ready(
                &mut [Ready::new(self.file.as_fd(), true, false)],
                Some(left),
            ) {
                Ok(0) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                _ => break,
            }
        }
        Ok(())
    }
}
/// The error of a transfer whose source fails, or says nothing for too long.
fn own(error: io::Error) -> Error {
    broken(&error).unwrap_or(TIME)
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
/// The error of a transfer whose source fails, has to start again, or is too
/// short.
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
    // Someone reads the first line before a request does.
    let flow = Flow::new(file.try_clone().unwrap());
    file.read_exact(&mut [0; 5]).unwrap();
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

/// A source that fails or is too short is not one that ended, however often
/// someone asks.
#[test]
fn a_source_that_fails_has_no_end() {
    let status = |done: Result<()>| done.map_err(|error| error.0);
    // A read of a directory fails.
    let flow = Flow::new(File::open(std::env::temp_dir()).unwrap());
    for _ in 0..2 {
        let error = flow.read(0, &mut [0; 4]).unwrap_err();
        assert_eq!(broken(&error).map(|error| error.0), Some(26));
        assert_eq!(status(flow.whole().map(drop)), Err(26));
    }
    let (out, mut input) = io::pipe().unwrap();
    io::Write::write_all(&mut input, b"abc").unwrap();
    let flow = Flow::new(std::os::fd::OwnedFd::from(out).into());
    let later = flow.after(5);
    // The other side says nothing more, and does not leave.
    flow.limit(Instant::now().checked_add(Duration::from_millis(50)));
    assert_eq!(status(later.begin()), Err(28));
    drop(input);
    flow.limit(None);
    assert!(later.spent());
    assert_eq!(status(later.begin()), Err(65));

    // A server has the first bytes as they went out, where a line can have one
    // more, or end in the middle of its end.
    let path = std::env::temp_dir().join(format!("curl-behind-{}", std::process::id()));
    std::fs::write(&path, "a\nbc").unwrap();
    let flow = Flow::new(File::open(&path).unwrap());
    std::fs::remove_file(&path).unwrap();
    for (count, want) in [(3, &b"bc"[..]), (2, b"\nbc"), (1, b"\r\nbc"), (5, b"")] {
        for flow in [flow.text().behind(count), flow.behind(count).text()] {
            for _ in 0..2 {
                flow.begin().unwrap();
                let (mut all, mut room) = (Vec::<u8>::new(), [0; 9]);
                while let got @ 1.. = flow.read(all.len() as u64, &mut room).unwrap() {
                    all.extend(&room[..got]);
                }
                assert_eq!(all, want, "{count}");
            }
        }
    }
    assert_eq!(status(flow.text().behind(6).begin()), Err(26));
    assert_eq!(status(flow.behind(3).begin()), Ok(()));
    assert_eq!(flow.behind(3).whole(), Ok(b"c".to_vec()));

    // One from which nothing came is as good as new.
    let (out, mut input) = io::pipe().unwrap();
    let flow = Flow::new(std::os::fd::OwnedFd::from(out).into());
    let later = flow.after(1);
    flow.limit(Instant::now().checked_add(Duration::from_millis(50)));
    assert_eq!(status(later.begin()), Err(28));
    assert!(!later.spent());
    flow.limit(None);
    io::Write::write_all(&mut input, b"abc").unwrap();
    drop(input);
    assert_eq!(later.whole(), Ok(b"bc".to_vec()));
}
