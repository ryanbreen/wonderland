//! The standard streams of a command whose session goes into a log. A stream
//! that is no terminal, and that the log wants, becomes a pipe, and a thread of
//! the process that stays copies between it and the caller's stream. The command
//! starts only when all of these threads run.
use super::input;
use bu_iolog::{Stream, Tape};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    signal::{kill, SIGCHLD},
};
use std::{
    fs::File,
    io::{self, IsTerminal, PipeReader, PipeWriter, Read, Seek, SeekFrom, Write},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{Builder, JoinHandle},
    time::Duration,
};

/// The most that one event of a log has.
const BLOCK: usize = 1 << 16;
/// How long the end of a command that left a program behind can go unnoticed.
const TICK: Duration = Duration::from_millis(100);

/// The pipes, before the two processes part.
pub struct Taps {
    tape: Option<Arc<Tape>>,
    /// The command's ends of its standard input, output, and error.
    theirs: Theirs,
    ours: [Option<File>; 3],
    /// A byte here lets the command start.
    go: Option<PipeWriter>,
}
/// What the command gets.
pub struct Theirs {
    streams: [Option<OwnedFd>; 3],
    go: Option<PipeReader>,
}
/// The threads that copy.
pub struct Copying {
    over: Arc<AtomicBool>,
    /// Nobody reads one of the caller's pipes any more.
    unread: Arc<AtomicBool>,
    /// Its end wakes the thread for standard input, which may wait for as long as
    /// the caller has nothing to say.
    wake: Option<PipeWriter>,
    threads: Vec<(&'static str, JoinHandle<io::Result<()>>)>,
}

impl Taps {
    /// Without a log there is no pipe.
    pub fn new(tape: Option<&Arc<Tape>>) -> io::Result<Self> {
        let mut theirs = [const { None }; 3];
        let mut ours = [const { None }; 3];
        let terminals = [
            io::stdin().is_terminal(),
            io::stdout().is_terminal(),
            io::stderr().is_terminal(),
        ];
        for (at, terminal) in terminals.into_iter().enumerate() {
            if terminal || !tape.is_some_and(|tape| tape.wants(Stream::ALL[at])) {
                continue;
            }
            // What cannot be read has nothing for the log, and the command itself
            // finds out about it.
            if at == 0 && caller(at)?.read(&mut []).is_err() {
                continue;
            }
            let (reader, writer) = io::pipe()?;
            let (reader, writer) = (OwnedFd::from(reader), OwnedFd::from(writer));
            let (own, its) = if at == 0 {
                (writer, reader)
            } else {
                (reader, writer)
            };
            theirs[at] = Some(its);
            ours[at] = Some(own.into());
        }
        let go = tape.map(|_| io::pipe()).transpose()?;
        let (reader, writer) = go.unzip();
        Ok(Self {
            tape: tape.cloned(),
            theirs: Theirs {
                streams: theirs,
                go: reader,
            },
            ours,
            go: writer,
        })
    }
    /// For the process that starts the command. An end of the other one there
    /// would hide the end of the stream.
    pub fn theirs(self) -> Theirs {
        self.theirs
    }
    /// For the process that stays. After an error the command does not start.
    pub fn start(self) -> io::Result<Copying> {
        // Signals are for the thread that waits for the command.
        let mask = input::all_signals().block()?;
        let copying = self.copy();
        mask.restore()?;
        copying
    }
    fn copy(self) -> io::Result<Copying> {
        let mut copying = Copying {
            over: Arc::default(),
            unread: Arc::default(),
            wake: None,
            threads: Vec::new(),
        };
        let Some(tape) = self.tape else {
            return Ok(copying);
        };
        let mut theirs = self.theirs.streams;
        for (at, own) in self.ours.into_iter().enumerate() {
            let (Some(own), Some(its)) = (own, theirs[at].take()) else {
                continue;
            };
            let callers = caller(at)?;
            let tape = tape.clone();
            let (name, thread) = if at == 0 {
                let (over, wake) = io::pipe()?;
                copying.wake = Some(wake);
                let copy = move || feed(callers, own, its.into(), &tape, over);
                ("read standard input", Builder::new().spawn(copy)?)
            } else {
                // An open end here would hide the end of the stream.
                drop(its);
                let (over, unread) = (copying.over.clone(), copying.unread.clone());
                let copy = move || copy(own, callers, &tape, Stream::ALL[at], &over, &unread);
                let name = ["", "write to standard output", "write to standard error"][at];
                (name, Builder::new().spawn(copy)?)
            };
            copying.threads.push((name, thread));
        }
        if let Some(mut go) = self.go {
            // Without a reader the command's process has ended, which the wait for
            // it finds out.
            let _ = go.write(&[1]);
        }
        Ok(copying)
    }
}
/// The caller's standard input, output, or error.
fn caller(at: usize) -> io::Result<File> {
    let stream = match at {
        0 => io::stdin().as_fd().try_clone_to_owned(),
        1 => io::stdout().as_fd().try_clone_to_owned(),
        _ => io::stderr().as_fd().try_clone_to_owned(),
    };
    stream.map(File::from)
}
impl Theirs {
    /// Wait for the other process, and give the command its streams. Without
    /// that process, or its log, the answer is false, and nothing may start.
    #[must_use]
    pub fn connect(self, command: &mut Command) -> bool {
        if let Some(mut go) = self.go {
            if go.read_exact(&mut [0]).is_err() {
                return false;
            }
        }
        let [stdin, stdout, stderr] = self.streams;
        if let Some(stdin) = stdin {
            command.stdin(Stdio::from(stdin));
        }
        if let Some(stdout) = stdout {
            command.stdout(Stdio::from(stdout));
        }
        if let Some(stderr) = stderr {
            command.stderr(Stdio::from(stderr));
        }
        true
    }
}
impl Copying {
    /// Whether the reader of the command's output has gone since the last time that
    /// this was asked. A SIGCHLD says that it can have.
    pub fn unread(&self) -> bool {
        self.unread.swap(false, Ordering::SeqCst)
    }
    /// The command has ended: copy what it wrote, and no more. A program that it
    /// left behind can have the pipe open for as long as it wants. The answer is
    /// what went wrong with a stream of the caller, which the command itself
    /// cannot know.
    pub fn finish(mut self) -> Option<String> {
        self.over.store(true, Ordering::SeqCst);
        self.wake = None;
        let mut lost = None;
        for (name, thread) in self.threads {
            if let Ok(Err(e)) = thread.join() {
                lost = lost.or(Some(format!("unable to {name}: {}", bu_diag::file_error(&e))));
            }
        }
        lost
    }
}

/// Copy until one of the two ends. The other end of the pipe then finds out too.
fn copy(
    mut from: File,
    to: File,
    tape: &Tape,
    stream: Stream,
    over: &AtomicBool,
    unread: &AtomicBool,
) -> io::Result<()> {
    let mut block = vec![0; BLOCK];
    loop {
        let last = over.load(Ordering::SeqCst);
        let wait = if last { Duration::ZERO } else { TICK };
        if !ready(from.as_fd(), true, Some(wait))? {
            if last {
                return Ok(());
            }
            continue;
        }
        let count = match from.read(&mut block) {
            Ok(0) => return Ok(()),
            Ok(count) => count,
            Err(e) if passing(&e) => continue,
            Err(e) => return Err(e),
        };
        record(tape, stream, &block[..count]);
        match write(&to, &block[..count]) {
            // As in the original, this is no failure of sudo. The command gets the
            // same error at its next write, or hears of it from the thread that waits.
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
                drop(from);
                unread.store(true, Ordering::SeqCst);
                wake();
                return Ok(());
            }
            done => done?,
        }
    }
}
fn record(tape: &Tape, stream: Stream, bytes: &[u8]) {
    tape.data(stream, bytes);
    if !tape.good() {
        wake();
    }
}
/// Wake the thread that waits for the command.
fn wake() {
    let _ = kill(std::process::id() as i32, SIGCHLD);
}
/// Copy the caller's standard input to the command until `over` ends. What the
/// command has not read then goes back, if the input is a file: a shell can read
/// the next line of it. `its` is the command's end of the pipe.
fn feed(mut from: File, to: File, mut its: File, tape: &Tape, over: PipeReader) -> io::Result<()> {
    // With both ends here, what the command leaves can be read below.
    let done = pour(&from, &to, tape, &over);
    // The end of the input is one for the command too.
    drop(to);
    if !matches!(done, Ok(Some(_))) {
        let _ = (&over).read(&mut [0]);
    }
    let rest = done.as_ref().map_or(0, |rest| rest.unwrap_or(0));
    let left = rest as u64 + io::copy(&mut its, &mut io::sink())?;
    if left > 0 && from.metadata()?.is_file() {
        from.seek(SeekFrom::Current(-(left as i64)))?;
    }
    done.map(drop)
}
/// The answer is how much of the input the pipe has not taken when `over` ends,
/// or nothing at the end of the input.
fn pour(mut from: &File, mut to: &File, tape: &Tape, over: &PipeReader) -> io::Result<Option<usize>> {
    bu_sys::nonblocking(to.as_fd())?;
    let mut block = vec![0; BLOCK];
    let mut rest = 0..0;
    loop {
        let next = match rest.is_empty() {
            true => Ready::new(from.as_fd(), true, false),
            false => Ready::new(to.as_fd(), false, true),
        };
        let mut fds = [Ready::new(over.as_fd(), true, false), next];
        match wait_ready(&mut fds, None) {
            Err(e) if passing(&e) => continue,
            done => done?,
        };
        if fds[0].ready {
            return Ok(Some(rest.len()));
        }
        let moved = match rest.is_empty() {
            true => from.read(&mut block),
            false => to.write(&block[rest.clone()]),
        };
        match moved {
            Err(e) if passing(&e) => {}
            Err(e) => return Err(e),
            Ok(count) if !rest.is_empty() => rest.start += count,
            Ok(0) => return Ok(None),
            Ok(count) => {
                record(tape, Stream::Stdin, &block[..count]);
                rest = 0..count;
            }
        }
    }
}
fn passing(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    )
}
fn ready(fd: BorrowedFd, read: bool, wait: Option<Duration>) -> io::Result<bool> {
    match wait_ready(&mut [Ready::new(fd, read, !read)], wait) {
        Err(e) if passing(&e) => Ok(false),
        done => done.map(|count| count > 0),
    }
}
/// The caller's stream may be one that does not wait.
fn write(mut to: &File, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        match to.write(bytes) {
            Ok(count) => bytes = &bytes[count..],
            Err(e) if passing(&e) => drop(ready(to.as_fd(), false, None)?),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
