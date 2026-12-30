//! A disk or an image file: what it is, what its table says, and writing a new one.
use crate::{
    place::{Free, Grain, Room},
    talk::{Answer, Result, Stop, Talk},
    unit::Shape,
};
use bu_part::Table;
use bu_sys::disk::Block;
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

pub enum Label {
    /// No table, or none that this program can change.
    Unknown,
    /// One file system has the whole disk.
    Loop(Option<&'static str>),
    Table(Box<Table>),
}

pub struct Disk {
    pub path: PathBuf,
    file: File,
    /// Whether the file can only be read.
    read_only: bool,
    is_device: bool,
    pub shape: Shape,
    /// The heads and the sectors of a track of the disk itself. The shape can have those by
    /// which the table counts.
    own: [u64; 2],
    /// The bytes of a sector of the medium itself.
    pub physical: u64,
    pub model: String,
    pub transport: &'static str,
    /// What the disk needs at least, and what it is fastest with.
    pub least: Grain,
    pub best: Grain,
    /// Whether new partitions of a DOS table are whole cylinders.
    pub cylinders: bool,
}

/// The model of a device, and how it is connected.
fn model(device: u64) -> (String, &'static str) {
    let (major, minor) = bu_mount::device(device);
    let dir = bu_probe::entry::sysfs(Path::new("/"), major, minor);
    let name = fs::canonicalize(&dir).unwrap_or(dir.clone());
    let name = name.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let read = |file: &str| {
        let text = fs::read_to_string(dir.join(file)).unwrap_or_default();
        text.trim().to_owned()
    };
    let known = |model: &str, transport| (model.to_owned(), transport);
    let starts = |start: &str| name.starts_with(start);
    match () {
        () if dir.join("partition").exists() => known("Unknown", "unknown"),
        () if starts("loop") => known("Loopback device", "loopback"),
        () if starts("vd") => known("Virtio Block Device", "virtblk"),
        () if starts("nvme") => (read("device/model"), "nvme"),
        () if starts("mmcblk") => (format!("{} {}", read("device/type"), read("device/name")), "sd/mmc"),
        () if starts("md") => known("Linux Software RAID Array", "md"),
        () if starts("dm-") => known("Linux device-mapper", "dm"),
        () if starts("sd") => (format!("{} {}", read("device/vendor"), read("device/model")), "scsi"),
        () => known("Unknown", "unknown"),
    }
}

fn reason(e: &io::Error) -> String {
    bu_diag::file_error(e)
}

impl Disk {
    /// One that is only listed can be in use without a warning: Breenix does not open the disk of
    /// a mounted file system for writing.
    pub fn open(name: &Path, cylinders: bool, listed: bool, talk: &mut Talk) -> Result<Self> {
        let shown = name.display();
        let meta = match fs::metadata(name) {
            Ok(meta) => meta,
            Err(e) => return talk.error(format!("Could not stat device {shown} - {}.", reason(&e))),
        };
        // The names below /dev/mapper say more than the ones that they lead to.
        let path = match name.starts_with("/dev/mapper") {
            true => name.to_owned(),
            false => fs::canonicalize(name).unwrap_or_else(|_| name.to_owned()),
        };
        let shown = path.display();
        let (file, read_only) = match bu_probe::image_shared(&path) {
            Ok(file) => (file, false),
            Err(e) => match bu_probe::image(&path, false) {
                Ok(file) if listed && e.kind() == io::ErrorKind::ResourceBusy => (file, true),
                Ok(file) => {
                    let why = reason(&e);
                    talk.warn(format!("Unable to open {shown} read-write ({why}).  {shown} has been opened read-only."))?;
                    (file, true)
                }
                Err(_) => return talk.error(format!("Error opening {shown}: {}", reason(&e))),
            },
        };
        let is_device = !meta.is_file();
        if is_device {
            // What the kernel kept of the disk can be older than the disk.
            let _ = Block::Flush.apply(file.as_fd());
        }
        let sector = bu_probe::sector(&file)?;
        let sectors = bu_probe::size(&file)? / sector;
        if sectors < 2 {
            return talk.error(format!("The device {shown} is so small that it cannot possibly store a file system or partition table.  Perhaps you selected the wrong device?"));
        }
        let read = |what: Block| what.send(file.as_fd(), 0).ok().filter(|n| *n > 0).map(|n| n as u64);
        let physical = read(Block::PhysicalSector).unwrap_or(sector);
        let [heads, track] = if is_device { [255, 63] } else { [4, 32] };
        let (model, transport) = match is_device {
            true => model(meta.rdev()),
            false => (String::new(), "file"),
        };
        let offset = read(Block::Misalignment).unwrap_or(0) / sector;
        let usual = (1 << 20) / sector;
        let least = read(Block::LeastRequest).unwrap_or(physical).max(physical) / sector;
        let best = read(Block::BestRequest).unwrap_or(0) / sector;
        let best = if best == 0 || usual % best == 0 { usual } else { best };
        let grain = |size: u64| Grain { offset: offset % size.max(1), size: size.max(1), old: None };
        Ok(Self {
            path,
            file,
            read_only,
            is_device,
            shape: Shape { sector, sectors, heads, track },
            own: [heads, track],
            physical,
            model,
            transport,
            least: grain(least),
            best: grain(best),
            cylinders,
        })
    }

