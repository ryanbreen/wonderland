//! Script files, read a block at a time. A command runs as soon as it is
//! complete, so the writer of a FIFO can wait for its answer.
use crate::{ast::Bytes, exec, redirect, shell::Shell};
use bu_sys::shell as sys;
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
};

/// Where the numbers for scripts start. Below them are those that the shell
/// chooses for `{name}<file`.
const OWN: i32 = 255;

pub struct Script {
    /// Out of the way of the numbers that scripts use. The shell moves it if
    /// the script wants this one.
    pub fd: i32,
    /// What was read, of which the part before `next` is used.
    text: Bytes,
    next: usize,
}

impl Script {
    pub fn open(path: &[u8]) -> io::Result<Self> {
        let file = File::open(OsStr::from_bytes(path))?;
        let fd = file.as_raw_fd();
        let fd = sys::duplicate(fd, OWN).or_else(|_| redirect::copy(fd))?;
        Ok(Self {
            fd,
            text: Vec::new(),
            next: 0,
        })
    }

    /// Read more text, and report whether there was any.
    fn fill(&mut self) -> io::Result<bool> {
        self.text.drain(..self.next);
        self.next = 0;
        let mut block = [0; 4096];
        loop {
            match sys::read(self.fd, &mut block) {
                Ok(count) => {
                    self.text.extend(&block[..count]);
                    return Ok(count > 0);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }

    /// Whether the start shows that this is not a script.
    pub fn is_binary(&mut self) -> io::Result<bool> {
        while !self.text.iter().any(|b| b"\0\n".contains(b)) && self.fill()? {}
        Ok(exec::is_binary(&self.text))
    }

    /// The next line with its newline, which the last one can lack.
    fn line(&mut self) -> io::Result<Option<Bytes>> {
        let mut seen = 0;
        loop {
            let rest = &self.text[self.next..];
            if let Some(end) = rest[seen..].iter().position(|&b| b == b'\n') {
                let line = rest[..=seen + end].to_vec();
                self.next += line.len();
                return Ok(Some(line));
            }
            seen = rest.len();
            if !self.fill()? {
                let last = std::mem::take(&mut self.text);
                return Ok((!last.is_empty()).then_some(last));
            }
        }
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        sys::close(self.fd);
    }
}

impl Shell {
    /// The next line of the innermost script.
    pub fn script_line(&mut self) -> io::Result<Option<Bytes>> {
        self.without_stop(|shell| match shell.scripts.last_mut() {
            Some(script) => script.line(),
            None => Ok(None),
        })
    }

    /// The descriptors that are the shell's own and that no script opened.
    pub fn own_descriptors(&mut self) -> impl Iterator<Item = &mut i32> {
        let copies = self
            .saved
            .iter_mut()
            .filter_map(|saved| saved.copy.as_mut());
        copies.chain(self.scripts.iter_mut().map(|script| &mut script.fd))
    }
}
