//! The standard streams of a command whose session goes into a log. A stream
//! that is no terminal, and that the log wants, becomes a pipe, and a thread of
//! the process that stays copies between it and the caller's stream.
use super::input;
use bu_iolog::{Stream, Tape};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    signal::{kill, SIGCHLD},
};
use std::{
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::JoinHandle,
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
}
/// What the command gets.
pub struct Theirs([Option<OwnedFd>; 3]);
/// The threads that copy.
pub struct Copying {
    over: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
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
        Ok(Self {
            tape: tape.cloned(),
            theirs: Theirs(theirs),
            ours,
        })
    }
    /// For the process that starts the command. An end of the other one there
    /// would hide the end of the stream.
    pub fn theirs(self) -> Theirs {
        self.theirs
    }
    /// For the process that stays.
    pub fn start(self) -> io::Result<Copying> {
        drop(self.theirs);
        let mut copying = Copying {
            over: Arc::default(),
            threads: Vec::new(),
        };
        let Some(tape) = self.tape else {
            return Ok(copying);
        };
        // Signals are for the thread that waits for the command.
        let mask = input::all_signals().block()?;
        for (at, own) in self.ours.into_iter().enumerate() {
            let Some(own) = own else {
                continue;
            };
            let callers = match at {
                0 => io::stdin().as_fd().try_clone_to_owned(),
                1 => io::stdout().as_fd().try_clone_to_owned(),
                _ => io::stderr().as_fd().try_clone_to_owned(),
            };
            let callers = File::from(callers?);
            let over = copying.over.clone();
            let tape = tape.clone();
            if at == 0 {
                // It waits for the caller's stream, whatever becomes of the command.
                std::thread::spawn(move || {
                    copy(callers, own, &tape, Stream::Stdin, &over);
                });
            } else {
                let stream = Stream::ALL[at];
                let copy = move || copy(own, callers, &tape, stream, &over);
                copying.threads.push(std::thread::spawn(copy));
            }
        }
        mask.restore()?;
        Ok(copying)
    }
}
impl Theirs {
    pub fn connect(self, command: &mut Command) {
        let [stdin, stdout, stderr] = self.0;
        if let Some(stdin) = stdin {
            command.stdin(Stdio::from(stdin));
        }
        if let Some(stdout) = stdout {
            command.stdout(Stdio::from(stdout));
        }
        if let Some(stderr) = stderr {
            command.stderr(Stdio::from(stderr));
        }
    }
}
impl Copying {
    /// The command has ended: copy what it wrote, and no more. A program that it
    /// left behind can have the pipe open for as long as it wants.
    pub fn finish(self) {
        self.over.store(true, Ordering::SeqCst);
        for thread in self.threads {
            let _ = thread.join();
        }
    }
}

/// Copy until one of the two ends. The other end of the pipe then finds out too.
fn copy(mut from: File, to: File, tape: &Tape, stream: Stream, over: &AtomicBool) {
    let mut block = vec![0; BLOCK];
    loop {
        let last = over.load(Ordering::SeqCst);
        let wait = if last { Duration::ZERO } else { TICK };
        let tick = Some(wait).filter(|_| stream != Stream::Stdin);
        match ready(from.as_fd(), true, tick) {
            Ok(false) if last => return,
            Ok(false) => continue,
            Ok(true) => {}
            Err(_) => return,
        }
        let count = match from.read(&mut block) {
            Ok(0) => return,
            Ok(count) => count,
            Err(e) if passing(&e) => continue,
            Err(_) => return,
        };
        tape.data(stream, &block[..count]);
        if !tape.good() {
            // Wake the thread that waits for the command.
            let _ = kill(std::process::id() as i32, SIGCHLD);
        }
        if write(&to, &block[..count]).is_err() {
            return;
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