    /// Read the table, and count as it does.
    fn load(&mut self) -> io::Result<Option<Table>> {
        let mut table = Table::load(&mut self.file)?;
        if let Some(table) = &mut table {
            let told = table.told_geometry().filter(|_| !table.gpt);
            self.count(table, told.map(|told| told.map(|n| n as u64)));
        }
        Ok(table)
    }
    fn count(&mut self, table: &mut Table, geometry: Option<[u64; 2]>) {
        let geometry = geometry.unwrap_or(self.own);
        [self.shape.heads, self.shape.track] = geometry;
        table.geometry = geometry.map(|n| n as usize);
    }

    /// Read the table, and tell what is wrong with it. The user can refuse one that is damaged,
    /// or have it repaired.
    pub fn read(&mut self, talk: &mut Talk) -> Result<Label> {
        let shown = self.path.display().to_string();
        let bad = |talk: &mut Talk, text: &str| {
            talk.next.clear();
            match talk.error::<()>(text) {
                Err(Stop::Failed) => Ok(Label::Unknown),
                Err(e) => Err(e),
                Ok(()) => Ok(Label::Unknown),
            }
        };
        let none = format!("{shown}: unrecognised disk label");
        let table = match self.load() {
            Ok(table) => table,
            Err(e) if e.raw_os_error().is_some() => {
                return bad(talk, &format!("{} during read on {shown}", reason(&e)));
            }
            Err(_) if self.has_gpt()? => {
                return bad(talk, "Both the primary and backup GPT tables are corrupt.  Try making a fresh table, and using Parted's rescue feature to recover partitions.");
            }
            Err(e) => return bad(talk, &format!("{shown}: {}", reason(&e))),
        };
        let other = partprobe::other_kind(&mut self.file)?;
        if let Some(kind) = other.filter(|kind| table.is_none() || *kind == "pc98") {
            return bad(talk, &format!("{shown}: the disk label of the type {kind} is not supported"));
        }
        let Some(mut table) = table else {
            if partprobe::is_loop(&mut self.file)? {
                let system = partprobe::file_system(&self.file, 0, self.shape.bytes())?;
                return Ok(Label::Loop(system));
            }
            return bad(talk, &none);
        };
        if let Err(e) = table.readable() {
            return bad(talk, &format!("{shown}: {}", reason(&e)));
        }
        // The mark of a GPT that is not there. Who changes this table could still lose one.
        if !table.gpt && self.has_gpt()? {
            return bad(talk, &none);
        }
        // A file system that covers the whole disk has a boot sector that ends as a table does.
        let whole = table.parts().all(|(_, p)| p.start == 0);
        if !table.gpt && whole && partprobe::is_loop(&mut self.file)? {
            let system = partprobe::file_system(&self.file, 0, self.shape.bytes())?;
            if matches!(system, Some("fat12" | "fat16" | "fat32" | "ntfs")) {
                return Ok(Label::Loop(system));
            }
        }
        for note in table.notes.iter().filter(|note| note.contains("corrupt")) {
            if talk.ask(&format!("Error: {note}"), &[Answer::Ok, Answer::Cancel])? == Answer::Cancel {
                return Ok(Label::Unknown);
            }
        }
        // The second copy is not at the end, or the table lets no partition go up to it. It has
        // room for 128 entries, also when there are fewer.
        let room = (table.low() as u64).max(2 + (1 << 14) / self.shape.sector);
        let end = self.shape.sectors.saturating_sub(room) as usize;
        let [old, last] = [table.sectors, table.last];
        let mut fix = |text: &str| -> Result<bool> {
            Ok(talk.ask(text, &[Answer::Fix, Answer::Ignore])? == Answer::Fix)
        };
        // One who made the disk longer knows it. A table that also ends early is odd.
        let is_odd = table.displaced && last as u64 + room != old as u64;
        let moves = is_odd && fix("Error: The backup GPT table is not at the end of the disk, as it should be.  Fix, by moving the backup to the end (and removing the old backup)?")?;
        let more = if table.gpt { end.saturating_sub(last) } else { 0 };
        let text = format!("Warning: Not all of the space available to {shown} appears to be used, you can fix the GPT to use all of the space (an extra {more} blocks) or continue with the current setting? ");
        let grows = more > 0 && fix(&text)?;
        if moves || grows {
            table.grow(self.shape.sectors as usize);
            table.last = if grows { end } else { last };
            self.write(&mut table, talk)?;
            // The old backup would only confuse who finds it.
            if table.sectors > old {
                let blank = vec![0; self.shape.sector as usize];
                self.put(&[((old as u64 - 1) * self.shape.sector, blank)], talk)?;
            }
        }
        Ok(Label::Table(Box::new(table)))
    }

