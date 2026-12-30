//! The JSON export, as the page of the format describes it:
//! <https://dev.yorhel.nl/ncdu/jsonfmt>. The order of the fields and the line breaks are those of
//! the reference's files.
use crate::item::{Item, Sink, DIRECTORY, ERROR, EXCLUDED, KERNEL_SYSTEM, OTHER_SYSTEM, SPECIAL};
use std::io::{self, Write};

/// The version of the reference whose files these are like.
pub const VERSION: &str = "1.22";

pub struct Exporter<W: Write> {
    out: W,
    time: u64,
    /// The first item writes the head of the file. A read that fails before it leaves nothing.
    is_begun: bool,
    /// The device of each folder that is open. What is in it says only another one.
    devices: Vec<u64>,
    extended: bool,
}

impl<W: Write> Exporter<W> {
    /// With `extended`, what an item says about its owner, mode, and time is kept.
    pub fn new(out: W, time: u64, extended: bool) -> Self {
        Self {
            out,
            time,
            is_begun: false,
            devices: Vec::new(),
            extended,
        }
    }
    pub fn finish(mut self) -> io::Result<()> {
        self.out.write_all(b"]")?;
        self.out.flush()
    }
    /// Give what is there, although more was to come.
    pub fn stop(mut self) -> io::Result<()> {
        self.out.flush()
    }

    fn string(&mut self, text: &[u8]) -> io::Result<()> {
        self.out.write_all(b"\"")?;
        let mut rest = text;
        while let Some(at) = rest
            .iter()
            .position(|b| matches!(b, 0..=31 | b'"' | b'\\' | 127))
        {
            self.out.write_all(&rest[..at])?;
            match rest[at] {
                b'\n' => self.out.write_all(br"\n")?,
                b'\r' => self.out.write_all(br"\r")?,
                b'\t' => self.out.write_all(br"\t")?,
                8 => self.out.write_all(br"\b")?,
                12 => self.out.write_all(br"\f")?,
                b @ (b'"' | b'\\') => self.out.write_all(&[b'\\', b])?,
                b => write!(self.out, r"\u{b:04x}")?,
            }
            rest = &rest[at + 1..];
        }
        self.out.write_all(rest)?;
        self.out.write_all(b"\"")
    }
    fn number(&mut self, name: &str, value: u64) -> io::Result<()> {
        write!(self.out, ",\"{name}\":{value}")
    }
}

impl<W: Write> Sink for Exporter<W> {
    fn item(&mut self, item: &Item) -> io::Result<()> {
        let folder = item.flags & DIRECTORY != 0;
        if !std::mem::replace(&mut self.is_begun, true) {
            let head = r#"[1,2,{"progname":"ncdu","progver":""#;
            write!(self.out, r#"{head}{VERSION}","timestamp":{}}}"#, self.time)?;
        }
        self.out.write_all(match folder {
            true => b",\n[{\"name\":",
            false => b",\n{\"name\":",
        })?;
        self.string(item.name)?;
        for (name, value) in [("asize", item.size), ("dsize", item.disk)] {
            if value != 0 {
                self.number(name, value)?;
            }
        }
        // An import that names no device has 0.
        if self.devices.last().copied().unwrap_or(0) != item.device {
            self.number("dev", item.device)?;
        }
        if folder {
            self.devices.push(item.device);
        }
        if let Some(more) = item.extended.filter(|_| self.extended) {
            for (name, value) in [("uid", more.uid), ("gid", more.gid), ("mode", more.mode)] {
                self.number(name, value.into())?;
            }
            write!(self.out, ",\"mtime\":{}", more.mtime)?;
        }
        if item.is_linked() {
            self.number("ino", item.inode)?;
            self.out.write_all(br#","hlnkc":true"#)?;
            if item.links > 1 {
                self.number("nlink", item.links)?;
            }
        }
        for (flag, text) in [
            (ERROR, &br#","read_error":true"#[..]),
            (EXCLUDED, br#","excluded":"pattern""#),
            (OTHER_SYSTEM, br#","excluded":"otherfs""#),
            (KERNEL_SYSTEM, br#","excluded":"kernfs""#),
            (SPECIAL, br#","notreg":true"#),
        ] {
            if item.flags & flag != 0 {
                self.out.write_all(text)?;
            }
        }
        self.out.write_all(b"}")
    }
    fn leave(&mut self) -> io::Result<()> {
        self.devices.pop();
        self.out.write_all(b"]")
    }
}
