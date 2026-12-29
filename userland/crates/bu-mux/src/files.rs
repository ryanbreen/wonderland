//! Files that a server reads and writes. Its one thread waits for none of them: what is there now is read at once, and a
//! pipe or a terminal is looked at again when the system says that there is more.
use bu_sys::{
    events::{Interest, Poller},
    terminal::O_NOCTTY,
    OpenFlags,
};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

/// More does not come out of something that is no plain file.
const MOST: usize = 1 << 26;

/// What the system says of a pipe that nobody reads yet, when it is opened for writing.
const ENXIO: i32 = 6;

fn options() -> OpenOptions {
    let mut options = File::options();
    options.custom_flags(OpenFlags::NONBLOCK as i32 | O_NOCTTY);
    options
}

enum Does {
    Read,
    Write { appends: bool, at: usize },
}

/// A file that is not done yet.
pub struct Slow {
    path: PathBuf,
    /// A pipe that nobody reads cannot be opened for writing yet.
    file: Option<File>,
    does: Does,
    bytes: Vec<u8>,
    is_plain: bool,
    is_watched: bool,
}

/// What became of a file.
pub enum Done {
    /// All of it, or nothing after writing.
    Now(Vec<u8>),
    Later(Slow),
}

/// Read a file.
pub fn read(path: &Path) -> io::Result<Done> {
    let file = options().read(true).open(path)?;
    let kind = file.metadata()?.file_type();
    let slow = Slow { path: path.to_owned(), file: Some(file), does: Does::Read, bytes: Vec::new(), is_plain: kind.is_file(), is_watched: false };
    // Without anybody who writes, a pipe looks as if it had ended.
    if kind.is_fifo() { Ok(Done::Later(slow)) } else { slow.go() }
}

/// Read what is in a file now. A pipe is none.
pub fn read_now(path: &Path) -> io::Result<Vec<u8>> {
    match read(path)? { Done::Now(bytes) => Ok(bytes), Done::Later(_) => Err(io::Error::new(io::ErrorKind::InvalidInput, "Not a regular file")) }
}

/// Write a file.
pub fn write(path: &Path, appends: bool, bytes: Vec<u8>) -> io::Result<Done> {
    Slow { path: path.to_owned(), file: None, does: Does::Write { appends, at: 0 }, bytes, is_plain: false, is_watched: false }.go()
}

impl Slow {
    fn go(mut self) -> io::Result<Done> { Ok(match self.step()? { Some(bytes) => Done::Now(bytes), None => Done::Later(self) }) }

