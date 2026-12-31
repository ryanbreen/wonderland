//! A message in a file, from which each recipient gets a copy.
use crate::{message, relay::data_line};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
    time::SystemTime,
};

pub struct Saved {
    file: File,
    /// Whether it has bytes above 127.
    pub eight: bool,
    pub size: u64,
}

impl Saved {
    /// Save what `write` makes in a file without a name.
    pub fn new(
        environment: bool,
        write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let folder = if environment {
            std::env::temp_dir()
        } else {
            PathBuf::from("/tmp")
        };
        // Not every clock moves on between two of them.
        static GIVEN: AtomicU32 = AtomicU32::new(0);
        let count = GIVEN.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!("sendmail.{}.{stamp:x}.{count}", std::process::id()));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        fs::remove_file(path)?;
        let mut out = Counting {
            out: BufWriter::new(&file),
            eight: false,
            size: 0,
        };
        write(&mut out)?;
        out.flush()?;
        let (eight, size) = (out.eight, out.size);
        drop(out);
        Ok(Self { file, eight, size })
    }

    /// A message that is in a file already.
    pub fn open(file: File) -> io::Result<Self> {
        let mut found = Self {
            file,
            eight: false,
            size: 0,
        };
        let mut text = found.text()?;
        let (mut eight, mut size) = (false, 0);
        loop {
            let part = text.fill_buf()?;
            if part.is_empty() {
                break;
            }
            let count = part.len();
            eight |= !part.is_ascii();
            size += count as u64;
            text.consume(count);
        }
        drop(text);
        (found.eight, found.size) = (eight, size);
        Ok(found)
    }

    #[cfg(test)]
    pub fn from(text: &[u8]) -> io::Result<Self> {
        Self::new(true, |out| out.write_all(text))
    }

    /// A message that cannot be read.
    #[cfg(test)]
    pub fn broken(file: File) -> Self {
        Self {
            file,
            eight: false,
            size: 0,
        }
    }

    pub fn into_file(self) -> File {
        self.file
    }

    pub fn text(&mut self) -> io::Result<BufReader<&File>> {
        self.file.rewind()?;
        Ok(BufReader::new(&self.file))
    }

    /// Write what follows the first bytes.
    pub fn rest(&mut self, start: u64, out: &mut dyn Write) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(start))?;
        io::copy(&mut BufReader::new(&self.file), out).map(drop)
    }

    /// Write the message as SMTP has it, or only its header.
    pub fn send(&mut self, out: &mut dyn Write, whole: bool) -> io::Result<()> {
        let mut text = self.text()?;
        let mut continued = false;
        while let Some(line) = message::line(&mut text, true, &mut continued, 998)? {
            if line.is_empty() && !whole {
                break;
            }
            data_line(out, &line)?;
        }
        Ok(())
    }

    /// Write the lines as they are, or only those of the header.
    pub fn copy(&mut self, out: &mut dyn Write, whole: bool) -> io::Result<()> {
        let mut text = self.text()?;
        if whole {
            return io::copy(&mut text, out).map(drop);
        }
        let mut line = Vec::new();
        while text.read_until(b'\n', &mut line)? > 1 {
            out.write_all(&line)?;
            line.clear();
        }
        Ok(())
    }
}

struct Counting<'a> {
    out: BufWriter<&'a File>,
    eight: bool,
    size: u64,
}
impl Write for Counting<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.out.write_all(data)?;
        self.eight |= !data.is_ascii();
        self.size += data.len() as u64;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
