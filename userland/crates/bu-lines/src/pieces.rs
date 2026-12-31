//! The files that functions of scripts read. All of them come through here: a file is read piece
//! by piece, only as far as somebody wants it, and Ctrl-C and the limit of the memory count
//! after each piece. A FIFO that nobody writes to, or a terminal, waits no longer than that.
use super::{
    interrupt::{interrupted, INTERRUPTED},
    value::{fits, still_wanted},
    Result,
};
use bu_sys::{screen, OpenFlags};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, OpenOptionsExt},
    },
    path::Path,
    sync::mpsc::{self, RecvTimeoutError},
    time::Duration,
};

/// How often Ctrl-C is looked for while nothing comes.
const STEP: Duration = Duration::from_millis(50);
const PIECE: usize = 1 << 16;

/// A file that is read, and whether it can let somebody wait.
pub(crate) struct Pieces {
    pub file: File,
    waits: bool,
    block: Vec<u8>,
}
impl Pieces {
    /// Open a file. The outer error is that of Ctrl-C.
    pub fn open(path: &Path) -> Result<io::Result<Self>> {
        let file = match is_fifo(path) {
            false => File::open(path),
            // Measured: opening it waits for a program that writes to it.
            true => {
                let name = path.to_owned();
                patient(path, false, move || File::open(name))?
            }
        };
        Ok(file.map(|file| Self {
            waits: !file.metadata().is_ok_and(|meta| meta.is_file()),
            file,
            block: vec![0; PIECE],
        }))
    }
    /// The next piece, with at most so many bytes. At the end it is empty.
    pub fn next(&mut self, most: u64) -> Result<io::Result<&[u8]>> {
        let room = usize::try_from(most).unwrap_or(PIECE).min(PIECE);
        loop {
            still_wanted()?;
            if self.waits {
                match screen::poll_input(Some(self.file.as_fd()), STEP) {
                    Ok(false) => continue,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    // The read says what is wrong.
                    Ok(true) | Err(_) => {}
                }
            }
            return match self.file.read(&mut self.block[..room]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => Ok(Err(e)),
                Ok(count) => Ok(Ok(&self.block[..count])),
            };
        }
    }
    /// The next so many bytes, or what is left.
    pub fn all(&mut self, most: u64) -> Result<io::Result<Vec<u8>>> {
        let (mut data, mut left) = (Vec::new(), most);
        while left > 0 {
            match self.next(left)? {
                Err(e) => return Ok(Err(e)),
                Ok([]) => break,
                Ok(piece) => {
                    fits(data.len() + piece.len())?;
                    data.extend_from_slice(piece);
                    left -= piece.len() as u64;
                }
            }
        }
        Ok(Ok(data))
    }
}

fn is_fifo(path: &Path) -> bool {
    path.metadata().is_ok_and(|meta| meta.file_type().is_fifo())
}

/// Put text into a file. A FIFO that nobody reads waits until Ctrl-C.
pub(crate) fn write(path: &Path, data: Vec<u8>, ends: bool, syncs: bool) -> Result<io::Result<()>> {
    let name = path.to_owned();
    let run = move || {
        let mut options = OpenOptions::new();
        let options = match ends {
            true => options.append(true),
            false => options.write(true).truncate(true),
        };
        let mut file = options.create(true).open(name)?;
        file.write_all(&data)?;
        if syncs {
            file.sync_all()
        } else {
            Ok(())
        }
    };
    match is_fifo(path) {
        true => patient(path, true, run),
        false => Ok(run()),
    }
}

/// Do something with a FIFO that waits for a program at its other end. That is done beside the
/// editor, which looks for Ctrl-C meanwhile. Then it opens the other end itself for a moment, so
/// that the wait is over.
fn patient<T: Send + 'static>(
    path: &Path,
    writes: bool,
    run: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<io::Result<T>> {
    let (done, wait) = mpsc::channel();
    let started = std::thread::Builder::new().spawn(move || done.send(run()));
    if let Err(error) = started {
        return Ok(Err(error));
    }
    loop {
        match wait.recv_timeout(STEP) {
            Ok(result) => return Ok(result),
            Err(RecvTimeoutError::Disconnected) => {
                return Ok(Err(io::ErrorKind::BrokenPipe.into()));
            }
            Err(RecvTimeoutError::Timeout) if interrupted() => {
                let mut other = OpenOptions::new();
                other.read(writes).write(!writes);
                let _ = other.custom_flags(OpenFlags::NONBLOCK as i32).open(path);
                return Err(INTERRUPTED);
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}
