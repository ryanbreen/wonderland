//! The protocol of scp: a program on the server, `scp -f` or `scp -t`, talks through
//! the channel. Each side answers a line or a file with a zero byte, or with 1 or
//! 2 and a line that says what is wrong.
use super::{sftp::Carrier, Error, Result, Session};
use std::io::{Read, Write};

/// What one side says about what comes next.
#[derive(Debug, PartialEq, Eq)]
pub enum Record {
    /// The bytes of the file follow once the other side has answered.
    File {
        mode: u32,
        size: u64,
        name: Vec<u8>,
    },
    /// All up to its `End` is in this folder.
    Folder {
        mode: u32,
        name: Vec<u8>,
    },
    End,
    /// The seconds of what follows.
    Times {
        modified: u64,
        accessed: u64,
    },
    /// Something is wrong with one file, or with all of it.
    Warning(Vec<u8>),
    Fatal(Vec<u8>),
}
impl Record {
    /// The meaning of a line, or what is wrong with it. No name leads to another folder.
    pub fn read(line: &[u8]) -> std::result::Result<Self, String> {
        let wrong = |what: &str| Err(format!("protocol error: {what}"));
        let Some((kind, mut rest)) = line.split_first() else {
            return wrong("unexpected <newline>");
        };
        match kind {
            1 => return Ok(Self::Warning(rest.to_vec())),
            2 => return Ok(Self::Fatal(rest.to_vec())),
            b'E' => return Ok(Self::End),
            b'T' => {
                let mut times = [0; 2];
                for (time, name) in times.iter_mut().zip(["mtime", "atime"]) {
                    // The parts of a second say nothing: they are 0.
                    for part in ["sec", "usec"] {
                        let (number, left) = decimal(rest);
                        let Some(number) = number else {
                            return wrong(&format!("{name}.{part} not present"));
                        };
                        rest = match left {
                            [b' ', left @ ..] => left,
                            [] if (name, part) == ("atime", "usec") => left,
                            _ => return wrong(&format!("{name}.{part} not delimited")),
                        };
                        if part == "sec" {
                            *time = number.ok_or("protocol error: time out of range")?;
                        }
                    }
                }
                let [modified, accessed] = times;
                return Ok(Self::Times { modified, accessed });
            }
            b'C' | b'D' => {}
            // The server's shell, or ssh, can say something else.
            _ => return Err(String::from_utf8_lossy(line).into_owned()),
        }
        let digits = rest
            .get(..4)
            .filter(|digits| digits.iter().all(|b| (b'0'..b'8').contains(b)));
        let Some(digits) = digits else {
            return wrong("bad mode");
        };
        let mode = digits
            .iter()
            .fold(0, |mode, b| mode * 8 + u32::from(b - b'0'));
        let Some(rest) = rest[4..].strip_prefix(b" ") else {
            return wrong("mode not delimited");
        };
        let (size, rest) = decimal(rest);
        let Some(size) = size else {
            return wrong("size not present");
        };
        let Some(size) = size.filter(|size| i64::try_from(*size).is_ok()) else {
            return wrong("size out of range");
        };
        let Some(name) = rest.strip_prefix(b" ") else {
            return wrong("size not delimited");
        };
        // The other side names a folder . when the user asked for what is in it.
        let same = *kind == b'D' && name == b".";
        let odd = matches!(name, b"" | b"." | b"..") || name.contains(&b'/') || name.contains(&0);
        if odd && !same {
            let name = String::from_utf8_lossy(name);
            return Err(format!("error: unexpected filename: {name}"));
        }
        let name = name.to_vec();
        Ok(match kind {
            b'C' => Self::File { mode, size, name },
            _ => Self::Folder { mode, name },
        })
    }
    pub fn line(&self) -> Vec<u8> {
        let named = |head: String, name: &[u8]| {
            let mut line = head.into_bytes();
            for b in name {
                match b {
                    // A line has one name.
                    b'\n' => line.extend(b"\\^J"),
                    b => line.push(*b),
                }
            }
            line
        };
        let mut line = match self {
            Self::File { mode, size, name } => named(format!("C{mode:04o} {size} "), name),
            Self::Folder { mode, name } => named(format!("D{mode:04o} 0 "), name),
            Self::End => b"E".to_vec(),
            Self::Times { modified, accessed } => format!("T{modified} 0 {accessed} 0").into(),
            Self::Warning(text) => [&[1], &text[..]].concat(),
            Self::Fatal(text) => [&[2], &text[..]].concat(),
        };
        line.push(b'\n');
        line
    }
}
/// A number, or that it is too large, and what is behind it.
fn decimal(text: &[u8]) -> (Option<Option<u64>>, &[u8]) {
    let end = text.iter().position(|b| !b.is_ascii_digit());
    let (digits, rest) = text.split_at(end.unwrap_or(text.len()));
    let number = std::str::from_utf8(digits)
        .ok()
        .filter(|digits| !digits.is_empty());
    (number.map(|digits| digits.parse().ok()), rest)
}
/// What a side answers.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    /// Not this one.
    No(Vec<u8>),
    /// Nothing more. The text can come from the server's shell.
    Fatal(Vec<u8>),
}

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

