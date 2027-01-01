//! The boot sector and its copy (FAT specification, section 3), the sector of
//! free clusters (section 5), the tables, and the mark of a volume that was
//! not unmounted.
use super::console::Console;
use super::{
    survey::{Fit, Reader},
    Check,
};
use crate::{
    names::CodePage,
    volume::{exact, fail, long, word, Link, Storage, Variant, Volume, Width},
};
use std::{collections::HashMap, io::Result};

/// The marks of the sector of free clusters, and their places.
const INFO_MARKS: [(usize, u32); 3] = [(0, 0x4161_5252), (484, 0x6141_7272), (508, 0xaa55_0000)];
/// Where that sector keeps the count of free clusters.
const INFO_FREE: usize = 488;
/// The places in the boot sector of the sector of free clusters, and of the copy.
const INFO: usize = 48;
const BACKUP: usize = 50;
/// The faults that a width may have before those of the other one count against it.
const SPARE: u64 = 8;

/// Open a volume. If its boot sector cannot be right, and a backup of FAT32 is, the
/// backup may take its place, which the result says too.
pub fn open(
    mut disk: Box<dyn Storage>,
    variant: Variant,
    page: &CodePage,
    ask: &mut Console,
) -> Result<(Volume, bool)> {
    let mut boot = [0; 512];
    exact(&*disk, 0, &mut boot)?;
    let why = match Volume::with_boot(&*disk, boot, variant) {
        Ok(volume) if word(&boot, 22) == 0 || has_table(&*disk, &boot) => {
            return Ok((volume(disk), false));
        }
        Ok(volume) => Ok(volume),
        Err(why) => Err(why),
    };
    let mut found = match variant {
        Variant::Standard => find_backups(&*disk, &boot),
        Variant::Atari(_) => Vec::new(),
    };
    if found.is_empty() {
        return Ok((why?(disk), false));
    }
    let fault = match &why {
        Ok(_) => "No FAT begins where the boot sector says.".into(),
        Err(why) => why.to_string(),
    };
    let (text, mut choices) = match &found[..] {
        [(sector, _)] => (
            format!(
                "The backup boot sector in sector {sector} is of a FAT32 volume, and a FAT begins \
                 where it says."
            ),
            vec!["Copy backup to original".into()],
        ),
        _ => {
            let text;
            (found, disk, text) = compare(found, disk, page)?;
            let choice = |(n, _): &(u16, _)| format!("Copy the one in sector {n} to the original");
            (text, found.iter().map(choice).collect())
        }
    };
    choices.push("No action".into());
    ask.say(&format!("{fault}\n{text}"))?;
    let choices: Vec<&str> = choices.iter().map(String::as_str).collect();
    let answer = ask.ask(
        ("  Not automatically fixing this.", choices.len()),
        &choices,
    )?;
    let Some((_, copy)) = found.get(answer - 1) else {
        return Ok((why?(disk), false));
    };
    let mut volume = Volume::with_boot(&*disk, *copy, variant)?(disk);
    volume.set_boot(0, copy)?;
    Ok((volume, true))
}
/// A backup of the boot sector, with the number of its sector.
type Backup = (u16, [u8; 512]);