    /// Whether the first sector says that a GPT follows.
    fn has_gpt(&mut self) -> Result<bool> {
        let mut start = [0; 512];
        self.file.seek(SeekFrom::Start(0))?;
        self.file.read_exact(&mut start)?;
        let entries = start[446..510].chunks_exact(16);
        Ok(start[510..] == [85, 170] && entries.map(|e| e[4]).any(|kind| kind == 0xee))
    }

    /// Whether anything is on the disk that a new table would hide or destroy.
    pub fn has_something(&mut self) -> Result<bool> {
        let other = partprobe::other_kind(&mut self.file)?.is_some();
        Ok(other || partprobe::is_loop(&mut self.file)? || !bu_probe::probe(&mut self.file)?.is_empty())
    }

    /// The name of the device of a partition.
    pub fn partition(&self, number: usize) -> String {
        let disk = self.path.display().to_string();
        let gap = if disk.ends_with(|c: char| c.is_ascii_digit()) { "p" } else { "" };
        format!("{disk}{gap}{number}")
    }

    /// Whether these sectors are in use, or the disk as a whole. Nobody can tell of a system
    /// without the means for that, so there they are.
    pub fn is_used(&self, part: Free) -> bool {
        let Some(held) = bu_probe::held(&self.path, &self.file, false) else {
            return true;
        };
        let [from, to] = [part[0], part[1] + 1].map(|at| at * self.shape.sector);
        held.parts.iter().any(|&range| {
            let all = range == bu_probe::WHOLE;
            all || range[0] < to && from < range[1]
        })
    }
    /// Whether any part of the disk is in use.
    pub fn is_any_used(&self) -> bool {
        self.is_used([0, self.shape.sectors - 1])
    }

    /// Refuse to change a disk that can only be read.
    pub fn need_write(&self, talk: &mut Talk) -> Result<()> {
        if !self.read_only {
            return Ok(());
        }
        let shown = self.path.display();
        talk.error(format!("Can't write to {shown}, because it is opened read-only."))
    }

    /// Do a step that writes, again as often as the user asks for that after an error.
    fn try_write(
        &mut self,
        talk: &mut Talk,
        mut step: impl FnMut(&mut File) -> io::Result<()>,
    ) -> Result<()> {
        self.need_write(talk)?;
        while let Err(e) = step(&mut self.file) {
            let text = format!("Error: {} during write on {}", reason(&e), self.path.display());
            if talk.ask(&text, &[Answer::Retry, Answer::Cancel])? != Answer::Retry {
                return Err(Stop::Failed);
            }
        }
        Ok(())
    }

