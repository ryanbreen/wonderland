//! What else a disk and its new partitions seem to hold: the signatures of file systems,
//! RAID members, and swap areas, which --wipe and --wipe-partitions remove.
use bu_part::{Partition, Scheme, Table};
use bu_probe
::{Signature, Window};
use std::{
    ffi::OsStr,
    fs::File,
    io::{Error, Read, Result, Seek, SeekFrom, Write},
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
    /// The editor keeps the boot code, also with a new table.
    pub protect_boot: bool,
    pub quiet: bool,
}
impl Manner {
    fn removes(&self) -> bool {
        match self.disk {
            Wipe::Auto => self.terminal,
            how => how == Wipe::Always,
        }
    }

    /// Whether the boot code goes when a new table is written. It starts nothing any more, and
    /// that of a FAT volume would still tell of the volume.
    fn clears_boot(&self) -> bool {
        if self.editor {
            !self.protect_boot
        } else {
            self.disk == Wipe::Always
        }
    }
}

/// The bytes of boot code, all of the first sector before the identifier of the disk.
const BOOT: usize = 440;

/// The signatures that were found.
#[derive(Default)]
pub struct Found {
    manner: Manner,
    file: Option<File>,
    disk: Vec<Signature>,
    /// The kind of the table that was there.
    old: Option<Scheme>,
    /// There was none, but one copy of a GPT is left.
    left: bool,
    /// The bytes of the partitions of that table, each from the first to the end.
    held: Vec<(u64, u64)>,
    /// The new partitions with a signature that goes.
    partitions: Signed,
    /// Those with one that stays.
    kept: Signed,
}

/// The signatures in SIZE bytes from START on, a disk or a partition.
fn all(file: &File, start: u64, size: u64) -> Result<Vec<Signature>> {
    let mut part = Window::new(file, start, size);
    bu_probe::probe(&mut part)
}

/// The same of a partition, and without those of a table.
fn probe(file: &File, t: &Table, p: &Partition) -> Result<Vec<Signature>> {
    let mut found = all(file, bytes(t, p.start), bytes(t, p.size))?;
    found.retain(|s| !s.partition);
    Ok(found)
}

/// This many sectors of the disk in bytes.
fn bytes(t: &Table, sectors: usize) -> u64 {
    (sectors * t.sector) as u64
}

/// Zero these signatures, which are still there unless something else wrote to the disk.
fn erase(mut file: &File, start: u64, signatures: &[&Signature]) -> Result<()> {
    for s in signatures {
        let at = SeekFrom::Start(start + s.offset);
        let mut now = vec![0; s.bytes.len()];
        file.seek(at)?;
        file.read_exact(&mut now)?;
        if now == s.bytes {
            file.seek(at)?;
            file.write_all(&vec![0; now.len()])?
        }
    }
    Ok(())
}

/// Partitions with a signature: where each one starts, in bytes, and what is there.
type Signed = Vec<(u64, Vec<Signature>)>;

/// Put what was found at START on the side of the answer. One signature can end two
/// partitions, an extended one and the last logical one, and the last answer about it
/// counts, so that it goes from the other side.
fn answer(other: &mut Signed, side: &mut Signed, start: u64, found: Vec<Signature>) {
    let bytes = |start: u64, s: &Signature| {
        let from = start + s.offset;
        from..from + s.bytes.len() as u64
    };
    for (at, signatures) in other {
        signatures.retain(|s| {
            let old = bytes(*at, s);
            let mut new = found.iter().map(|s| bytes(start, s));
            !new.any(|new| new.start < old.end && old.start < new.end)
        });
    }
    side.push((start, found));
}

impl Found {
    pub fn new(file: &File, old: Option<&Table>, manner: Manner) -> Result<Self> {
        let mut disk = all(file, 0, bu_probe::size(file)? / 512 * 512)?;
        let left = old.is_none() && disk.iter().any(|s| s.partition && s.kind == "gpt");
        disk.retain(|s| !s.partition);
        Ok(Self {
            manner,
            file: Some(file.try_clone()?),
            disk,
            left,
            old: old.map(|t| t.scheme),
            held: old.map_or_else(Vec::new, |t| {
                let place = |(_, p): (_, &Partition)| (bytes(t, p.start), bytes(t, p.start + p.size));
                t.parts().map(place).collect()
            }),
            partitions: Vec::new(),
            kept: Vec::new(),
        })
    }

    /// The signatures of the disk itself. What lies in a partition is the partition's: the
    /// superblock of a RAID member that ends with the disk looks like one of the disk. With
    /// a new table, the partitions of the old one hold nothing any more.
    fn own(&self, new: bool) -> impl Iterator<Item = &Signature> {
        let inside = move |s: &Signature| {
            let end = s.offset + s.bytes.len() as u64;
            let held = |&(from, to): &(u64, u64)| from <= s.offset && end <= to;
            !new && self.held.iter().any(held)
        };
        let kept = |s: &Signature| {
            let same = |start: u64, k: &Signature| start + k.offset == s.offset;
            self.kept
                .iter()
                .any(|(start, all)| all.iter().any(|k| same(*start, k)))
        };
        self.disk.iter().filter(move |s| !inside(s) && !kept(s))
    }

