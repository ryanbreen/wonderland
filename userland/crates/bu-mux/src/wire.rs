//! What client and server say to each other through the socket: a length in four bytes, one byte
//! for what it is, and the rest.
use bu_sys::Termios;
use std::{
    fs::File,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    // From the client.
    Hello = b'H',
    /// What was typed.
    Input = b'I',
    Size = b'S',
    /// So many bytes of output are on the terminal.
    Shown = b'A',
    /// What a command asked to read, and its end, or that a file was written. An error comes with the end.
    Data = b'D',
    DataEnd = b'E',
    /// The client is back after it was stopped, or after its lock.
    Back = b'B',
    /// The terminal has the modes that it had before the client, or, with something in the body, not any more. Only a
    /// server that said `Direct` hears this.
    Returned = b'Y',
    // From the server.
    Welcome = b'W',
    /// The server has the terminal that the client gave it, and changes it from now on. An older server never says so, and
    /// then the client stays in the middle.
    Direct = b'G',
    /// Bytes for the terminal.
    Output = b'O',
    /// What a command printed.
    Print = b'P',
    PrintError = b'F',
    /// The client has a session now, and gives the server its terminal.
    Attach = b'T',
    /// Read a file, or standard input if it has no name.
    Read = b'R',
    /// Write a part of a file.
    Write = b'V',
    Stop = b'Z',
    /// Run a command with the terminal and come back.
    Lock = b'L',
    /// End, with a status and a message.
    Exit = b'X',
    /// Put a shell command in the place of the client.
    Exec = b'C',
    /// Hang up the parent of the client.
    HangUp = b'K',
}

const KINDS: [Kind; 21] = [
    Kind::Hello, Kind::Input, Kind::Size, Kind::Shown, Kind::Data, Kind::DataEnd, Kind::Back, Kind::Returned, Kind::Welcome, Kind::Direct, Kind::Output, Kind::Print,
    Kind::PrintError, Kind::Attach, Kind::Read, Kind::Write, Kind::Stop, Kind::Lock, Kind::Exit, Kind::Exec, Kind::HangUp,
];

/// No frame is longer, whatever the other side says.
const LONGEST: usize = 1 << 26;

pub fn frame(kind: Kind, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 5);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.push(kind as u8);
    out.extend_from_slice(body);
    out
}

pub fn send(mut to: impl Write, kind: Kind, body: &[u8]) -> io::Result<()> { to.write_all(&frame(kind, body)) }

/// Frames out of what has come.
#[derive(Default)]
pub struct Frames {
    bytes: Vec<u8>,
    at: usize,
}

impl Frames {
    /// Read once. 0 is the end.
    pub fn read(&mut self, mut from: impl Read) -> io::Result<usize> {
        let mut buffer = [0; 65536];
        let count = from.read(&mut buffer)?;
        self.bytes.extend_from_slice(&buffer[..count]);
        Ok(count)
    }

    /// Read once, and take the open file that comes with the first byte.
    pub fn read_with_file(&mut self, from: &UnixStream) -> io::Result<(usize, Option<File>)> {
        let mut buffer = [0; 65536];
        let (count, file) = bu_sys::passing::receive_file(from, &mut buffer)?;
        self.bytes.extend_from_slice(&buffer[..count]);
        Ok((count, file))
    }

    /// The next frame, if it is here, or an error if this is something else.
    pub fn next(&mut self) -> io::Result<Option<(Kind, Vec<u8>)>> {
        let rest = &self.bytes[self.at..];
        let Some((head, rest)) = rest.split_first_chunk::<5>() else {
            self.bytes.drain(..self.at);
            self.at = 0;
            return Ok(None);
        };
        let length = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind = KINDS.into_iter().find(|&kind| kind as u8 == head[4]);
        let Some(kind) = kind.filter(|_| length <= LONGEST) else { return Err(io::ErrorKind::InvalidData.into()) };
        if rest.len() < length { return Ok(None); }
        let body = rest[..length].to_vec();
        self.at += 5 + length;
        Ok(Some((kind, body)))
    }
}

/// Fields one after the other, each with its length.
#[derive(Default)]
pub struct Fields(pub Vec<u8>);

impl Fields {
    pub fn put(&mut self, field: &[u8]) {
        self.0.extend_from_slice(&(field.len() as u32).to_le_bytes());
        self.0.extend_from_slice(field);
    }
    pub fn number(&mut self, n: u32) { self.put(&n.to_le_bytes()); }
    /// The modes of a terminal, or an empty field.
    pub fn modes(&mut self, modes: Option<Termios>) {
        let Some(modes) = modes else { return self.put(b"") };
        let numbers = [modes.c_iflag, modes.c_oflag, modes.c_cflag, modes.c_lflag, modes.c_ispeed, modes.c_ospeed];
        let bytes: Vec<u8> = numbers.iter().flat_map(|number| number.to_le_bytes()).chain([modes.c_line]).chain(modes.c_cc).collect();
        self.put(&bytes);
    }
}

pub struct Taken<'a>(pub &'a [u8]);

impl<'a> Taken<'a> {
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let (length, rest) = self.0.split_first_chunk::<4>()?;
        let (field, rest) = rest.split_at_checked(u32::from_le_bytes(*length) as usize)?;
        self.0 = rest;
        Some(field)
    }
    pub fn text(&mut self) -> Option<String> { self.bytes().map(crate::text::from_bytes) }
    pub fn number(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.bytes()?.try_into().ok()?)) }
    /// The modes of a terminal, if they are there.
    pub fn modes(&mut self) -> Option<Termios> {
        let (numbers, rest) = self.bytes()?.split_first_chunk::<24>()?;
        let ([c_line], c_cc) = rest.split_first_chunk::<1>()?;
        let number = |at: usize| u32::from_le_bytes([numbers[at * 4], numbers[at * 4 + 1], numbers[at * 4 + 2], numbers[at * 4 + 3]]);
        Some(Termios { c_iflag: number(0), c_oflag: number(1), c_cflag: number(2), c_lflag: number(3), c_line: *c_line, c_cc: c_cc.try_into().ok()?, c_ispeed: number(4), c_ospeed: number(5) })
    }
}
