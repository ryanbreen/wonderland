//! The pipes to and from ssh, or from a server that runs on this computer.
use crate::{say, stop, Server, Told};
use bu_ssh::{
    sftp::{self, Carrier},
    Error, Result,
};
use std::{
    io::{self, IoSlice, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

/// How much is read, or is kept until it is written, at once.
const ROOM: usize = 256 << 10;
/// From this size on, a second copy costs more than another part of a write.
const LARGE: usize = 16 << 10;

pub struct Pipe {
    child: Child,
    input: Option<ChildStdin>,
    output: ChildStdout,
    /// What came in, and which part of it is there to read.
    came: Vec<u8>,
    from: usize,
    to: usize,
    leaves: Vec<u8>,
}
impl Pipe {
    /// Start a program and begin to speak SFTP with it. An error has been told.
    pub fn start(mut command: Command, survives: bool) -> std::result::Result<Server, Told> {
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
        let pipe = Self {
            child,
            input: Some(input),
            output,
            came: vec![0; ROOM],
            from: 0,
            to: 0,
            leaves: Vec::new(),
        };
        Server::over(pipe, true).map_err(|error| {
            match error {
                sftp::Error::Ssh(error) => ended(&error),
                sftp::Error::Status(_) => say("the server does not begin as SFTP has it"),
            }
            Told
        })
    }
    /// Close the pipes, and wait for the program to end.
    pub fn end(&mut self) {
        let _ = self.flush();
        self.input = None;
        // Whatever it still says has nobody to read it.
        let _ = io::copy(&mut self.output, &mut io::sink());
        let _ = self.child.wait();
    }
    fn heed(&mut self) {
        if stop::ends() {
            let _ = bu_sys::signal::kill(self.child.id() as i32, bu_sys::signal::SIGTERM);
            let _ = self.child.wait();
            std::process::exit(1);
        }
    }
}
/// Say why the session is over.
pub fn ended(error: &Error) {
    match error {
        Error::Cut => say("Connection closed"),
        error => say(&error.to_string()),
    }
}
impl Carrier for Pipe {
    fn wait(&mut self, least: usize) -> Result<&[u8]> {
        while self.to - self.from < least {
            self.flush()?;
            if self.from > 0 {
                self.came.copy_within(self.from..self.to, 0);
                (self.from, self.to) = (0, self.to - self.from);
            }
            if self.came.len() < least.max(ROOM) {
                self.came.resize(least.max(ROOM), 0);
            }
            match self.output.read(&mut self.came[self.to..]) {
                Ok(0) => break,
                Ok(size) => self.to += size,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => self.heed(),
                Err(error) => return Err(error.into()),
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
    /// Only small answers come while something large goes out, so that both sides never wait for
    /// the other one to read.
    fn flush(&mut self) -> Result<()> {
        self.send(&[])
    }
}
impl Pipe {
    /// Write all that is kept, and more.
    fn send(&mut self, more: &[u8]) -> Result<()> {
        let mut both = [IoSlice::new(&self.leaves), IoSlice::new(more)];
        let mut rest = &mut both[..];
        IoSlice::advance_slices(&mut rest, 0);
        while !rest.is_empty() {
            let pipe = self.input.as_mut().ok_or(Error::Cut)?;
            match pipe.write_vectored(rest) {
                Ok(size) => IoSlice::advance_slices(&mut rest, size),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    if stop::ends() {
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Err(Error::Cut),
                Err(error) => return Err(error.into()),
            }
        }
        self.leaves.clear();
        self.heed();
        Ok(())
    }
}
