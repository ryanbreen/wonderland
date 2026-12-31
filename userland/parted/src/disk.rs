//! A disk or an image file: what it is, what its table says, and writing a new one.
use crate::{
    place::{Free, Grain},
    show::plain,
    start,
    talk::{Answer, Result, Stop, Talk},
    unit::Shape,
};
use bu_part::{
    reader::{Damage, Reading, State},
    Part, Scheme, Table,
};
use bu_probe::{Held, Lock};
use bu_sys::disk::Block;
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// What parted leaves at the start of a disk that has no table.
const NO_TABLE: &[u8] = b"GNU Parted Loopback 0";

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
    /// The sectors of the table that the user has seen, which is the one that a command changes.
    seen: State,
    /// The partitions of that table as the kernel would have them.
    spans: Vec<Known>,
    /// The partitions in use that the user has agreed to change, by their numbers.
    pub agreed: Vec<u32>,
    /// Whether a table was written.
    pub is_changed: bool,
}

/// The number of a partition, with its first byte and its size.
type Known = (u32, [u64; 2]);

/// Bytes, and where they go.
type Bytes = Vec<(u64, Vec<u8>)>;

/// How long a change waits for another program to be done with the disk.
const PATIENCE: Duration = Duration::from_secs(5);
/// The same for one that only looks at a partition.
const GLANCE: Duration = Duration::from_secs(1);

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
        let (model, transport) = match is_device {
            true => model(meta.rdev()),
            false => (String::new(), "file"),
        };
        // Nobody tells those of an image or of a loop device, and scripts know these.
        let [heads, track] = match transport {
            "file" => [4, 32],
            "loopback" => [255, sector / 512 + 1],
            _ => [255, 63],
        };
        let offset = read(Block::Misalignment).unwrap_or(0) / sector;
        let usual = (1 << 20) / sector;
        let least = read(Block::LeastRequest).unwrap_or(physical).max(physical) / sector;
        let best = read(Block::BestRequest).unwrap_or(0) / sector;
        let best = if best == 0 || usual % best == 0 { usual } else { best };
        let grain = |size: u64| Grain { offset: offset % size.max(1), size: size.max(1), ..Grain::NONE };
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
            seen: State::new(),
            spans: Vec::new(),
            agreed: Vec::new(),
            is_changed: false,
        })
    }

    /// A new table without partitions. One that counts cylinders has those of this disk.
    pub fn new_table(&self, scheme: Scheme) -> io::Result<Table> {
        let mut table = Table::new(self.shape.sectors as usize, scheme, self.shape.sector as usize)?;
        if matches!(scheme, Scheme::Dos | Scheme::Gpt) {
            table.first = table.low();
            return Ok(table);
        }
        table.shape_near(self.own.map(|n| n as usize))?;
        match scheme {
            Scheme::Sun => table.add_sun_whole(),
            Scheme::Sgi => {
                table.add_sgi_info();
                table.own.marks = [crate::kind::NO_MARK; 2];
                table.set_boot_file("")?;
            }
            Scheme::Bsd => table.put_in_first_sector(),
            _ => {}
        }
        Ok(table)
    }

    /// The name of the disk as a message shows it.
    pub fn name(&self) -> String {
        plain(&self.path.to_string_lossy())
    }

    /// See what the disk has, and count as its table does. A change starts from this.
    fn look(&mut self) -> io::Result<Reading> {
        let mut reading = Reading::read(&mut self.file, &Scheme::ALL)?;
        if let Some(table) = &mut reading.table {
            let told = match table.scheme {
                Scheme::Dos => table.told_geometry(),
                Scheme::Sun | Scheme::Amiga => Some([table.own.shape[1], table.own.shape[2]]),
                _ => None,
            };
            let told = told.filter(|told| !told.contains(&0));
            self.count(table, told.map(|told| told.map(|n| n as u64)));
            table.count_by(table.geometry);
            table.show_files();
            if table.scheme == Scheme::Bsd {
                table.spare_label();
            }
        }
        self.seen = reading.state().clone();
        self.spans = reading.table.as_ref().map(Table::spans).unwrap_or_default();
        Ok(reading)
    }
    fn count(&mut self, table: &mut Table, geometry: Option<[u64; 2]>) {
        let geometry = geometry.unwrap_or(self.own);
        [self.shape.heads, self.shape.track] = geometry;
        table.geometry = geometry.map(|n| n as usize);
    }

    /// Read the table, and tell what is wrong with it. The user can refuse one that is damaged,
    /// or have it repaired.
    pub fn read(&mut self, talk: &mut Talk) -> Result<Label> {
        let shown = self.name();
        let bad = |talk: &mut Talk, text: &str| {
            talk.next.clear();
            match talk.error::<()>(text) {
                Err(Stop::Failed) => Ok(Label::Unknown),
                Err(e) => Err(e),
                Ok(()) => Ok(Label::Unknown),
            }
        };
        let none = format!("{shown}: unrecognised disk label");
        let reading = match self.look() {
            Ok(reading) => reading,
            Err(e) => return bad(talk, &format!("{} during read on {shown}", reason(&e))),
        };
        if let Some(kind) = reading.other {
            let why = if kind == "aix" { "is not supported" } else { "does not hold together" };
            return bad(talk, &format!("{shown}: the disk label of the type {kind} {why}"));
        }
        if reading.is_whole() {
            return Ok(Label::Loop(reading.system));
        }
        let warnings = reading.warnings();
        let mut table = match (reading.table, reading.damage) {
            (Some(table), None) => table,
            (_, None | Some(Damage::Missing)) => return bad(talk, &none),
            (_, Some(Damage::Corrupt)) => {
                return bad(talk, "Both the primary and backup GPT tables are corrupt.  Try making a fresh table, and using Parted's rescue feature to recover partitions.");
            }
            (_, Some(Damage::Because(why))) => return bad(talk, &format!("{shown}: {why}")),
        };
        for warning in warnings {
            // Of a disk that has grown, the questions below tell.
            let grown = table.displaced && (warning == bu_part::DISPLACED || warning.contains("PMBR size"));
            if warning.contains("corrupt") {
                if talk.ask(&format!("Error: {warning}"), &[Answer::Ok, Answer::Cancel])? == Answer::Cancel {
                    return Ok(Label::Unknown);
                }
            } else if !grown {
                talk.warn(warning)?;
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
        let more = if table.is_gpt() { end.saturating_sub(last) } else { 0 };
        let text = format!("Warning: Not all of the space available to {shown} appears to be used, you can fix the GPT to use all of the space (an extra {more} blocks) or continue with the current setting? ");
        let grows = more > 0 && fix(&text)?;
        if moves || grows {
            table.grow(self.shape.sectors as usize);
            table.last = if grows { end } else { last };
            // The old backup would only confuse who finds it.
            let mut after = Bytes::new();
            if table.sectors > old {
                after.push(((old as u64 - 1) * self.shape.sector, vec![0; self.shape.sector as usize]));
            }
            self.commit(&mut table, [Bytes::new(), after], false, talk)?;
        }
        Ok(Label::Table(Box::new(table)))
    }

    /// What the disk has now, for a new table that takes its place: whether anything would be
    /// lost, and the sectors to be cleared. If the user has seen a table, it must be this one.
    pub fn old(&mut self, is_seen: bool, talk: &mut Talk) -> Result<(bool, Vec<bu_part::reader::Run>)> {
        let seen = std::mem::take(&mut self.seen);
        let reading = self.look()?;
        if is_seen && *reading.state() != seen {
            return self.changed(talk);
        }
        Ok((!reading.is_blank(), reading.remains().to_vec()))
    }

    /// Whether this is only a partition of a disk.
    pub fn is_partition(&self) -> Result<bool> {
        let (major, minor) = bu_mount::device(self.file.metadata()?.rdev());
        Ok(self.is_device && bu_probe::entry::is_partition(Path::new("/"), major, minor))
    }

    /// The name of the device of a partition.
    pub fn partition(&self, number: usize) -> String {
        let disk = self.name();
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
        let shown = self.name();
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
            let text = format!("Error: {} during write on {}", reason(&e), self.name());
            if talk.ask(&text, &[Answer::Retry, Answer::Cancel])? != Answer::Retry {
                return Err(Stop::Failed);
            }
        }
        Ok(())
    }

    /// Write bytes at these places.
    fn put(&mut self, all: &[(u64, Vec<u8>)], talk: &mut Talk) -> Result<()> {
        if all.is_empty() {
            return Ok(());
        }
        self.try_write(talk, |file| {
            for (at, bytes) in all {
                file.seek(SeekFrom::Start(*at))?;
                file.write_all(bytes)?;
            }
            file.sync_all()
        })
    }

    /// The partitions in use that this table takes away, moves, or cuts, or whose number it gives
    /// to another. The kernel would refuse that.
    fn in_the_way(&self, table: &Table, held: Option<&Held>) -> io::Result<Vec<u32>> {
        let (major, minor) = bu_mount::device(self.file.metadata()?.rdev());
        let known = self.is_device.then(|| bu_probe::entry::partitions(Path::new("/"), major, minor)).flatten();
        let new = table.spans();
        let changes = |(number, [start, size]): &Known| {
            let after = new.iter().find(|(n, _)| n == number);
            after.is_none_or(|(_, after)| after[0] != *start || after[1] < *size)
        };
        // Where the system does not tell, a partition can be in use.
        let is_used = |[start, size]: [u64; 2]| {
            held.is_none_or(|held| held.parts.iter().any(|part| part[0] < start + size && start < part[1]))
        };
        let old = known.unwrap_or_else(|| self.spans.clone()).into_iter();
        let mut found: Vec<_> = old.filter(changes).filter(|(_, span)| is_used(*span)).map(|(n, _)| n).collect();
        found.sort_unstable();
        Ok(found)
    }

    /// Ask before a partition in use changes. A script gets an error.
    pub fn ask_for(&mut self, number: u32, talk: &mut Talk) -> Result<()> {
        if self.agreed.contains(&number) {
            return Ok(());
        }
        let text = format!(
            "Warning: Partition {} is being used. Are you sure you want to continue?",
            self.partition(number as usize)
        );
        if talk.ask(&text, &[Answer::Yes, Answer::No])? != Answer::Yes {
            return Err(Stop::Failed);
        }
        self.agreed.push(number);
        Ok(())
    }

    /// Have the disk alone for a change: claim a device, as far as nobody else uses a part of
    /// it, and lock an image file. Another one who changes the disk now is waited for.
    fn claim(&self, talk: &mut Talk) -> Result<(Option<Lock>, Option<Held>)> {
        let started = Instant::now();
        let mut held;
        loop {
            held = bu_probe::held(&self.path, &self.file, false);
            let is_busy = held.as_ref().is_some_and(|held| held.parts.contains(&bu_probe::WHOLE));
            if !self.is_device || !is_busy || started.elapsed() > PATIENCE {
                break;
            }
            drop(held);
            std::thread::sleep(Duration::from_millis(50));
        }
        let lock = bu_probe::lock_briefly(&self.file, PATIENCE)?;
        // Who has the lock of a device can be the one that runs this command.
        if lock.is_none() && !self.is_device {
            return talk.error(format!("{} is locked by another program.  Nothing was written.", self.name()));
        }
        Ok((lock, held))
    }

    /// End a command because the table is no longer the one that the user has seen.
    fn changed<T>(&self, talk: &mut Talk) -> Result<T> {
        let text = format!("Another program has changed the table of {} since it was read.  Nothing was written.", self.name());
        let _: Result<()> = talk.error(text);
        Err(Stop::Changed)
    }

    /// Write the table, and give its partitions to the kernel. A disk with a DOS table that has
    /// nothing to start from gets it.
    pub fn write(&mut self, table: &mut Table, talk: &mut Talk) -> Result<()> {
        let mut after = Bytes::new();
        if table.is_dos() && self.bytes(0, 1)?.iter().take(start::ROOM).all(|b| *b == 0) {
            after.push((0, start::code()));
        }
        self.commit(table, [Bytes::new(), after], false, talk)
    }

    /// Write the table with these other bytes before and after it, if the disk still has what
    /// the user has seen. IS_AGREED tells that every partition can change.
    fn commit(&mut self, table: &mut Table, [before, after]: [Bytes; 2], is_agreed: bool, talk: &mut Talk) -> Result<()> {
        self.need_write(talk)?;
        // What is wrong with the table is no error of the disk, and nothing is written then.
        if let Err(e) = table.check(&mut self.file) {
            return talk.error(reason(&e));
        }
        if !is_agreed {
            let held = bu_probe::held(&self.path, &self.file, false);
            for number in self.in_the_way(table, held.as_ref())? {
                self.ask_for(number, talk)?;
            }
        }
        let (lock, held) = self.claim(talk)?;
        let agreed = std::mem::take(&mut self.agreed);
        let seen = std::mem::take(&mut self.seen);
        let other = Reading::read(&mut self.file, &Scheme::ALL)?;
        if *other.state() != seen {
            return self.changed(talk);
        }
        let used = self.in_the_way(table, held.as_ref())?;
        if let Some(number) = used.into_iter().find(|n| !is_agreed && !agreed.contains(n)) {
            let name = self.partition(number as usize);
            return talk.error(format!("Partition {name} has come into use.  Nothing was written."));
        }
        self.put(&before, talk)?;
        self.try_write(talk, |file| table.save(file))?;
        self.is_changed = true;
        self.put(&after, talk)?;
        // What counts from now on is what the disk has.
        match self.look() {
            Ok(Reading { table: Some(new), .. }) => *table = new,
            Ok(reading) if reading.is_marked => {}
            _ => return talk.error(format!("{} does not have the new table.", self.name())),
        }
        // The kernel drops no partition that is open here. The claim on the disk stays.
        let claim = held.map(Held::whole);
        let done = self.inform(table, talk);
        drop((claim, lock));
        done
    }

    fn inform(&self, table: &Table, talk: &mut Talk) -> Result<()> {
        if !self.is_device {
            return Ok(());
        }
        // Whoever looks at each new partition can have one open for a moment.
        let started = Instant::now();
        let is_busy = |all: &[bu_probe::Refused]| all.iter().any(|r| r.2.kind() == io::ErrorKind::ResourceBusy);
        let refused = loop {
            match table.inform(&self.file) {
                Ok(refused) if !is_busy(&refused) || started.elapsed() > GLANCE => break refused,
                Ok(_) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return talk.error(format!("The kernel did not take the partitions of {}: {}", self.name(), reason(&e))),
            }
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
            self.name()
        );
        match talk.ask_user(&text, &[Answer::Ignore, Answer::Cancel])? {
            Answer::Ignore => Ok(()),
            _ => Err(Stop::Failed),
        }
    }

    /// Write a new table, and clear what the old one leaves, so that no one takes the disk for
    /// what it was. IS_LOOP asks for the text that stands for no table instead of this one, and
    /// IS_AGREED tells that the user knows of partitions in use.
    pub fn write_new(
        &mut self,
        table: &mut Table,
        is_loop: bool,
        remains: &[bu_part::reader::Run],
        is_agreed: bool,
        talk: &mut Talk,
    ) -> Result<()> {
        if table.is_dos() || table.is_gpt() {
            self.count(table, None);
        }
        // What is left of a GPT is among the remains, unless a partition has it.
        table.spare = true;
        let size = self.shape.sector;
        let mut clear: Bytes = remains.iter().map(|[at, count]| (at * size, vec![0; (count * size) as usize])).collect();
        // The start goes last: until then, the first copy of a GPT is whole.
        clear.reverse();
        // What starts from the disk belongs to the table that was there.
        let after = match table.scheme {
            _ if is_loop => {
                let mut sector = NO_TABLE.to_vec();
                sector.resize(size as usize, 0);
                vec![(0, sector)]
            }
            Scheme::Dos => vec![(0, start::code())],
            Scheme::Gpt => vec![(0, vec![0; start::ROOM])],
            _ => Bytes::new(),
        };
        self.commit(table, [clear, after], is_agreed, talk)
    }

    /// The file systems of the partitions, by their first sector.
    pub fn systems(&self, table: &Table) -> Vec<(usize, Option<&'static str>)> {
        let size = self.shape.sector;
        let one = |p: &bu_part::Partition| {
            let found = bu_probe::system(&self.file, p.start as u64 * size, p.size as u64 * size);
            (p.start, found.unwrap_or(None))
        };
        // The files of a volume header are too small for one.
        let is_file = |i: usize| table.scheme == Scheme::Sgi && i > 16;
        let parts = table.parts().filter(|(i, _)| table.part(i - 1) != Part::Extended && !is_file(*i));
        parts.map(|(_, p)| one(p)).collect()
    }

    /// The file system that starts at this sector, and its last sector.
    pub fn system_at(&self, at: u64) -> Option<(&'static str, u64)> {
        let size = self.shape.sector;
        let left = (self.shape.sectors - at) * size;
        let name = bu_probe::system(&self.file, at * size, left).ok()??;
        let mut part = bu_probe::Window::new(&self.file, at * size, left);
        let found = bu_probe::identify(&mut part).ok()?;
        let bytes = found.iter().filter_map(bu_probe::Signature::bytes).max()?;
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