    /// Write bytes at these places.
    fn put(&mut self, all: &[(u64, Vec<u8>)], talk: &mut Talk) -> Result<()> {
        self.try_write(talk, |file| {
            for (at, bytes) in all {
                file.seek(SeekFrom::Start(*at))?;
                file.write_all(bytes)?;
            }
            file.sync_all()
        })
    }

    /// Write the table, and give its partitions to the kernel.
    pub fn write(&mut self, table: &mut Table, talk: &mut Talk) -> Result<()> {
        self.need_write(talk)?;
        // What is wrong with the table is no error of the disk, and nothing is written then.
        if let Err(e) = table.check(&mut self.file) {
            return talk.error(reason(&e));
        }
        self.try_write(talk, |file| table.save(file))?;
        // What counts from now on is what the disk has.
        match self.load() {
            Ok(Some(new)) => *table = new,
            _ => return talk.error(format!("{} does not have the new table.", self.path.display())),
        }
        if !self.is_device {
            return Ok(());
        }
        let refused = match table.inform(&self.file) {
            Ok(refused) => refused,
            Err(e) => return talk.error(format!("The kernel did not take the partitions of {}: {}", self.path.display(), reason(&e))),
        };
        if refused.is_empty() {
            return Ok(());
        }
        let mut numbers: Vec<_> = refused.iter().map(|r| r.1).collect();
        numbers.sort_unstable();
        numbers.dedup();
        let numbers: Vec<_> = numbers.iter().map(u32::to_string).collect();
        let text = format!(
            "Error: Partition(s) {} on {} have been written, but we have been unable to inform the kernel of the change, probably because it/they are in use.  As a result, the old partition(s) will remain in use.  You should reboot now before making further changes.",
            numbers.join(", "),
            self.path.display()
        );
        match talk.ask_user(&text, &[Answer::Ignore, Answer::Cancel])? {
            Answer::Ignore => Ok(()),
            _ => Err(Stop::Failed),
        }
    }

    /// Write a new table, and clear what stood at both ends of the disk, so that no one takes
    /// the disk for what it was.
    pub fn write_new(&mut self, table: &mut Table, talk: &mut Talk) -> Result<()> {
        self.need_write(talk)?;
        self.count(table, None);
        if let Err(e) = table.check(&mut self.file) {
            return talk.error(reason(&e));
        }
        const ENDS: u64 = 19;
        let count = ENDS.min(self.shape.sectors / 2);
        let blank = vec![0; (count * self.shape.sector) as usize];
        let behind = (self.shape.sectors - count) * self.shape.sector;
        self.put(&[(behind, blank.clone()), (0, blank)], talk)?;
        self.write(table, talk)
    }

    /// The free parts of the disk that are worth showing: those in the extended partition, or
    /// those outside.
    pub fn shown(&self, table: &Table, logical: bool) -> Vec<Free> {
        let [cylinder, track] = [self.shape.cylinder(), self.shape.track];
        let low = table.low() as u64;
        let (mut from, last) = match table.extended() {
            _ if table.gpt && logical => return Vec::new(),
            _ if table.gpt => (low, self.shape.sectors - low),
            _ if !logical => (track, self.shape.sectors - 1),
            Some((_, p)) => (p.start as u64 + track, p.last() as u64),
            None => return Vec::new(),
        };
        let mut free = Vec::new();
        for [start, end] in used(table, logical) {
            // The rest of the cylinder before a logical partition is for its boot record. That
            // of the first one is where the extended partition starts, and it only has the rest
            // of a cylinder with a whole track.
            let record = start.saturating_sub(1) / cylinder * cylinder;
            let start = match logical && (!is_first(table, start) || start - record >= track) {
                true => record,
                false => start,
            };
            if from < start {
                free.push([from, start - 1]);
            }
            from = from.max(end + 1);
        }
        if from <= last {
            free.push([from, last]);
        }
        free
    }

