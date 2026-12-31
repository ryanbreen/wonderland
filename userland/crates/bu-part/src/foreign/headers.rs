//! What the lines of a script before its partitions say of such a table, so that one that is made
//! from the script is the same: the numbers that it counts by, where its label is, and the
//! bytes of the label's fields that a new label would have otherwise.
use super::*;
use std::ops::Range;

/// The lines of a script that only some tables have.
#[derive(Clone, Default)]
pub struct Headers {
    shape: Option<[usize; 3]>,
    offset: Option<usize>,
    /// A BSD label without the partition that stands for the whole disk.
    no_whole: bool,
    /// The place of a byte in the label, and the byte.
    bytes: Vec<(usize, u8)>,
    /// The protective entry in front of a GPT has the mark to boot from.
    pmbr_boot: bool,
}

/// The bytes of a label that a script can give. Those of the partitions, which have lines of
/// their own, the marks of the format, and the sums are not among them.
fn fields(scheme: Scheme, partitions: usize) -> Vec<Range<usize>> {
    match scheme {
        Scheme::Sun => vec![0..128, 132..140, 142..188, 192..508],
        // The directory names files, which a script does not have.
        Scheme::Sgi => vec![4..72, 312..504, 508..512],
        Scheme::Bsd => {
            let entries = (0..partitions).map(|i| 148 + 16 * i);
            // The sizes of the blocks of a file system, and of its groups.
            let entries = entries.flat_map(|at| [at + 8..at + 12, at + 13..at + 16]);
            [4..40, 44..132, 138..148].into_iter().chain(entries).collect()
        }
        _ => Vec::new(),
    }
}

fn wrong(key: &str, value: &str) -> Error {
    Error::other(format!("the header '{key}' cannot be '{}'", value.escape_debug()))
}

