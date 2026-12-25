//! What else a disk and its new partitions seem to hold: the signatures of file systems,
//! RAID members, and swap areas, which --wipe and --wipe-partitions remove.
use bu_part::Table;
use bu_probe::{Signature, Window};
use std::{
    ffi::OsStr,
    fs::File,
    io::{Error, Result, Seek, SeekFrom, Write},
};

/// When signatures are removed. `Auto` means for a user at a terminal.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Wipe {
    #[default]
    Auto,
    Never,
    Always,
}
impl Wipe {
    pub fn read(value: Option<&OsStr>) -> Result<Self> {
        let value = value.unwrap_or_default().to_str().unwrap_or_default();
        match value.strip_prefix('=').unwrap_or(value) {
            "auto" => Ok(Self::Auto),
            "never" => Ok(Self::Never),
            "always" => Ok(Self::Always),
            _ => Err(Error::other("unsupported wipe mode")),
        }
    }
}

/// How to treat the signatures.
#[derive(Clone, Copy, Default)]
pub struct Manner {
    pub disk: Wipe,
    pub partitions: Wipe,
    /// A user at a terminal gives the answers.
    pub terminal: bool,
    /// The editor of fdisk, which words two of the messages in its own way.
    pub editor: bool,
    pub quiet: bool,
}
impl Manner {
    fn removes(&self) -> bool {
        match self.disk {
            Wipe::Auto => self.terminal,
            how => how == Wipe::Always,
        }
    }
}

/// The signatures that were found.
#[derive(Default)]
pub struct Found {
    manner: Manner,
    file: Option<File>,
    disk: Vec<Signature>,
    /// The kind of the table that was there.
    old: Option<bool>,
    /// Where the new partitions with a signature start, in sectors, and what goes there.
    partitions: Vec<(usize, Vec<Signature>)>,
}

/// The signatures of a disk or a partition, without those of a table.
fn probe(file: &File, start: usize, size: usize) -> Result<Vec<Signature>> {
    let mut part = Window::new(file, start as u64 * 512, size as u64 * 512);
    let mut found = bu_probe::probe(&mut part)?;
    found.retain(|s| !s.partition);
    Ok(found)
}

fn erase(mut file: &File, start: usize, signatures: &[Signature]) -> Result<()> {
    for s in signatures {
        file.seek(SeekFrom::Start(start as u64 * 512 + s.offset))?;
        file.write_all(&vec![0; s.bytes.len()])?
    }
    Ok(())
}

impl Found {
    pub fn new(file: &File, old: Option<&Table>, manner: Manner) -> Result<Self> {
        let sectors = bu_probe::size(file)? as usize / 512;
        Ok(Self {
            manner,
            file: Some(file.try_clone()?),
            disk: probe(file, 0, sectors)?,
            old: old.map(|t| t.gpt),
            partitions: Vec::new(),
        })
    }

    /// Tell what the disk holds besides its table. A new table can also be of another kind
    /// than the one that was there. The result is the number of warnings.
    pub fn warn(&self, out: &mut dyn Write, new: Option<bool>) -> Result<usize> {
        let Manner { editor, quiet, .. } = self.manner;
        if quiet {
            return Ok(0);
        }
        let mut count = 0;
        let name = if editor { "fdisk" } else { "sfdisk" };
        let mut tell = |kind: &str, removes: bool, table: bool| {
            out.flush()?;
            let mut text = format!("The device contains '{kind}' signature and it ");
            text += &match removes {
                true => format!("{} be removed by a write command. See {name}(8) man page and --wipe option for more details.", if editor { "will" } else { "may" }),
                false => format!("may remain on the device. It is recommended to wipe the device with wipefs(8) or {name} --wipe, in order to avoid possible collisions."),
            };
            count += 1;
            // The empty line after it goes where the reference puts it.
            if table && !editor {
                text.push('\n')
            }
            writeln!(bu_sys::messages(), "{text}")?;
            if table || editor {
                return Ok(());
            }
            writeln!(out)
        };
        for s in &self.disk {
            tell(s.kind, self.manner.removes(), false)?;
        }
        // A table of another kind goes, but for --wipe never.
        let never = self.manner.disk == Wipe::Never;
        match self.old.filter(|&old| new.is_some_and(|new| new != old)) {
            Some(old) if editor || never => tell(if old { "gpt" } else { "dos" }, !never, true)?,
            _ => {}
        }
        Ok(count)
    }

    /// A new table takes the place of the old one.
    pub fn label(&mut self, out: &mut dyn Write, new: &mut Table) -> Result<usize> {
        new.spare = self.manner.disk == Wipe::Never;
        self.partitions.clear();
        self.warn(out, Some(new.gpt))
    }

    /// Look into partition `n`, which is new. The user may be asked whether to remove what
    /// is there. The result is whether something stays there.
    pub fn partition<W: Write>(
        &mut self,
        out: &mut W,
        t: &Table,
        n: usize,
        ask: impl FnOnce(&mut W, &str) -> Result<bool>,
    ) -> Result<bool> {
        let (Some(file), Some(Some(p))) = (&self.file, t.slots.get(n - 1)) else {
            return Ok(false);
        };
        self.partitions.retain(|(start, _)| *start != p.start);
        let found = probe(file, p.start, p.size)?;
        let Some(first) = found.first() else {
            return Ok(false);
        };
        out.flush()?;
        writeln!(bu_sys::messages(), "Partition #{n} contains a {} signature.", first.kind)?;
        let sure = match self.manner.partitions {
            Wipe::Auto if self.manner.terminal => {
                ask(out, "\nDo you want to remove the signature? [Y]es/[N]o: ")?
            }
            how => how == Wipe::Always,
        };
        if sure {
            if !self.manner.quiet {
                writeln!(out, "The signature will be removed by a write command.")?;
            }
            self.partitions.push((p.start, found));
        }
        Ok(!sure)
    }

    /// The partitions that are still there, and will lose a signature.
    fn lose<'a>(&'a self, t: &'a Table) -> impl Iterator<Item = (usize, &'a [Signature], usize)> {
        t.parts().filter_map(|(n, p)| {
            let found = self.partitions.iter().find(|(start, _)| *start == p.start)?;
            Some((n, &found.1[..], p.start))
        })
    }

    /// Tell what a write removes from the partitions.
    pub fn list(&self, out: &mut dyn Write, t: &Table) -> Result<()> {
        for (i, (n, ..)) in self.lose(t).enumerate() {
            if i == 0 {
                writeln!(out)?
            }
            writeln!(out, "Filesystem/RAID signature on partition {n} will be wiped.")?
        }
        Ok(())
    }

    /// Remove what is to go, before the table is written.
    pub fn remove(&self, t: &Table) -> Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        if self.manner.removes() {
            erase(file, 0, &self.disk)?
        }
        self.lose(t).try_for_each(|(_, found, start)| erase(file, start, found))
    }
}