/// The next line without its end, or nothing if nothing more comes.
pub fn line(peer: &mut impl Carrier) -> Result<Option<Vec<u8>>> {
    let mut size = 1;
    loop {
        let there = peer.wait(size)?;
        if let Some(end) = there.iter().position(|b| *b == b'\n') {
            let line = there[..end].to_vec();
            peer.done(end + 1)?;
            return Ok(Some(line));
        }
        match there.len() {
            0 => return Ok(None),
            n if n < size => return Err(Error::Cut),
            LINE.. => return Err(WRONG),
            n => size = n + 1,
        }
    }
}
/// The answer to what this side sent, or nothing if the other side has ended.
pub fn answer(peer: &mut impl Carrier) -> Result<Option<Answer>> {
    let Some(first) = peer.wait(1)?.first().copied() else {
        return Ok(None);
    };
    if first == 0 {
        peer.done(1)?;
        return Ok(Some(Answer::Yes));
    }
    let line = line(peer)?.unwrap_or_default();
    Ok(Some(match first {
        1 => Answer::No(line[1..].to_vec()),
        2 => Answer::Fatal(line[1..].to_vec()),
        _ => Answer::Fatal(line),
    }))
}
/// The same for a transfer that ends with the first thing that is wrong.
fn yes<S: Read + Write>(session: &mut Session<S>) -> Done<()> {
    match answer(session)? {
        Some(Answer::Yes) => Ok(()),
        Some(Answer::No(text) | Answer::Fatal(text)) => Err(Failed::Said(text)),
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
    let Some(line) = line(session)? else {
        return Err(Failed::Said(session.said().to_vec()));
    };
    match Record::read(&line) {
        Ok(Record::Warning(text) | Record::Fatal(text)) => Err(Failed::Said(text)),
        Ok(Record::File { mode, size, .. }) => {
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
            let whole = yes(self.session);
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
    yes(session)?;
    let name = path.rsplit(|b| *b == b'/').next().unwrap_or(path).to_vec();
    let mode = mode & 0o7777;
    session.write(&Record::File { mode, size, name }.line())?;
    yes(session)?;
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
        let whole = yes(self.session);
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
#[test]
fn a_line_says_what_comes_or_what_is_wrong() {
    let file = |mode, size, name: &[u8]| Record::File {
        mode,
        size,
        name: name.to_vec(),
    };
    let times = Record::Times {
        modified: 5,
        accessed: 7,
    };
    let folder = Record::Folder {
        mode: 0o1777,
        name: b"d".to_vec(),
    };
    let same = Record::Folder {
        mode: 0o755,
        name: b".".to_vec(),
    };
    for (line, record) in [
        (&b"C0644 1 a  b "[..], file(0o644, 1, b"a  b ")),
        (b"T5 0 7 0", times),
        (b"D1777 0 d", folder),
        (b"D0755 0 .", same),
        (b"E", Record::End),
        (b"\x01x", Record::Warning(b"x".to_vec())),
    ] {
        assert_eq!(record.line(), [line, b"\n"].concat());
        assert_eq!(Record::read(line), Ok(record));
    }
    assert_eq!(file(0o600, 0, b"a\nb").line(), b"C0600 0 a\\^Jb\n");
    // These are the words of OpenSSH 10.0.
    for (line, wrong) in [
        ("", "protocol error: unexpected <newline>"),
        ("Welcome", "Welcome"),
        ("C644 1 x", "protocol error: bad mode"),
        ("C06444 1 x", "protocol error: mode not delimited"),
        ("C0644 -1 x", "protocol error: size not present"),
        ("C0644 1x x", "protocol error: size not delimited"),
        (
            "C0644 99999999999999999999 x",
            "protocol error: size out of range",
        ),
        ("C0644 1 ../x", "error: unexpected filename: ../x"),
        ("C0644 1 .", "error: unexpected filename: ."),
        ("D0755 0 ..", "error: unexpected filename: .."),
        ("C0644 1 ", "error: unexpected filename: "),
        ("T5 0 6", "protocol error: atime.sec not delimited"),
        ("T-5 0 6 0", "protocol error: mtime.sec not present"),
    ] {
        assert_eq!(
            Record::read(line.as_bytes()),
            Err(wrong.to_owned()),
            "{line}"
        );
    }
}
