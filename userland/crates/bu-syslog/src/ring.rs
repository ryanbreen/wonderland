//! The log that `syslogd -C` keeps for logread: a file of fixed size that
//! holds the newest lines. One syslogd writes it, and needs no lock: it says
//! how far it is about to write, writes, and then says that it has. A reader
//! drops whatever was overwritten while it read.
//!
//! The file starts with `MAGIC` and three little-endian 64-bit numbers: the
//! size of the ring that follows, how many bytes the writer has set out to
//! write since it made the file, and how many it has written.
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub const PATH: &str = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
    "/var/run/syslogd.buffer"
} else {
    "/run/syslogd.buffer"
};
const MAGIC: &[u8; 8] = b"WLOGRNG1";
const STARTED: u64 = 16;
const WRITTEN: u64 = 24;
const HEADER: u64 = 32;

pub struct Writer {
    file: File,
    size: u64,
    written: u64,
}

impl Writer {
    /// Make an empty buffer that takes the place of an older one.
    pub fn create(path: &Path, size: u64) -> io::Result<Self> {
        let new = path.with_extension("new");
        match fs::remove_file(&new) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => (),
        }
        // The log may name what only the system's group should know.
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o640)
            .open(&new)?;
        file.set_len(HEADER + size)?;
        file.write_all_at(MAGIC, 0)?;
        file.write_all_at(&size.to_le_bytes(), 8)?;
        fs::rename(&new, path)?;
        Ok(Self {
            file,
            size,
            written: 0,
        })
    }

    /// Add one line, which ends in a newline.
    pub fn push(&mut self, line: &[u8]) -> io::Result<()> {
        // At least one whole line always fits.
        let most = (self.size / 2) as usize;
        let cut;
        let line = if line.len() > most {
            cut = [&line[..most - 1], b"\n"].concat();
            &cut
        } else {
            line
        };
        let end = self.written + line.len() as u64;
        self.file.write_all_at(&end.to_le_bytes(), STARTED)?;
        let at = self.written % self.size;
        let (first, rest) = line.split_at(line.len().min((self.size - at) as usize));
        self.file.write_all_at(first, HEADER + at)?;
        self.file.write_all_at(rest, HEADER)?;
        self.file.write_all_at(&end.to_le_bytes(), WRITTEN)?;
        self.written = end;
        Ok(())
    }
}

pub struct Reader {
    path: PathBuf,
    file: File,
    size: u64,
    at: u64,
}

fn word(file: &File, at: u64) -> io::Result<u64> {
    let mut bytes = [0; 8];
    file.read_exact_at(&mut bytes, at)?;
    Ok(u64::from_le_bytes(bytes))
}

impl Reader {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut magic = [0; 8];
        file.read_exact_at(&mut magic, 0)?;
        let size = word(&file, 8)?;
        if &magic != MAGIC || size == 0 || file.metadata()?.len().checked_sub(HEADER) != Some(size)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self {
            path: path.to_owned(),
            file,
            size,
            at: 0,
        })
    }

    /// Pass over what is there now.
    pub fn skip(&mut self) -> io::Result<()> {
        self.at = word(&self.file, WRITTEN)?;
        Ok(())
    }

    /// The whole lines added since the last read that the buffer still has.
    pub fn read(&mut self) -> io::Result<Vec<u8>> {
        let end = word(&self.file, WRITTEN)?;
        let start = self.at.max(end.saturating_sub(self.size)).min(end);
        let mut lines = vec![0; (end - start) as usize];
        let at = start % self.size;
        let split = lines.len().min((self.size - at) as usize);
        let (first, rest) = lines.split_at_mut(split);
        self.file.read_exact_at(first, HEADER + at)?;
        self.file.read_exact_at(rest, HEADER)?;
        // A writer may have come round to the oldest of these meanwhile.
        let oldest = word(&self.file, STARTED)?.saturating_sub(self.size);
        if oldest > start {
            lines.drain(..((oldest - start) as usize).min(lines.len()));
        }
        if start.max(oldest) > self.at {
            // Older lines are gone, and maybe the start of this one.
            let whole = lines.iter().position(|&b| b == b'\n');
            lines.drain(..whole.map_or(lines.len(), |at| at + 1));
        }
        self.at = end;
        Ok(lines)
    }

    /// Go on with the buffer of a syslogd that started since.
    pub fn renew(&mut self) -> io::Result<()> {
        let old = self.file.metadata()?;
        match fs::metadata(&self.path) {
            Ok(new) if (new.dev(), new.ino()) != (old.dev(), old.ino()) => {
                *self = Self::open(&self.path)?;
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_whole_lines() {
        let path = std::env::temp_dir().join(format!("ring-{}", std::process::id()));
        let mut log = Writer::create(&path, 64).unwrap();
        let mut reader = Reader::open(&path).unwrap();
        assert_eq!(reader.read().unwrap(), b"");
        log.push(b"one\n").unwrap();
        log.push(b"two\n").unwrap();
        assert_eq!(reader.read().unwrap(), b"one\ntwo\n");
        assert_eq!(reader.read().unwrap(), b"");
        for n in 10..40 {
            log.push(format!("line {n}\n").as_bytes()).unwrap();
        }
        // 64 bytes hold eight lines of eight, less the one that may be cut.
        let newest: String = (33..40).map(|n| format!("line {n}\n")).collect();
        assert_eq!(reader.read().unwrap(), newest.as_bytes());
        assert_eq!(
            Reader::open(&path).unwrap().read().unwrap(),
            newest.as_bytes()
        );

        log.push(&[b'x'; 100]).unwrap();
        let long = reader.read().unwrap();
        assert_eq!((long.len(), long.last()), (32, Some(&b'\n')));

        let mut log = Writer::create(&path, 64).unwrap();
        log.push(b"again\n").unwrap();
        assert_eq!(reader.read().unwrap(), b"");
        reader.renew().unwrap();
        assert_eq!(reader.read().unwrap(), b"again\n");
        fs::write(&path, b"something else").unwrap();
        assert!(Reader::open(&path).is_err());
        fs::remove_file(path).unwrap();
    }
}