impl Headers {
    /// Take a line, or tell that it is not one of these.
    pub fn take(&mut self, key: &str, value: &str) -> Result<bool> {
        let bad = || wrong(key, value);
        match key {
            "geometry" => {
                let all: Vec<usize> = value.split('/').map(|n| n.trim().parse().map_err(|_| bad())).collect::<Result<_>>()?;
                let shape: [usize; 3] = all.try_into().map_err(|_| bad())?;
                if shape.iter().any(|n| *n > u32::MAX as usize) || shape[1].checked_mul(shape[2]).is_none_or(|n| n > u32::MAX as usize) {
                    return Err(bad());
                }
                self.shape = Some(shape);
            }
            "label-offset" if value == "64" => self.offset = Some(bsd::SPARE),
            "whole-disk" if value == "none" => self.no_whole = true,
            "pmbr-boot" if value == "yes" => self.pmbr_boot = true,
            "label-offset" | "whole-disk" | "pmbr-boot" => return Err(bad()),
            "label-bytes" => {
                for run in value.split_whitespace() {
                    let (at, hex) = run.strip_prefix("0x").and_then(|run| run.split_once('=')).ok_or_else(bad)?;
                    let at = usize::from_str_radix(at, 16).map_err(|_| bad())?;
                    if hex.is_empty() || hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) || at >= 512 {
                        return Err(bad());
                    }
                    for i in 0..hex.len() / 2 {
                        self.bytes.push((at + i, u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| bad())?));
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The new table that a script with these lines makes, before its partitions.
    pub fn table(&self, sectors: usize, scheme: Scheme, sector: usize) -> Result<Table> {
        let is_label = matches!(scheme, Scheme::Sun | Scheme::Sgi | Scheme::Bsd);
        let refuse = |key: &str| Err(Error::other(format!("the header '{key}' does not belong to a {} table", scheme.name())));
        if !is_label && self.shape.is_some() {
            return refuse("geometry");
        }
        if scheme != Scheme::Bsd && (self.offset.is_some() || self.no_whole) {
            return refuse(if self.no_whole { "whole-disk" } else { "label-offset" });
        }
        if scheme != Scheme::Gpt && self.pmbr_boot {
            return refuse("pmbr-boot");
        }
        if !is_label && !self.bytes.is_empty() {
            return refuse("label-bytes");
        }
        let mut t = Table::new(sectors, scheme, sector)?;
        t.pmbr_boot = self.pmbr_boot;
        if !is_label {
            return Ok(t);
        }
        if let Some(shape) = self.shape {
            t.own.shape = shape;
            match scheme {
                Scheme::Sun => sun::begin(&mut t),
                Scheme::Sgi => sgi::begin(&mut t),
                _ => bsd::begin(&mut t),
            }
        }
        if self.offset.is_some() {
            t.put_in_first_sector();
        }
        if self.no_whole {
            (t.slots[2], t.own.made) = (None, None);
        }
        // What a script does not name is not marked.
        t.own.marks = [0xffff; 2];
        if !self.bytes.is_empty() {
            let fields = fields(scheme, t.slots.len());
            if scheme == Scheme::Sgi {
                t.own.body[4..8].fill(0xff);
            }
            for &(at, byte) in &self.bytes {
                if !fields.iter().any(|field| field.contains(&at)) {
                    return Err(Error::other(format!("the header 'label-bytes' names the byte 0x{at:x}, which it cannot change")));
                }
                t.own.body[t.own.label + at] = byte;
            }
            t.own.is_given = true;
            match scheme {
                Scheme::Sgi => t.own.marks = [4, 6].map(|at| be16(&t.own.body, at)),
                Scheme::Bsd if bsd::count(&t) > t.slots.len() => return Err(Error::other("the header 'label-bytes' counts too many partitions")),
                _ => {}
            }
        }
        Ok(t)
    }

    fn lines(&self) -> Vec<(&'static str, String)> {
        let mut all = Vec::new();
        if let Some([cylinders, heads, track]) = self.shape {
            all.push(("geometry", format!("{cylinders}/{heads}/{track}")));
        }
        if let Some(offset) = self.offset {
            all.push(("label-offset", offset.to_string()));
        }
        if self.no_whole {
            all.push(("whole-disk", "none".into()));
        }
        let mut runs = String::new();
        let mut next = None;
        for &(at, byte) in &self.bytes {
            if next != Some(at) {
                runs += &format!("{}0x{at:x}=", if runs.is_empty() { "" } else { " " });
            }
            runs += &format!("{byte:02x}");
            next = Some(at + 1);
        }
        if !runs.is_empty() {
            all.push(("label-bytes", runs));
        }
        if self.pmbr_boot {
            all.push(("pmbr-boot", "yes".into()));
        }
        all
    }
}

impl Table {
    /// The lines that a script of this table needs besides those of every table: the key and
    /// the value of each. A table that is as a new one would be needs none.
    pub fn headers(&self) -> Result<Vec<(&'static str, String)>> {
        let mut own = Headers { pmbr_boot: self.is_gpt() && self.pmbr_boot, ..Headers::default() };
        if self.hidden.is_some() || self.own.slice.is_some() || !matches!(self.scheme, Scheme::Sun | Scheme::Sgi | Scheme::Bsd) {
            return Ok(own.lines());
        }
        let plain = Self::new(self.sectors, self.scheme, self.sector)?;
        own.shape = Some(self.own.shape).filter(|shape| *shape != plain.own.shape);
        own.offset = Some(self.own.label).filter(|label| *label != 0);
        own.no_whole = self.scheme == Scheme::Bsd && own.offset.is_none() && self.slots[2].is_none();
        // What a script with these lines and the partitions would make.
        let mut new = own.table(self.sectors, self.scheme, self.sector)?;
        new.slots = self.slots.clone();
        for i in 0..self.slots.len() {
            let flags = self.flags(i);
            if self.scheme == Scheme::Sgi && !flags.is_empty() {
                new.set_flags(i, &flags)?;
            }
        }
        let [new, old] = [new.body()?, self.body()?].map(|b| b[self.own.label..].to_vec());
        let count = if self.scheme == Scheme::Bsd { bsd::count(self) } else { 0 };
        let all = fields(self.scheme, count.min(self.slots.len())).into_iter().flatten();
        own.bytes = all.filter(|at| new[*at] != old[*at]).map(|at| (at, old[at])).collect();
        Ok(own.lines())
    }
}
