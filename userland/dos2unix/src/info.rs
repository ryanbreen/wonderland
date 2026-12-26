//! The report of `-i`: which line breaks a file has, and what it is.
use crate::convert::{Break, How, Report};
use std::io::{self, Write};

#[derive(Clone, Copy, Default)]
pub(crate) struct Columns {
    dos: bool,
    unix: bool,
    mac: bool,
    mark: bool,
    text: bool,
    last: bool,
    /// Print only the files that a conversion would change.
    only: bool,
    header: bool,
    strip: bool,
    nul: bool,
}

impl Columns {
    /// The flags of one `-i`. Without a column among them they mean all but the last line.
    pub(crate) fn add(&mut self, flags: &[u8]) -> Result<(), u8> {
        let mut has_column = false;
        for &flag in flags {
            has_column |= b"dumbtec".contains(&flag);
            let column = match flag {
                b'd' => &mut self.dos,
                b'u' => &mut self.unix,
                b'm' => &mut self.mac,
                b'b' => &mut self.mark,
                b't' => &mut self.text,
                b'e' => &mut self.last,
                b'c' => &mut self.only,
                b'h' => &mut self.header,
                b'p' => &mut self.strip,
                b'0' => &mut self.nul,
                other => return Err(other),
            };
            *column = true;
        }
        if !has_column {
            for column in [
                &mut self.dos,
                &mut self.unix,
                &mut self.mac,
                &mut self.mark,
                &mut self.text,
            ] {
                *column = true;
            }
        }
        Ok(())
    }

    fn has_columns(&self) -> bool {
        self.dos || self.unix || self.mac || self.mark || self.text || self.last
    }

    fn end(&self) -> &'static [u8] {
        if self.nul {
            b"\0"
        } else {
            b"\n"
        }
    }

    /// The name is after two spaces, unless it is all there is.
    fn name(&self, name: Option<&[u8]>, out: &mut impl Write) -> io::Result<()> {
        if let Some(name) = name {
            if self.has_columns() {
                out.write_all(b"  ")?;
            }
            out.write_all(name)?;
        }
        out.write_all(self.end())
    }

    pub(crate) fn header(&mut self, is_file: bool, out: &mut impl Write) -> io::Result<()> {
        if !std::mem::take(&mut self.header) {
            return Ok(());
        }
        for (has, title) in [
            (self.dos, "     DOS"),
            (self.unix, "    UNIX"),
            (self.mac, "     MAC"),
            (self.mark, "  BOM     "),
            (self.text, "  TXTBIN"),
            (self.last, " LASTLN"),
        ] {
            if has {
                out.write_all(title.as_bytes())?;
            }
        }
        self.name(is_file.then_some(b"FILE"), out)
    }

    pub(crate) fn print(
        &self,
        how: &How,
        found: &Report,
        name: Option<&[u8]>,
        out: &mut impl Write,
    ) -> io::Result<()> {
        // An empty file counts as one without a last line break, as in the original.
        let is_open = found.is_open || found.ended.is_none();
        let changes = found.count(how.from) > 0 || (how.add_eol && is_open);
        if self.only && (!changes || (found.binary && !how.force)) {
            return Ok(());
        }
        for (has, count) in [
            (self.dos, found.dos),
            (self.unix, found.unix),
            (self.mac, found.mac),
        ] {
            if has {
                write!(out, "{count:8}")?;
            }
        }
        if self.mark {
            write!(out, "  {:8}", found.mark.map_or("no_bom", |e| e.name()))?;
        }
        if self.text {
            let kind = if found.binary { "binary" } else { "text" };
            write!(out, "  {kind:6}")?;
        }
        if self.last {
            let last = match found.ended {
                Some(Break::Dos) => "dos",
                Some(Break::Unix) => "unix",
                Some(Break::Mac) => "mac",
                None => "noeol",
            };
            write!(out, " {last:6}")?;
        }
        let base = |name: &[u8]| name.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1);
        self.name(
            name.map(|name| {
                if self.strip {
                    &name[base(name)..]
                } else {
                    name
                }
            }),
            out,
        )
    }
}
