//! The connection of a client, with TLS or without, and what it may send: a line of a command,
//! and a message up to the period that ends it.
use crate::message::is_field;
use bu_tls::{
    server::{Failure, Server, Site, Sites},
    Version,
};
use std::{
    io::{self, BufRead, Read, Write},
    os::fd::{AsFd, BorrowedFd},
    rc::Rc,
    time::{Duration, Instant},
};

/// What a connection reads from.
pub trait Input: Read + AsFd {}
impl<T: Read + AsFd> Input for T {}

/// The certificate of this host, whatever name the client asks for.
pub struct Own(pub Rc<Site>);
impl Sites for Own {
    fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
        Some(Rc::clone(&self.0))
    }
}

pub struct Link {
    input: Box<dyn Input>,
    output: Box<dyn Write>,
    tls: Option<(Server, Rc<Own>)>,
    /// What came and was not read yet.
    plain: Vec<u8>,
    at: usize,
    /// What waits until the client has nothing more to say.
    out: Vec<u8>,
    /// How long to wait for the next bytes, and until when in all.
    pub limit: Duration,
    pub end: Instant,
}

const PART: usize = 1 << 16;

impl Link {
    pub fn new(input: Box<dyn Input>, output: Box<dyn Write>) -> Self {
        Self {
            input,
            output,
            tls: None,
            plain: Vec::new(),
            at: 0,
            out: Vec::new(),
            limit: Duration::from_secs(300),
            end: Instant::now() + Duration::from_secs(3600),
        }
    }

    pub fn is_secure(&self) -> bool {
        self.tls.is_some()
    }

    /// The version of TLS, and the suite.
    pub fn agreed(&self) -> Option<(&'static str, &'static str)> {
        let agreed = &self.tls.as_ref()?.0.agreed;
        let version = match agreed.version? {
            Version::Tls13 => "TLSv1.3",
            Version::Tls12 => "TLSv1.2",
            _ => return None,
        };
        Some((version, agreed.suite()?))
    }

    /// Whether the client said more than what was read.
    pub fn is_ahead(&self) -> bool {
        self.at < self.plain.len()
    }

    /// Start TLS, which the client begins.
    pub fn secure(&mut self, own: Rc<Own>) -> io::Result<()> {
        self.flush()?;
        self.tls = Some((Server::default(), own));
        while self.tls.as_ref().is_some_and(|(server, _)| !server.is_open()) {
            if !self.take()? {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        Ok(())
    }

    fn wait(&self) -> io::Result<()> {
        let end = (Instant::now() + self.limit).min(self.end);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let left = i32::try_from(left.as_millis().max(1)).unwrap_or(i32::MAX);
            let input: BorrowedFd<'_> = self.input.as_fd();
            match bu_sys::terminal::poll_inputs(&[input], left) {
                Ok(ready) if ready[0] => return Ok(()),
                Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                _ => {}
            }
        }
    }

    /// Take the next bytes of the client. False at the end of what it sends.
    fn take(&mut self) -> io::Result<bool> {
        self.wait()?;
        self.plain.resize(PART, 0);
        self.at = PART;
        let size = loop {
            match self.input.read(&mut self.plain) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                size => break size?,
            }
        };
        let Some((server, own)) = &mut self.tls else {
            self.plain.truncate(size);
            self.at = 0;
            return Ok(size > 0);
        };
        let taken = server.take(&self.plain[..size], own.as_ref());
        self.output.write_all(&std::mem::take(&mut server.out))?;
        self.plain = std::mem::take(&mut server.plain);
        self.at = 0;
        match taken {
            Ok(()) => Ok(size > 0 && !server.is_over() || !self.plain.is_empty()),
            Err(Failure(_, why)) => Err(io::Error::new(io::ErrorKind::InvalidData, why)),
        }
    }

    /// Say that nothing more comes.
    pub fn close(&mut self) {
        let _ = self.flush();
        if let Some((server, _)) = &mut self.tls {
            server.close();
            let _ = self.output.write_all(&server.out);
        }
    }
}

impl Read for Link {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let size = self.fill_buf()?.read(out)?;
        self.consume(size);
        Ok(size)
    }
}
impl BufRead for Link {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        while !self.is_ahead() {
            // A client can send several commands at once, and gets the answers to them at once.
            self.flush()?;
            if !self.take()? {
                break;
            }
        }
        Ok(&self.plain[self.at..])
    }
    fn consume(&mut self, size: usize) {
        self.at += size;
    }
}
impl Write for Link {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.out.extend_from_slice(data);
        if self.out.len() > PART {
            self.flush()?;
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        let out = std::mem::take(&mut self.out);
        if out.is_empty() {
            return Ok(());
        }
        match &mut self.tls {
            None => self.output.write_all(&out)?,
            Some((server, _)) => {
                server.send(&out, 16384)?;
                self.output.write_all(&std::mem::take(&mut server.out))?;
            }
        }
        self.output.flush()
    }
}