    /// What the disk itself holds besides its table and its partitions.
    pub fn first(&self) -> Option<&'static str> {
        self.own(false).next().map(|s| s.kind)
    }

    /// Tell what the disk holds besides its table and its partitions, of which a table that
    /// is `replaced` has none. A new table can also be of another kind than the one that was
    /// there. Only the first thing that is found is told, as in the original. The result is the
    /// number of warnings.
    pub fn warn(&self, out: &mut dyn Write, new: Option<Scheme>, replaced: bool) -> Result<usize> {
        let Manner { editor, quiet, .. } = self.manner;
        if quiet {
            return Ok(0);
        }
        let name = if editor { "fdisk" } else { "sfdisk" };
        let mut tell = |kind: &str, removes: bool| {
            out.flush()?;
            let mut text = format!("The device contains '{kind}' signature and it ");
            text += &match removes {
                true => format!("{} be removed by a write command. See {name}(8) man page and --wipe option for more details.", if editor { "will" } else { "may" }),
                false => format!("may remain on the device. It is recommended to wipe the device with wipefs(8) or {name} --wipe, in order to avoid possible collisions."),
            };
            // The empty line after it goes where the reference puts it.
            if !removes && !editor {
                text.push('\n')
            }
            crate::paint::warn(&text)?;
            if !removes || editor {
                return Ok(1);
            }
            writeln!(out).map(|()| 1)
        };
        if let Some(s) = self.own(replaced).next() {
            return tell(s.kind, self.manner.removes());
        }
        // A table of another kind goes, but for --wipe never.
        let never = self.manner.disk == Wipe::Never;
        let other = self.old.filter(|&old| new.is_some_and(|new| new != old));
        match other.or(self.left.then_some(Scheme::Gpt)) {
            Some(old) if editor || never => tell(old.name(), !never),
            _ => Ok(0),
        }
    }

    /// A new table takes the place of the old one, which is told. The result is the number of
    /// warnings.
    pub fn label(&mut self, out: &mut dyn Write, new: &mut Table) -> Result<usize> {
        self.replace(new)?;
        self.warn(out, Some(new.scheme), true)
    }

    /// The same without a word, as for a script that the editor loads.
    pub fn replace(&mut self, new: &mut Table) -> Result<()> {
        new.spare = self.manner.disk == Wipe::Never;
        self.partitions.clear();
        self.kept.clear();
        // One from a script has its partitions already, and nobody is asked about them.
        if let Some(file) = &self.file {
            for (_, p) in new.parts() {
                self.kept.push((bytes(new, p.start), probe(file, new, p)?));
            }
        }
        Ok(())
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
        let place = bytes(t, p.start);
        self.partitions.retain(|(start, _)| *start != place);
        self.kept.retain(|(start, _)| *start != place);
        let found = probe(file, t, p)?;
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
            answer(&mut self.kept, &mut self.partitions, place, found);
        } else {
            answer(&mut self.partitions, &mut self.kept, place, found);
        }
        Ok(!sure)
    }

    /// The partitions that are still there, where they start in bytes, and the signatures that they
    /// will lose. One that got smaller may not have all of them any more.
    fn lose<'a>(
        &'a self,
        t: &'a Table,
    ) -> impl Iterator<Item = (usize, u64, Vec<&'a Signature>)> {
        t.parts().filter_map(|(n, p)| {
            let place = bytes(t, p.start);
            let found = self.partitions.iter().find(|(start, _)| *start == place)?;
            let within = |s: &&Signature| s.offset + s.bytes.len() as u64 <= bytes(t, p.size);
            let found: Vec<_> = found.1.iter().filter(within).collect();
            (!found.is_empty()).then_some((n, place, found))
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
        let Some(mut file) = self.file.as_ref() else {
            return Ok(());
        };
        if self.manner.removes() {
            // One in the boot code goes only with all of it, and only for a new table.
            let own = self.own(t.is_new()).filter(|s| s.offset >= BOOT as u64);
            erase(file, 0, &own.collect::<Vec<_>>())?
        }
        if t.is_new() && self.manner.clears_boot() {
            file.rewind()?;
            file.write_all(&[0; BOOT])?;
        }
        self.lose(t).try_for_each(|(_, start, found)| erase(file, start, &found))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_part::Partition;

    /// A yes for the extended partition, and then a no for the logical one that ends with it.
    /// The original erases the signature.
    #[test]
    fn the_last_answer_about_a_shared_signature_counts() {
        let path = std::env::temp_dir().join(format!("wipe-{}", std::process::id()));
        let mut options = File::options();
        let file = options.read(true).write(true).create_new(true).open(&path);
        let mut file = file.unwrap();
        std::fs::remove_file(&path).unwrap();
        file.set_len(83968 * 512).unwrap();
        // A member of RAID 0.90 ends in the last whole 64 KiB.
        let at = (83968 - 128) * 512;
        let magic = [0xfc, 0x4e, 0x2b, 0xa9, 0, 0, 0, 0, 90];
        file.seek(SeekFrom::Start(at)).unwrap();
        file.write_all(&magic).unwrap();
        let mut t = Table::new(83968, Scheme::Dos, 512).unwrap();
        let new = |kind: &str, start, size| Partition {
            start,
            size,
            kind: kind.into(),
            boot: false,
            uuid: bu_part::random().unwrap(),
            name: String::new(),
            attributes: 0,
            entry: None,
        };
        t.slots[0] = Some(new("5", 2048, 81920));
        t.add_logical(new("83", 4096, 79872)).unwrap();
        let manner = Manner {
            partitions: Wipe::Auto,
            terminal: true,
            ..Manner::default()
        };
        for (answers, stays) in [([true, false], true), ([false, true], false)] {
            let mut found = Found::new(&file, None, manner).unwrap();
            for (n, sure) in [1, 5].into_iter().zip(answers) {
                let asked = found.partition(&mut Vec::new(), &t, n, |_, _| Ok(sure));
                assert_eq!(asked.unwrap(), !sure);
            }
            found.remove(&t).unwrap();
            let mut now = [0; 9];
            file.seek(SeekFrom::Start(at)).unwrap();
            file.read_exact(&mut now).unwrap();
            assert_eq!(now == magic, stays, "{answers:?}");
        }
    }
}