/// The backups of a boot sector of FAT32 that differ, if the whole volume is where the
/// backup says. The boot sector does not tell the size of a sector.
fn find_backups(disk: &dyn Storage, boot: &[u8]) -> Vec<Backup> {
    let mut found: Vec<Backup> = Vec::new();
    for sector in [word(boot, BACKUP), 6].into_iter().chain(1..32) {
        for size in [512, 1024, 2048, 4096] {
            let mut copy = [0; 512];
            let is_read = exact(disk, u64::from(sector) * size, &mut copy).is_ok();
            let fits = || Volume::with_boot(disk, copy, Variant::Standard).is_ok();
            // Each has the number of its own sector.
            let is_same = |(_, other): &Backup| {
                other[..BACKUP] == copy[..BACKUP] && other[BACKUP + 2..] == copy[BACKUP + 2..]
            };
            if is_read
                && sector != 0
                && is_boot_sector(&copy)
                && u64::from(word(&copy, 11)) == size
                && word(&copy, BACKUP) == sector
                && word(&copy, 22) == 0
                && !found.iter().any(is_same)
                && fits()
                && has_table(disk, &copy)
            {
                found.push((sector, copy));
            }
        }
    }
    found
}
/// Say what the backups tell of the volume, and put those first that fit what is there.
fn compare(
    found: Vec<Backup>,
    mut disk: Box<dyn Storage>,
    page: &CodePage,
) -> Result<(Vec<Backup>, Box<dyn Storage>, String)> {
    /// A question has no more than nine answers.
    const MOST: usize = 8;
    let mut all = Vec::new();
    for (sector, copy) in found {
        let mut volume = Volume::with_boot(&*disk, copy, Variant::Standard)?(disk);
        let faults = faults(&mut volume, page);
        let mut line = format!(
            "  sector {sector}: a volume of {} bytes",
            u64::from(volume.sectors) * u64::from(volume.sector)
        );
        if volume.has_label() {
            let label = page.decode(copy[71..82].trim_ascii_end());
            line += &format!(" with the label \"{label}\"");
        }
        disk = volume.into_storage();
        all.push((faults, line, (sector, copy)));
    }
    let least = all.iter().filter_map(|(faults, ..)| *faults).min();
    let fits = |faults: &Option<u64>| faults.is_some() && *faults == least;
    all.sort_by_key(|(faults, ..)| !fits(faults));
    all.truncate(MOST);
    let mut text = "There are backups of the boot sector that differ:".to_string();
    for (faults, line, _) in &all {
        let not = if fits(faults) { "" } else { " do not" };
        text += &format!("\n{line}. The FATs and the root directory{not} fit it.");
    }
    Ok((all.into_iter().map(|(.., own)| own).collect(), disk, text))
}
/// How much is wrong with the files of a volume, or None if its tables or its root directory are
/// not where it says.
fn faults(volume: &mut Volume, page: &CodePage) -> Option<u64> {
    let only = volume.only.unwrap_or(0);
    for n in (0..volume.tables).filter(|&n| n != only).chain([only]) {
        let table = volume.load(n).ok()?;
        volume.use_table(table, false);
        if !volume.is_table_begun() {
            return None;
        }
    }
    let root = volume.root_cluster();
    if !volume.has(root) || !matches!(volume.link(root), Link::Next(_) | Link::End) {
        return None;
    }
    let cuts = HashMap::new();
    let reader = Reader {
        volume,
        page,
        cuts: &cuts,
    };
    Some(reader.fit().faults)
}
/// Whether a table begins at one of the places that a boot sector names.
fn has_table(disk: &dyn Storage, boot: &[u8]) -> bool {
    let is_wide = word(boot, 22) == 0;
    let length = match word(boot, 22) {
        0 => long(boot, 36),
        n => n.into(),
    };
    let begins = |table| {
        let sector = u64::from(word(boot, 14)) + table * u64::from(length);
        let mut first = [0; 4];
        let is_read = exact(disk, sector * u64::from(word(boot, 11)), &mut first).is_ok();
        let ones = if is_wide { 0x0fff_fff0 } else { 0xff0 };
        is_read && long(&first, 0) & ones == ones
    };
    (0..u64::from(boot[16])).any(begins)
}

