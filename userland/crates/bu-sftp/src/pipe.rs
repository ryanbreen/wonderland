//! The pipes to and from ssh, or from a server that runs on this computer, or from the program that
//! started this one.
use crate::{say, stop, Server, Told};
use bu_ssh::{
    sftp::{self, Carrier},
    Error, Result,
};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    signal,
};
use std::{
    fs::File,
    io::{self, ErrorKind, IoSlice, Read, Write},
    os::fd::{AsFd, OwnedFd},
    process::{Child, Command, ExitStatus, Stdio},
    time::Duration,
};

/// How much is read, or is kept until it is written, at once.
const ROOM: usize = 256 << 10;
/// From this size on, a second copy costs more than another part of a write.
const LARGE: usize = 16 << 10;
/// How much is kept of what the server says while it does not take what goes out.
const MOST: usize = 256 << 20;

pub struct Pipe {
    child: Option<Child>,
    input: Option<File>,
    output: File,
    /// What came in, and which part of it is there to read.
    came: Vec<u8>,
    from: usize,
    to: usize,
    leaves: Vec<u8>,
}
impl Pipe {
    /// Start a program and begin to speak SFTP with it. An error has been told.
    pub fn start(command: Command, survives: bool) -> std::result::Result<Server, Told> {
        Server::over(Self::open(command, survives)?, true).map_err(|error| {
            match error {
                _ if stop::ends() => {}
                sftp::Error::Ssh(error) => ended(&error),
                sftp::Error::Status(_) => say("the server does not begin as SFTP has it"),
            }
            Told
        })
    }
    /// Start a program. An error has been told.
    pub fn open(mut command: Command, survives: bool) -> std::result::Result<Self, Told> {
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let program = command.get_program().to_owned();
        if survives {
            stop::deafen();
        }
        let child = command.spawn();
        stop::heed();
        let failed = |error: &io::Error| {
            let program = crate::local(program.as_ref());
            say(&format!("{program}: {}", bu_diag::file_error(error)));
            Told
        };
        let mut child = child.map_err(|error| failed(&error))?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(Told);
        };
        // If that fails, a write waits, which most servers allow.
        let _ = bu_sys::nonblocking(input.as_fd());
        let (input, output) = (OwnedFd::from(input), OwnedFd::from(output));
        Ok(Self::over(Some(child), input.into(), output.into()))
    }
    /// Standard input and output, with whoever started this program at their other ends.
    pub fn standard() -> io::Result<Self> {
        let input = io::stdin().as_fd().try_clone_to_owned()?;
        let output = io::stdout().as_fd().try_clone_to_owned()?;
        Ok(Self::over(None, output.into(), input.into()))
    }
    fn over(child: Option<Child>, input: File, output: File) -> Self {
        Self {
            child,
            input: Some(input),
            output,
            came: vec![0; ROOM],
            from: 0,
            to: 0,
            leaves: Vec::new(),
        }
    }
    /// Close the pipes, and wait for the program to end. A signal ends the wait, and then there is no
    /// status.
    pub fn end(&mut self) -> Option<ExitStatus> {
        let _ = self.flush();
        self.input = None;
        // Whatever it still says has nobody to read it.
        loop {
            match self.output.read(&mut self.came) {
                Ok(0) => break,
                Err(error) if error.kind() != ErrorKind::Interrupted => break,
                _ if self.is_over() => return None,
                _ => {}
            }
        }
        let mut pause = Duration::from_millis(1);
        loop {
            match self.child.as_mut()?.try_wait() {
                Ok(None) => {}
                ended => return ended.ok()?,
            }
            if self.is_over() {
                return None;
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(50));
        }
    }
    /// Whether the user has no more patience at the end. The program is told to end then.
    fn is_over(&mut self) -> bool {
        if self.heed().is_err() {
            std::process::exit(1);
        }
        let over = stop::interrupted();
        if over {
            self.kill();
        }
        over
    }
    fn kill(&self) {
        if let Some(child) = &self.child {
            let _ = signal::kill(child.id() as i32, signal::SIGTERM);
        }
    }
    /// An error says that the program has to end, once a file that is not whole is cut.
    fn heed(&mut self) -> Result<()> {
        if stop::ends() {
            self.kill();
            let _ = self.child.as_mut().map(Child::wait);
            self.input = None;
            return Err(Error::Cut);
        }
        Ok(())
    }
}
/// Say why the session is over.
pub fn ended(error: &Error) {
    match error {
        Error::Cut => say("Connection closed"),
        error => error.to_string().lines().for_each(say),
    }
}
impl Carrier for Pipe {
    fn wait(&mut self, least: usize) -> Result<&[u8]> {
        while self.to - self.from < least {
            // Something can come in while this goes out.
            if !self.leaves.is_empty() {
                self.flush()?;
                continue;
            }
            self.heed()?;
            if self.read(least)? == Some(0) {
                break;
            }
        }
        Ok(&self.came[self.from..self.to])
    }
    fn done(&mut self, size: usize) -> Result<()> {
        self.from += size;
        if self.from == self.to {
            (self.from, self.to) = (0, 0);
        }
        Ok(())
    }
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.leaves.extend_from_slice(bytes);
        match self.leaves.len() < ROOM {
            true => Ok(()),
            false => self.flush(),
        }
    }
    fn write_both(&mut self, bytes: &[u8], more: &[u8]) -> Result<()> {
        self.write(bytes)?;
        match more.len() < LARGE {
            true => self.write(more),
            // Without a copy of it.
            false => self.send(more),
        }
    }
    fn flush(&mut self) -> Result<()> {
        self.send(&[])
    }
}
impl Pipe {
    /// Read behind what is there, with room for `least` bytes in all, and say how many came. None is
    /// for a signal.
    fn read(&mut self, least: usize) -> Result<Option<usize>> {
        if self.from > 0 {
            self.came.copy_within(self.from..self.to, 0);
            (self.from, self.to) = (0, self.to - self.from);
        }
        if self.came.len() < least.max(ROOM) {
            self.came.resize(least.max(ROOM), 0);
        }
        match self.output.read(&mut self.came[self.to..]) {
            Ok(size) => {
                self.to += size;
                Ok(Some(size))
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {
                self.heed()?;
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }
    /// Wait until the program takes more. Until then, read what it says: it can wait for that
    /// itself.
    fn wait_for_room(&mut self) -> Result<()> {
        let there = self.to - self.from;
        let input = self.input.as_ref().ok_or(Error::Cut)?;
        let mut both = [
            Ready::new(input.as_fd(), false, true),
            Ready::new(self.output.as_fd(), true, false),
        ];
        let ready = match there < MOST {
            true => &mut both[..],
            false => &mut both[..1],
        };
        match wait_ready(ready, None) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        let [_, says] = both.map(|one| one.ready);
        match says && self.read(there + ROOM)? == Some(0) {
            true => Err(Error::Cut),
            false => Ok(()),
        }
    }
    /// Write all that is kept, and more.
    fn send(&mut self, more: &[u8]) -> Result<()> {
        let leaves = std::mem::take(&mut self.leaves);
        let mut both = [IoSlice::new(&leaves), IoSlice::new(more)];
        let mut rest = &mut both[..];
        IoSlice::advance_slices(&mut rest, 0);
        while !rest.is_empty() {
            let pipe = self.input.as_mut().ok_or(Error::Cut)?;
            match pipe.write_vectored(rest) {
                Ok(size) => IoSlice::advance_slices(&mut rest, size),
                Err(error) => match error.kind() {
                    ErrorKind::Interrupted => {}
                    ErrorKind::WouldBlock => self.wait_for_room()?,
                    ErrorKind::BrokenPipe => return Err(Error::Cut),
                    _ => return Err(error.into()),
                },
            }
            self.heed()?;
        }
        self.leaves = leaves;
        self.leaves.clear();
        self.heed()
    }
}