    /// Where a new partition can be.
    pub fn room(&self, table: &Table, logical: bool) -> Room {
        let used = used(table, logical);
        let shown = self.shown(table, logical);
        let outer = table.extended().filter(|_| logical).map_or(0, |(_, p)| p.start as u64);
        // A logical partition has a sector for its boot record before it. Only the first of them
        // has it where the extended partition starts.
        let record = u64::from(logical);
        let (mut from, last) = match table.extended() {
            _ if !logical => (table.first as u64, table.last as u64),
            Some((_, p)) => (p.start as u64 + 1 + u64::from(!used.is_empty()), p.last() as u64),
            None => return Room { free: Vec::new(), shown, used, sectors: self.shape.sectors, outer },
        };
        let mut free = Vec::new();
        for &[start, end] in &used {
            let before = if is_first(table, start) { 0 } else { record };
            if from + before < start {
                free.push([from, start - 1 - before]);
            }
            from = from.max(end + 1 + record);
        }
        if from <= last {
            free.push([from, last]);
        }
        Room { free, shown, used, sectors: self.shape.sectors, outer }
    }

    /// The file systems of the partitions, by their first sector.
    pub fn systems(&self, table: &Table) -> Vec<(usize, Option<&'static str>)> {
        let size = self.shape.sector;
        let one = |p: &bu_part::Partition| {
            let found = partprobe::file_system(&self.file, p.start as u64 * size, p.size as u64 * size);
            (p.start, found.unwrap_or(None))
        };
        table.parts().filter(|(_, p)| !p.extended()).map(|(_, p)| one(p)).collect()
    }

    /// The file system that starts at this sector, and its last sector.
    pub fn system_at(&self, at: u64) -> Option<(&'static str, u64)> {
        let size = self.shape.sector;
        let left = (self.shape.sectors - at) * size;
        let name = partprobe::file_system(&self.file, at * size, left).ok()??;
        let mut part = bu_probe::Window::new(&self.file, at * size, left);
        let found = bu_probe::identify(&mut part).ok()?;
        let bytes = found.iter().map(|s| s.block * s.blocks).max()?;
        let last = at + bytes.div_ceil(size).checked_sub(1)?;
        (bytes > 0 && last < self.shape.sectors).then_some((name, last))
    }

    /// What these sectors have, as far as the disk goes.
    pub fn bytes(&self, at: u64, count: u64) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut file = &self.file;
        file.seek(SeekFrom::Start(at * self.shape.sector))?;
        file.take(count * self.shape.sector).read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

/// Whether the logical partition that starts here is the first one that was made.
fn is_first(table: &Table, start: u64) -> bool {
    let first = table.slots.get(4).filter(|_| !table.gpt).and_then(Option::as_ref);
    first.is_some_and(|p| p.start as u64 == start)
}

/// The sectors of the partitions in the extended one, or of the others, in their order.
fn used(table: &Table, logical: bool) -> Vec<Free> {
    let parts = table.parts().filter(|(i, _)| table.gpt || (*i > 4) == logical);
    let mut used: Vec<_> = parts.map(|(_, p)| [p.start as u64, p.last() as u64]).collect();
    used.sort_unstable();
    used
}

/// Whether a device is a disk of its own, for a list of them. Breenix names its disks disk0 and on.
pub fn is_disk(name: &str) -> bool {
    let start = |start: &&str| name.starts_with(*start);
    ["sd", "hd", "vd", "xvd", "nvme", "mmcblk", "md", "dm-", "disk"].iter().any(|s| start(&s))
}

/// The disks of the system.
pub fn all() -> io::Result<Vec<PathBuf>> {
    let root = Path::new("/");
    let mut found = Vec::new();
    for device in bu_probe::devices::list(root)? {
        let own = root.join("sys/class/block").join(&device.name);
        let path = device.path(root);
        if is_disk(&device.name.to_string_lossy())
            && !own.join("partition").exists()
            && fs::metadata(&path).is_ok_and(|m| m.file_type().is_block_device())
        {
            found.push(path);
        }
    }
    Ok(found)
}