impl Check<'_> {
    fn sector_place(&self, sector: u32) -> u64 {
        u64::from(sector) * u64::from(self.volume.sector)
    }
    /// A reserved sector that a field of the boot sector names, if it can be one.
    fn reserved_at(&self, field: usize) -> Option<u32> {
        let sector = u32::from(word(&self.volume.boot, field));
        let other = if field == INFO { BACKUP } else { INFO };
        let is_shared = u32::from(word(&self.volume.boot, other)) == sector;
        // The copy has the field when both name one sector.
        ((1..self.volume.reserved).contains(&sector) && !(is_shared && field == INFO))
            .then_some(sector)
    }
    /// A free reserved sector, best where volumes have it by custom.
    fn free_reserved(&self, best: u32) -> Option<u32> {
        let used = [self.reserved_at(INFO), self.reserved_at(BACKUP)];
        let is_free = |n: &u32| !used.contains(&Some(*n));
        std::iter::once(best)
            .filter(|&n| n < self.volume.reserved)
            .chain((1..self.volume.reserved).rev())
            .find(is_free)
    }
    fn set_place(&mut self, field: usize, sector: u32) -> Result<()> {
        self.set_boot(field, &(sector as u16).to_le_bytes())
    }
    /// Change the boot sector, and its copy with it.
    pub fn set_boot(&mut self, pos: usize, bytes: &[u8]) -> Result<()> {
        self.repaired();
        self.volume.set_boot(pos, bytes)?;
        if self.volume.width == Width::ThirtyTwo {
            if let Some(backup) = self.reserved_at(BACKUP) {
                let place = self.sector_place(backup);
                self.volume.write(place + pos as u64, bytes)?;
            }
        }
        Ok(())
    }

    /// Check what is in front of the tables. After some answers only the end of
    /// the work is left, which the result says with `false`.
    pub fn boot_sector(&mut self) -> Result<bool> {
        if self.set.verbose {
            self.ask
                .say("Checking we can access the last sector of the filesystem")?;
        }
        if self.volume.width == Width::ThirtyTwo && !self.wide_sectors()? {
            return Ok(false);
        }
        if self.set.verbose {
            self.describe()?;
        }
        Ok(true)
    }
    /// The sectors that only FAT32 has.
    fn wide_sectors(&mut self) -> Result<bool> {
        self.volume.warn_few_clusters();
        if !self.backup()? {
            return Ok(false);
        }
        self.info_sector()?;
        self.step()?;
        Ok(true)
    }

    fn describe(&mut self) -> Result<()> {
        let v = &self.volume;
        let boot = &v.boot;
        let sector = u64::from(v.sector);
        let mut out = "Boot sector contents:\n".to_string();
        out += &if self.set.atari {
            format!("Serial number 0x{:x}\n", long(boot, 7) >> 8)
        } else {
            format!("System ID \"{}\"\n", self.set.page.decode(&boot[3..11]))
        };
        let media = match boot[21] {
            0xf0 => "5.25\" or 3.5\" HD floppy",
            0xf8 => "hard disk",
            0xf9 => "3,5\" 720k floppy 2s/80tr/9sec or 5.25\" 1.2M floppy 2s/80tr/15sec",
            0xfa => "5.25\" 320k floppy 1s/80tr/8sec",
            0xfb => "3.5\" 640k floppy 2s/80tr/8sec",
            0xfc => "5.25\" 180k floppy 1s/40tr/9sec",
            0xfd => "5.25\" 360k floppy 2s/40tr/9sec",
            0xfe => "5.25\" 160k floppy 1s/40tr/8sec",
            0xff => "5.25\" 320k floppy 2s/40tr/8sec",
            _ => "unknown",
        };
        let table = v.table_place(0);
        out += &format!(
            "Media byte 0x{:02x} ({media})\n\
             {:10} bytes per logical sector\n\
             {:10} bytes per cluster\n\
             {:10} reserved sector{}\n\
             First FAT starts at byte {table} (sector {})\n\
             {:10} FATs, {} bit entries\n\
             {:10} bytes per FAT (= {} sectors)\n",
            boot[21],
            v.sector,
            v.cluster,
            v.reserved,
            if v.reserved == 1 { "" } else { "s" },
            table / sector,
            v.tables,
            v.width.bits(),
            u64::from(v.table_sectors) * sector,
            v.table_sectors,
        );
        out += &match v.root_cluster() {
            0 => format!(
                "Root directory starts at byte {} (sector {})\n{:10} root directory entries\n",
                v.root,
                v.root / sector,
                v.root_entries
            ),
            start => format!("Root directory start at cluster {start} (arbitrary size)\n"),
        };
        out += &format!(
            "Data area starts at byte {} (sector {})\n\
             {:10} data clusters ({} bytes)\n\
             {} sectors/track, {} heads\n\
             {:10} hidden sectors\n\
             {:10} sectors total",
            v.data,
            v.data / sector,
            v.count,
            u64::from(v.count) * u64::from(v.cluster),
            word(boot, 24),
            word(boot, 26),
            if v.width == Width::ThirtyTwo {
                long(boot, 28)
            } else {
                word(boot, 28).into()
            },
            v.sectors,
        );
        self.ask.say(&out)
    }

    /// The copy of the boot sector.
    fn backup(&mut self) -> Result<bool> {
        let Some(sector) = self.reserved_at(BACKUP) else {
            self.ask.say("There is no backup boot sector.")?;
            let choices = ["Create one", "Do without a backup"];
            if self
                .ask
                .ask(("  Auto-creating backup boot block.", 1), &choices)?
                == 2
            {
                return Ok(true);
            }
            let Some(sector) = self.free_reserved(6) else {
                self.ask.say("  There is no reserved sector for it.")?;
                return Ok(true);
            };
            self.set_place(BACKUP, sector)?;
            let place = self.sector_place(sector);
            self.volume.write(place, &self.volume.boot.clone())?;
            self.ask
                .say(&format!("Created backup of boot sector in sector {sector}"))?;
            return Ok(true);
        };
        let place = self.sector_place(sector);
        let copy = self.volume.read(place, 512)?;
        let boot = self.volume.boot;
        let differs: Vec<usize> = (0..512).filter(|&i| boot[i] != copy[i]).collect();
        if differs.is_empty() {
            return Ok(true);
        }
        let mut text = "There are differences between boot sector and its backup.\n\
             This is mostly harmless. Differences: (offset:original/backup)\n  "
            .to_string();
        let mut column = 2;
        for (i, &at) in differs.iter().enumerate() {
            let item = format!(
                "{}{at}:{:02x}/{:02x}",
                if i == 0 { "" } else { ", " },
                boot[at],
                copy[at]
            );
            if column + item.len() > 78 {
                text += "\n  ";
                column = 2;
            }
            text += &item;
            column += item.len();
        }
        self.ask.say(&text)?;
        let choices = [
            "Copy original to backup",
            "Copy backup to original",
            "No action",
        ];
        match self
            .ask
            .ask(("  Not automatically fixing this.", 3), &choices)?
        {
            1 => {
                self.repaired();
                self.volume.write(place, &boot)?;
            }
            2 if !is_boot_sector(&copy) => self
                .ask
                .say("The backup is not a boot sector. Keeping the original.")?,
            2 => {
                // The fields that say where everything is.
                let is_other = boot[11..28] != copy[11..28] || boot[32..52] != copy[32..52];
                let fits_original = has_table(self.volume.storage(), &boot);
                let fits_backup = has_table(self.volume.storage(), &copy);
                if is_other && !fits_backup {
                    self.ask.say(
                        "The backup has another layout of the volume, and no FAT where it names \
                         one. Keeping the original.",
                    )?;
                    return Ok(true);
                }
                if is_other && fits_original {
                    self.ask.say(
                        "The backup has another layout of the volume, and there is a FAT where the \
                         original names\none, too. With the wrong layout, no file can be reached.",
                    )?;
                    let choices = ["Keep the original", "Copy the backup all the same"];
                    if self.ask.ask(("  Keeping the original.", 1), &choices)? == 1 {
                        return Ok(true);
                    }
                }
                self.repaired();
                self.volume.set_boot(0, &copy)?;
                if is_other {
                    self.ask.say(
                        "The backup has another layout of the volume. Check it again after this.",
                    )?;
                    return Ok(false);
                }
            }
            _ => {}
        }
        Ok(true)
    }

    /// The marks of the sector with the count of free clusters.
    fn info_sector(&mut self) -> Result<()> {
        let Some(sector) = self.reserved_at(INFO) else {
            let named = word(&self.volume.boot, INFO);
            self.ask.say("No FSINFO sector")?;
            let mut auto = ("  Not automatically creating it.", 2);
            if !matches!(named, 0 | 0xffff) {
                auto = ("  Auto-creating one.", 1);
                // Nothing else may write its marks there.
                self.ask.say(&format!(
                    "  Sector {named} cannot be one. No longer naming it."
                ))?;
                self.set_place(INFO, 0)?;
            }
            let choices = ["Create one", "Do without FSINFO"];
            if self.ask.ask(auto, &choices)? == 1 {
                let Some(sector) = self.free_reserved(1) else {
                    return self.ask.say("  There is no reserved sector for it.");
                };
                self.set_place(INFO, sector)?;
                self.info_marks(sector)?;
                self.info = Some(sector);
            }
            return Ok(());
        };
        let bytes = self.volume.read(self.sector_place(sector), 512)?;
        let wrong: Vec<String> = INFO_MARKS
            .iter()
            .filter(|&&(at, mark)| long(&bytes, at) != mark)
            .map(|&(at, mark)| {
                format!(
                    "  Offset {at}: 0x{:08x} != expected 0x{mark:08x}",
                    long(&bytes, at)
                )
            })
            .collect();
        self.info = Some(sector);
        if wrong.is_empty() {
            return Ok(());
        }
        self.ask.say(&format!(
            "FSINFO sector has bad magic number(s):\n{}",
            wrong.join("\n")
        ))?;
        let choices = ["Correct", "Don't correct (FSINFO invalid then)"];
        if self.ask.ask(("  Auto-correcting it.", 1), &choices)? == 2 {
            self.info = None;
            return Ok(());
        }
        self.info_marks(sector)
    }
    /// Make a sector one of free clusters, with an unknown count.
    fn info_marks(&mut self, sector: u32) -> Result<()> {
        let mut bytes = [0; 512];
        for (at, mark) in INFO_MARKS {
            crate::put32(&mut bytes, at, mark as usize);
        }
        crate::put32(&mut bytes, INFO_FREE, u32::MAX as usize);
        crate::put32(&mut bytes, INFO_FREE + 4, 2);
        self.repaired();
        self.volume.write(self.sector_place(sector), &bytes)
    }
    /// The count of free clusters.
    pub fn free_summary(&mut self) -> Result<()> {
        if self.volume.width != Width::ThirtyTwo {
            return Ok(());
        }
        if self.set.verbose {
            self.ask.say("Checking free cluster summary.")?;
        }
        let Some(sector) = self.info else {
            return Ok(());
        };
        let place = self.sector_place(sector) + INFO_FREE as u64;
        let noted = long(&self.volume.read(place, 4)?, 0);
        let free = (2..self.volume.count + 2)
            .filter(|&n| self.volume.link(n) == Link::Free)
            .count() as u32;
        let (text, auto, choices) = match noted {
            n if n == free => return Ok(()),
            u32::MAX => (
                format!("Free cluster summary uninitialized (should be {free})"),
                "  Auto-setting.",
                ["Set it", "Leave it uninitialized"],
            ),
            n => (
                format!("Free cluster summary wrong ({n} vs. really {free})"),
                "  Auto-correcting.",
                ["Correct", "Don't correct"],
            ),
        };
        self.ask.say(&text)?;
        // An unknown count is no damage.
        if self.set.read_only && noted == u32::MAX {
            return Ok(());
        }
        if self.ask.ask((auto, 1), &choices)? == 1 {
            self.repaired();
            self.volume.write(place, &free.to_le_bytes())?;
        }
        Ok(())
    }

    /// The mark of a volume that is in use, or was not unmounted: in the boot
    /// sector, or in the second entry of the table, where it is a missing bit.
    pub fn dirty_mark(&mut self) -> Result<()> {
        let at = self.volume.extension() + 1;
        let clean = match self.volume.width {
            Width::Twelve => 0,
            Width::Sixteen => 0x8000,
            Width::ThirtyTwo => 0x0800_0000,
        };
        let entry = self.volume.raw(1);
        let is_marked = self.volume.boot[at] & 1 != 0;
        let is_open = !self.set.atari && entry & clean != clean;
        if !(is_marked || is_open) {
            return Ok(());
        }
        self.ask
            .say("Dirty bit is set. Fs was not properly unmounted and some data may be corrupt.")?;
        if self.is_damage_left {
            return self
                .ask
                .say(" Not removing it, because not everything could be repaired.");
        }
        let choices = ["Remove dirty bit", "No action"];
        if self
            .ask
            .ask((" Automatically removing dirty bit.", 1), &choices)?
            == 1
        {
            if is_marked {
                let flags = self.volume.boot[at] & !1;
                self.set_boot(at, &[flags])?;
            }
            if is_open {
                self.volume.close(entry | clean);
                self.repaired();
            }
        }
        Ok(())
    }

    /// Find out how wide the entries of an Atari volume are, where the boot sector fits
    /// both widths: the volume is whole with one of them only. A damaged one is read with
    /// the width that GEMDOS would take if the other makes more than twice as many faults.
    /// Where files are damaged, it takes enough of them that one small file cannot be the
    /// reason. No file of more than one cluster may be whole with the other width.
    pub fn tell_width(&mut self) -> Result<()> {
        let (usual, wanted) = (self.volume.width, self.set.table);
        let Some(other) = self.volume.other_width.take() else {
            return Ok(());
        };
        if wanted > self.volume.tables {
            // The choice of the table refuses that.
            return Ok(());
        }
        let tables = match wanted {
            0 => 0..self.volume.tables,
            n => n - 1..n,
        };
        let [with_usual, with_other] = [usual, other].map(|width| {
            self.volume.set_width(width);
            let fits = tables.clone().filter_map(|n| {
                let table = self.volume.load(n).ok()?;
                self.volume.use_table(table, false);
                Some(self.reader().fit())
            });
            fits.reduce(|a, b| Fit {
                whole: a.whole.max(b.whole),
                ..a.min(b)
            })
        });
        let width = with_usual.zip(with_other).and_then(|(a, b)| {
            let spare = if a.in_files == 0 { 0 } else { SPARE };
            match (a.faults, b.faults) {
                (1.., 0) => Some(other),
                (0, 1..) => Some(usual),
                (few, many) if many > 2 * few + spare && b.whole == 0 => Some(usual),
                _ => None,
            }
        });
        let Some(width) = width else {
            return Err(fail(
                1,
                "It is not certain whether the FAT has entries of 12 bits or of 16. Say it with\n\
                 --variant=atari12 or --variant=atari16, or choose the FAT to go by with -F.",
            ));
        };
        self.volume.set_width(width);
        self.volume.use_table(Vec::new(), false);
        Ok(())
    }

    /// Choose the table to go by, and end each link that leaves the volume.
    pub fn choose_table(&mut self) -> Result<()> {
        let tables = self.volume.tables;
        let wanted = self.set.table;
        if wanted > tables {
            let line = format!("Requested FAT table {wanted} does not exist.");
            return Err(fail(1, line));
        }
        let names = ["first", "second"];
        if wanted != 0 {
            let table = self.volume.load(wanted - 1)?;
            // One that cannot be read is written again.
            let other = (0..tables)
                .find(|&n| n != wanted - 1)
                .and_then(|n| self.volume.load(n).ok());
            let differs = tables == 2 && other.as_ref() != Some(&table);
            let is_only = self.volume.only == Some(wanted - 1);
            self.ask
                .say(&format!("Using {} FAT.", names[wanted as usize - 1]))?;
            self.volume.use_table(table, differs);
            if differs {
                self.repaired();
                self.volume.other = other.filter(|_| !is_only);
            }
            if !self.volume.is_table_begun() {
                self.ask.say("Fixing first cluster in FAT.")?;
                self.volume.begin_table();
                self.repaired();
            }
            return self.end_outside_links();
        }
        if let Some(only) = self.volume.only {
            // The other one may be old, but the kernel reads the first in any case.
            let table = self.volume.load(only)?;
            let differs = self.volume.load(1 - only).ok().as_ref() != Some(&table);
            self.volume.use_table(table, differs);
            let name = names[only as usize];
            if !self.volume.is_table_begun() {
                let line = format!(
                    "Only the {name} FAT is in use, and it appears to be corrupt. Run fsck.fat \
                     with non-zero -F option."
                );
                return Err(fail(1, line));
            }
            if differs {
                self.ask.say(&format!(
                    "FATs differ, and only the {name} one is in use. Copying it to the other."
                ))?;
                self.repaired();
            }
            return self.end_outside_links();
        }
        let first = self.volume.load(0)?;
        if tables == 1 {
            self.volume.use_table(first, false);
            return self.end_outside_links();
        }
        let second = self.volume.load(1)?;
        let differ = first != second;
        self.volume.use_table(second, false);
        let is_second_begun = self.volume.is_table_begun();
        self.volume.other = Some(first);
        self.volume.swap_tables();
        let is_first_begun = self.volume.is_table_begun();
        if !(is_first_begun || is_second_begun) {
            return Err(fail(
                1,
                "Both FATs appear to be corrupt. Giving up. Run fsck.fat with non-zero -F option.",
            ));
        }
        if !differ {
            self.volume.other = None;
            return self.end_outside_links();
        }
        let use_second = if is_first_begun && is_second_begun {
            self.ask.say("FATs differ but appear to be intact.")?;
            if self.ask.is_interactive {
                self.ask.menu(&["Use first FAT", "Use second FAT"])? == 2
            } else {
                let first = self.survey().faults;
                self.volume.swap_tables();
                let second = self.survey().faults;
                self.volume.swap_tables();
                let name = names[usize::from(second < first)];
                self.ask.say(&format!("  Using {name} FAT."))?;
                second < first
            }
        } else {
            let name = names[usize::from(!is_first_begun)];
            self.ask.say(&format!("FATs differ - using {name} FAT."))?;
            !is_first_begun
        };
        if use_second {
            self.volume.swap_tables();
        }
        self.volume.resync();
        self.repaired();
        self.end_outside_links()
    }
    /// End each link that leaves the volume. Before that, free clusters that the other
    /// table marks as bad are marked in this one too. Where this one has a link, a file
    /// uses the cluster, and the mark is the older news.
    fn end_outside_links(&mut self) -> Result<()> {
        let last = self.volume.count + 1;
        let is_marked_there = |volume: &Volume, n: u32| {
            volume.link(n) == Link::Free && volume.other_link(n) == Some(Link::Bad)
        };
        let marks: Vec<u32> = (2..=last)
            .filter(|&n| is_marked_there(&self.volume, n))
            .collect();
        if !marks.is_empty() {
            let count = super::counted(marks.len() as u64, "bad cluster");
            self.ask
                .say(&format!("Keeping the marks of {count} from the other FAT."))?;
        }
        for n in marks {
            self.volume.set(n, Link::Bad);
        }
        for n in 2..=last {
            let Link::Outside(to) = self.volume.link(n) else {
                continue;
            };
            let why = if to == 1 {
                "(1)".into()
            } else {
                format!("({to} > {last})")
            };
            let other = self
                .volume
                .other_link(n)
                .filter(|l| matches!(l, Link::Next(_) | Link::End));
            let how = if other.is_some() {
                "Using the other FAT."
            } else {
                "Setting to EOF."
            };
            // The reference counts clusters from 0 in this line alone.
            self.ask
                .say(&format!("Cluster {} out of range {why}. {how}", n - 2))?;
            self.volume.set(n, other.unwrap_or(Link::End));
            self.is_cut |= other.is_none();
            self.repaired();
        }
        self.step()
    }
}

/// Whether a sector may be the copy of a boot sector, and not zeros or text.
fn is_boot_sector(b: &[u8]) -> bool {
    b[510..] == [0x55, 0xaa]
        && word(b, 11) >= 512
        && word(b, 11).is_power_of_two()
        && b[13].is_power_of_two()
        && word(b, 14) != 0
        && matches!(b[16], 1 | 2)
}