/// What ends a line in the wrong way. Two servers that read such an end differently can be
/// told two different messages by one text.
#[derive(Debug, PartialEq, Eq)]
pub enum Odd {
    /// A line feed without a carriage return.
    Feed,
    Return,
}
#[derive(Debug)]
pub enum Trouble {
    Odd(Odd),
    /// The end came too early, or the connection failed.
    Gone(io::Error),
}
impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Self {
        Self::Gone(e)
    }
}

/// Read a line, or the first `most` bytes of one, into `line`, without its end. The answer says
/// whether the end was there. A program of this host may end its lines with a line feed alone.
pub fn line(
    input: &mut impl BufRead,
    strict: bool,
    most: usize,
    line: &mut Vec<u8>,
) -> Result<bool, Trouble> {
    line.clear();
    let mut limit = most as u64;
    loop {
        let size = input.by_ref().take(limit).read_until(b'\n', line)?;
        if size == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        let ended = line.last() == Some(&b'\n');
        // The byte behind a carriage return says what it is.
        if !ended && line.len() < most || line.last() == Some(&b'\r') {
            limit = most.saturating_sub(line.len()).max(1) as u64;
            if line.len() > most {
                return Err(Trouble::Odd(Odd::Return));
            }
            continue;
        }
        if ended {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            } else if strict {
                return Err(Trouble::Odd(Odd::Feed));
            }
        }
        if strict && line.contains(&b'\r') {
            return Err(Trouble::Odd(Odd::Return));
        }
        return Ok(ended);
    }
}

/// The largest header.
const HEADER: usize = 1 << 16;
/// How much of a line without an end is held at once.
const PIECE: usize = 1 << 16;

/// A message as the client sends it.
pub struct Body<'a, R> {
    input: &'a mut R,
    strict: bool,
    /// Whether the last piece ended its line.
    whole: bool,
    pub done: bool,
}
impl<'a, R: BufRead> Body<'a, R> {
    pub fn new(input: &'a mut R, strict: bool) -> Self {
        Self {
            input,
            strict,
            whole: true,
            done: false,
        }
    }

    /// Read the next line, or a piece of it, with the line feed at its end. False when the
    /// message is over.
    pub fn next(&mut self, text: &mut Vec<u8>) -> Result<bool, Trouble> {
        if self.done {
            return Ok(false);
        }
        let start = self.whole;
        self.whole = line(self.input, self.strict, PIECE, text)?;
        if start && text.first() == Some(&b'.') {
            if self.whole && text.len() == 1 {
                self.done = true;
                return Ok(false);
            }
            text.remove(0);
        }
        if self.whole {
            text.push(b'\n');
        }
        Ok(true)
    }

    /// The header, and the line that ends it. None if it is too large.
    pub fn header(&mut self) -> Result<Option<Vec<u8>>, Trouble> {
        let mut all = Vec::new();
        let mut text = Vec::new();
        while self.next(&mut text)? {
            let first = all.is_empty();
            all.extend_from_slice(&text);
            let field = !first && matches!(text[..], [b' ' | b'\t', ..]) || is_field(&text);
            if text == b"\n" || !field && !(first && text.starts_with(b"From ")) {
                break;
            }
            if all.len() > HEADER {
                return Ok(None);
            }
        }
        Ok(Some(all))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &[u8], strict: bool) -> Result<Vec<u8>, String> {
        // Small parts, as a network brings them.
        let mut input = io::BufReader::with_capacity(3, text);
        let mut body = Body::new(&mut input, strict);
        let mut out = Vec::new();
        let mut part = Vec::new();
        loop {
            match body.next(&mut part) {
                Ok(true) => out.extend_from_slice(&part),
                Ok(false) => return Ok(out),
                Err(Trouble::Odd(odd)) => return Err(format!("{odd:?}")),
                Err(Trouble::Gone(e)) => return Err(e.kind().to_string()),
            }
        }
    }

    #[test]
    fn only_one_end_ends_a_message() {
        let ok = |text: &str| Ok(text.as_bytes().to_vec());
        assert_eq!(read(b"a\r\n..b\r\n.c\r\n\r\n.\r\nQUIT\r\n", true), ok("a\n.b\nc\n\n"));
        assert_eq!(read(b".\r\n", true), ok(""));
        assert_eq!(read(b"a\n.\r\n", true), Err("Feed".into()));
        assert_eq!(read(b"a\r\n.\n", true), Err("Feed".into()));
        assert_eq!(read(b"a\r.\r\n.\r\n", true), Err("Return".into()));
        assert_eq!(read(b"a\r\r\n.\r\n", true), Err("Return".into()));
        assert_eq!(read(b"a\r\n", true), Err("unexpected end of file".into()));
        assert_eq!(read(b"a\n.b\n.\n", false), ok("a\nb\n"));
        // The end of a piece is no place for tricks either.
        for at in PIECE - 2..=PIECE + 2 {
            let long = vec![b'x'; at];
            let whole = [&long[..], b"\r\ny\r\n.\r\n"].concat();
            assert_eq!(read(&whole, true).unwrap(), [&long[..], b"\ny\n"].concat());
            let odd = [&long[..], b"\ry\r\n.\r\n"].concat();
            assert_eq!(read(&odd, true), Err("Return".into()), "{at}");
        }
    }
}