    /// Read or write what is possible now. The answer is there at the end.
    pub fn step(&mut self) -> io::Result<Option<Vec<u8>>> {
        let file = match (&mut self.file, &self.does) {
            (Some(file), _) => file,
            (none, does) => {
                let appends = matches!(does, Does::Write { appends: true, .. });
                match options().create(true).write(true).append(appends).truncate(!appends).open(&self.path) {
                    Ok(file) => none.insert(file),
                    // Whoever may read this pipe can still come. Nothing else that is wrong goes away by itself.
                    Err(error) if error.raw_os_error() == Some(ENXIO) && std::fs::metadata(&self.path).is_ok_and(|about| about.file_type().is_fifo()) => return Ok(None),
                    Err(error) => return Err(error),
                }
            }
        };
        loop {
            let done = match &mut self.does {
                Does::Read => {
                    let from = self.bytes.len();
                    if from > MOST && !self.is_plain { return Err(io::ErrorKind::FileTooLarge.into()); }
                    self.bytes.resize(from + (1 << 16), 0);
                    let done = file.read(&mut self.bytes[from..]);
                    self.bytes.truncate(from + done.as_ref().map_or(0, |&count| count));
                    done
                }
                Does::Write { at, .. } => {
                    if *at == self.bytes.len() { return Ok(Some(Vec::new())); }
                    let done = file.write(&self.bytes[*at..]);
                    *at += done.as_ref().map_or(0, |&count| count);
                    done
                }
            };
            match done {
                Ok(0) if matches!(self.does, Does::Read) => return Ok(Some(std::mem::take(&mut self.bytes))),
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }

    /// Wait for more. When the system does not tell everything, the answer is no, and `again` has to follow after a time.
    pub fn watch(&mut self, poller: &mut Poller, token: u64) -> bool {
        let Some(file) = &self.file else { return false };
        let reads = matches!(self.does, Does::Read);
        self.is_watched = self.is_watched || poller.add(file.as_fd(), token, if reads { Interest::Read } else { Interest::Write }).is_ok();
        // macOS says nothing when the last writer of a pipe is gone.
        self.is_watched && !(reads && cfg!(target_os = "macos"))
    }

    /// The same as `step`, some time after `watch`. A pipe that nothing came from yet has not ended.
    pub fn again(&mut self) -> io::Result<Option<Vec<u8>>> {
        if self.is_watched && self.bytes.is_empty() { Ok(None) } else { self.step() }
    }

    pub fn close(self, poller: &mut Poller) {
        if let Some(file) = self.file.filter(|_| self.is_watched) { let _ = poller.remove(file.as_fd()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_sys::signal::SignalSet;
    use std::time::Duration;

    fn wait(poller: &mut Poller, time: u64) -> bool {
        let mut events = Vec::new();
        poller.wait(&mut events, Some(Duration::from_millis(time)), SignalSet::default()).unwrap();
        !events.is_empty()
    }

    /// Root may open everything, so another user tries it.
    #[test]
    fn a_pipe_that_may_not_be_written_is_no_wait() {
        let path = std::env::temp_dir().join(format!("files-shut-{}", std::process::id()));
        bu_sys::make_node(&path, bu_sys::S_IFIFO | 0o400, 0).unwrap();
        let done = write(&path, false, b"text".to_vec()).map(|_| ());
        std::fs::remove_file(&path).unwrap();
        if bu_sys::user_ids().1 == 0 { return bu_sys::eprintln!("not tried as root"); }
        assert_eq!(done.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_pipe_keeps_nobody_waiting() {
        let path = std::env::temp_dir().join(format!("files-{}", std::process::id()));
        bu_sys::make_node(&path, bu_sys::S_IFIFO | 0o600, 0).unwrap();
        let mut poller = Poller::new().unwrap();
        // Nobody writes yet, and then someone does, in parts.
        let Done::Later(mut slow) = read(&path).unwrap() else { panic!() };
        slow.watch(&mut poller, 1);
        assert!(!wait(&mut poller, 50) && slow.again().unwrap().is_none());
        let mut writer = File::options().write(true).open(&path).unwrap();
        writer.write_all(b"one ").unwrap();
        assert!(wait(&mut poller, 5000) && slow.step().unwrap().is_none());
        writer.write_all(b"two").unwrap();
        assert!(slow.step().unwrap().is_none());
        drop(writer);
        assert_eq!(slow.again().unwrap().unwrap(), b"one two");
        slow.close(&mut poller);
        // Nobody reads yet.
        let text = vec![b'x'; 1 << 20];
        let Done::Later(mut slow) = write(&path, false, text.clone()).unwrap() else { panic!() };
        assert!(!slow.watch(&mut poller, 1) && slow.step().unwrap().is_none());
        let from = path.clone();
        let reader = std::thread::spawn(move || std::fs::read(from).unwrap());
        while slow.step().unwrap().is_none() { if slow.watch(&mut poller, 1) { wait(&mut poller, 5000); } }
        slow.close(&mut poller);
        assert!(reader.join().unwrap() == text);
        std::fs::remove_file(&path).unwrap();
        // What never ends is too much, and nothing is nothing.
        assert!(read_now(Path::new("/dev/zero")).is_err_and(|error| error.kind() == io::ErrorKind::FileTooLarge));
        assert!(read_now(Path::new("/dev/null")).unwrap().is_empty());
    }
}
