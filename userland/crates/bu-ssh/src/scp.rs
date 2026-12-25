//! The protocol of scp: a program on the server, `scp -f` or `scp -t`, talks through
//! the channel. Each side answers a line or a file with a zero byte, or with 1 or
//! 2 and a line that says what is wrong.
use super::{Error, Result, Session};
use std::io::{Read, Write};

/// What the server said is wrong, or why the session ended.
#[derive(Debug)]
pub enum Failed {
    Ssh(Error),
    Said(Vec<u8>),
}
impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        Self::Ssh(error)
    }
}
type Done<T> = std::result::Result<T, Failed>;
const WRONG: Error = Error::Wrong("something that is not from scp");
/// The most that a line can have.
const LINE: usize = 64 << 10;

/// A word for the shell of the server that stands for this path, and that scp does not
/// take for an option. In csh, a `!` calls back an earlier command even between quotes,
/// but not behind a backslash.
fn word(path: &[u8]) -> Vec<u8> {
    let mut word = match path.first() {
        Some(b'-') => b"'./".to_vec(),
        _ => b"'".to_vec(),
    };
    for b in path {
        match b {
            b'\'' | b'!' => word.extend([b"'\\", &[*b][..], b"'"].concat()),
            b => word.push(*b),
        }
    }
    word.push(b'\'');
    word
}

fn line<S: Read + Write>(session: &mut Session<S>) -> Result<Vec<u8>> {
    let mut size = 1;
    loop {
        let there = session.wait(size)?;
        if let Some(end) = there.iter().position(|b| *b == b'\n') {
            let line = there[..end].to_vec();
            session.done(end + 1)?;
            return Ok(line);
        }
        match there.len() {
            n if n < size => return Err(Error::Cut),
            LINE.. => return Err(WRONG),
            n => size = n + 1,
        }
    }
}
/// The answer to what this side sent.
fn answer<S: Read + Write>(session: &mut Session<S>) -> Done<()> {
    let first = session.wait(1)?.first().copied();
    match first {
        Some(0) => Ok(session.done(1)?),
        Some(1 | 2) => Err(Failed::Said(line(session)?[1..].to_vec())),
        Some(_) => Err(WRONG.into()),
        // The program did not start, as when it is not there.
        None => Err(Failed::Said(session.said().to_vec())),
    }
}

/// A file on its way here.
pub struct Download<'a, S> {
    session: &'a mut Session<S>,
    pub size: u64,
    pub mode: u32,
    left: u64,
}
/// Ask for a file.
pub fn download<'a, S: Read + Write>(
    session: &'a mut Session<S>,
    path: &[u8],
) -> Done<Download<'a, S>> {
    session.exec(&[b"scp -f ", &word(path)[..]].concat())?;
    session.write(&[0])?;
    if session.wait(1)?.is_empty() {
        return Err(Failed::Said(session.said().to_vec()));
    }
    let line = line(session)?;
    match line.first() {
        Some(1 | 2) => Err(Failed::Said(line[1..].to_vec())),
        Some(b'C') => {
            // The name can have any bytes.
            let mut words = line[1..].splitn(3, |b| *b == b' ');
            let mut word = || std::str::from_utf8(words.next()?).ok();
            let mode = word().and_then(|word| u32::from_str_radix(word, 8).ok());
            let size = word().and_then(|word| word.parse::<u64>().ok());
            let (mode, size) = mode.zip(size).ok_or(WRONG)?;
            session.write(&[0])?;
            Ok(Download {
                session,
                size,
                mode,
                left: size,
            })
        }
        // A directory comes only when one asks for it.
        _ => Err(WRONG.into()),
    }
}
impl<S: Read + Write> Download<'_, S> {
    /// The next bytes, or none at the end.
    pub fn piece(&mut self) -> Result<Vec<u8>> {
        if self.left == 0 {
            return Ok(Vec::new());
        }
        let there = self.session.wait(1)?;
        if there.is_empty() {
            return Err(Error::Cut);
        }
        let size = there
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let bytes = there[..size].to_vec();
        self.session.done(size)?;
        self.left -= size as u64;
        Ok(bytes)
    }
    /// The whole file came, or what is left of it is of no interest.
    pub fn close(self) -> Done<()> {
        if self.left == 0 {
            let whole = answer(self.session);
            self.session.write(&[0])?;
            whole?;
        }
        Ok(self.session.close()?)
    }
}

/// A file on its way to the server.
pub struct Upload<'a, S> {
    session: &'a mut Session<S>,
    left: u64,
}
/// Begin to send a file of a size that is known.
pub fn upload<'a, S: Read + Write>(
    session: &'a mut Session<S>,
    path: &[u8],
    mode: u32,
    size: u64,
) -> Done<Upload<'a, S>> {
    session.exec(&[b"scp -t ", &word(path)[..]].concat())?;
    answer(session)?;
    let name = path.rsplit(|b| *b == b'/').next().unwrap_or(path);
    // A line has one name. The one in the command counts when it is a file.
    let name = name.split(|b| *b == b'\n').next().unwrap_or(name);
    let head = format!("C{:04o} {size} ", mode & 0o7777);
    session.write(&[head.as_bytes(), name, b"\n"].concat())?;
    answer(session)?;
    Ok(Upload {
        session,
        left: size,
    })
}
impl<S: Read + Write> Upload<'_, S> {
    /// Send more of the file. What is beyond its size stays here.
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let size = usize::try_from(self.left).unwrap_or(usize::MAX);
        let bytes = &bytes[..size.min(bytes.len())];
        self.left -= bytes.len() as u64;
        self.session.write(bytes)
    }
    pub fn flush(&mut self) -> Result<()> {
        self.session.flush()
    }
    /// Whether the server has all of the file.
    pub fn close(self) -> Done<()> {
        if self.left != 0 {
            // The program would wait for the rest.
            self.session.close()?;
            return Err(Error::Cut.into());
        }
        self.session.write(&[0])?;
        let whole = answer(self.session);
        self.session.finish()?;
        self.session.close()?;
        whole
    }
}

#[test]
fn words_for_a_shell() {
    assert_eq!(word(b"a b$c"), b"'a b$c'");
    assert_eq!(word(b"it's"), b"'it'\\''s'");
    assert_eq!(word(b"a!b"), b"'a'\\!'b'");
    assert_eq!(word(b"-r"), b"'./-r'");
}
