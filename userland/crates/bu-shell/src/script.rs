//! Script files, read a block at a time. A command runs as soon as it is
//! complete, so the writer of a FIFO can wait for its answer.
use crate::{ast::Bytes, exec, redirect, shell::Shell};
use bu_bytes::find_byte;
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

    /// Add the next line with its newline, which the last one can lack, and report whether
    /// there was one.
    fn line(&mut self, to: &mut Bytes) -> io::Result<bool> {
        let mut seen = 0;
        loop {
            let rest = &self.text[self.next..];
            if let Some(end) = find_byte(&rest[seen..], b'\n') {
                let line = &rest[..=seen + end];
                to.extend_from_slice(line);
                self.next += line.len();
                return Ok(true);
            }
            seen = rest.len();
            if !self.fill()? {
                let last = std::mem::take(&mut self.text);
                to.extend_from_slice(&last);
                return Ok(!last.is_empty());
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
    /// Add the next line of the innermost script, and report whether there was one.
    pub fn script_line(&mut self, to: &mut Bytes) -> io::Result<bool> {
        match self.scripts.last_mut() {
            Some(script) => script.line(to),
            None => Ok(false),
        }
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
