//! The check of a volume of ext2, ext3, or ext4: first the journal and what was
//! left to do for deleted files, then five passes over the inodes, the entries
//! of directories, the way to each directory, the links, and the bitmaps. The
//! format is from the kernel.org ext4 documentation.
mod folders;
mod groups;
mod inodes;
mod journal;
mod maps;
mod names;
mod orphans;
mod tree;
mod volume;

use super::header::{date, missing};
use super::layout::*;
use super::*;
use std::io::ErrorKind;
use volume::{End, Volume};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Read,
    Yes,
    Preen,
    Ask,
}
/// What a checked filesystem has.
pub struct Counts {
    pub blocks: usize,
    pub inodes: usize,
    pub free: usize,
    pub unused: usize,
}
/// What kinds of files the inodes in use are, and how they lie.
#[derive(Clone, Default)]
pub struct Census {
    /// By the type that a directory entry gives them.
    pub kinds: [usize; 8],
    /// Symbolic links whose target is in the inode.
    pub fast: usize,
    /// Names of files past the first one.
    pub links: usize,
    pub large: usize,
    pub bad: usize,
    /// Directories in more than one piece.
    pub scattered: usize,
    /// Files with single, double, and triple blocks of pointers.
    pub pointers: [usize; 3],
    /// Files by how deep their trees of extents are.
    pub depths: Vec<usize>,
}
/// Why a check ended before its last pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Halt {
    /// A check without questions met what it must not decide.
    Stopped,
    /// What was left makes the rest of the check meaningless.
    Aborted,
    /// The journal cannot be used.
    Journal,
    /// The journal is on another device.
    Elsewhere,
    /// The superblock cannot be true.
    Superblock,
    /// The volume was refused after a question about it.
    Refused,
    /// The check begins again, with what was found so far.
    Restart,
}
impl std::fmt::Display for Halt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the check ended early")
    }
}
impl std::error::Error for Halt {}
impl Halt {
    fn of(e: &Error) -> Option<Self> {
        e.get_ref()?.downcast_ref().copied()
    }
}
pub struct Report {
    pub label: Vec<u8>,
    pub stats: Counts,
    pub skipped: bool,
    /// After how many more times that it is mounted a skipped volume is due.
    pub due: Option<usize>,
    pub errors: bool,
    pub modified: bool,
    /// The volume was marked as damaged or in use, or damage was repaired.
    pub repaired: bool,
    pub fragmented: usize,
    pub census: Census,
    pub halted: Option<Halt>,
}
/// What the check reports while it runs, in the order of its passes.
pub enum Event<'a> {
    /// Why a check that was not asked for runs all the same.
    Forced(&'a str),
    Pass(u8),
    /// A repair too small to ask about. The answer says whether to make it.
    Note(&'a str),
    /// Something to say before the name of the volume, or after it.
    About(&'a str),
    Named(&'a str),
    /// Something that only a check without questions says after the name.
    Told(&'a str),
    Line(&'a str),
    /// What was asked about before, for all of a kind, and the answer.
    Settled(&'a str, bool),
    /// Something is wrong. The answer says whether to repair it.
    Problem(&'a Problem),
}
/// What a question asks for, and what a check without questions says instead.
type Verb = (&'static str, &'static str);
const FIX: Verb = ("Fix", "FIXED");
/// Something wrong with the volume, how to ask about it, and what the answer
/// means for the result.
pub struct Problem {
    pub text: String,
    /// What stands between the text and the question.
    pub gap: &'static str,
    pub verb: Verb,
    /// A check without questions must stop here.
    pub stops: bool,
    /// Such a check keeps this to itself.
    pub silent: bool,
    /// Such a check leaves this as it is.
    pub ignored: bool,
    /// Nothing is asked, and the answer is that for the whole check. What stands
    /// before the first of these.
    pub latched: Option<String>,
    /// The repair is not made here.
    pub left: bool,
    /// It is an error while it stays.
    stays: bool,
    /// The repair counts as one.
    counts: bool,
}
impl Problem {
    fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            gap: "  ",
            verb: FIX,
            stops: false,
            silent: false,
            ignored: false,
            latched: None,
            left: false,
            stays: true,
            counts: true,
        }
    }
    fn line(self) -> Self {
        self.after("\n")
    }
    fn after(self, gap: &'static str) -> Self {
        Self { gap, ..self }
    }
    fn verb(self, ask: &'static str, done: &'static str) -> Self {
        Self {
            verb: (ask, done),
            ..self
        }
    }
    fn clear(self) -> Self {
        self.verb("Clear", "CLEARED")
    }
    fn clear_inode(self) -> Self {
        self.verb("Clear inode", "CLEARED")
    }
    fn index(self) -> Self {
        self.verb("Clear HTree index", "HTREE INDEX CLEARED")
    }
    fn create(self) -> Self {
        self.verb("Create", "CREATED")
    }
    fn connect(self) -> Self {
        self.verb("Connect to /lost+found", "RECONNECTED")
    }
    fn expand(self) -> Self {
        self.verb("Expand", "EXPANDED")
    }
    fn relocate(self) -> Self {
        self.verb("Relocate", "RELOCATED")
    }
    fn recreate(self) -> Self {
        self.verb("Recreate", "RECREATED")
    }
    fn salvage(self) -> Self {
        self.verb("Salvage", "SALVAGED")
    }
    fn abort(self) -> Self {
        self.verb("Abort", "ABORTED")
    }
    fn run(self) -> Self {
        self.verb("Run journal anyway", "RUN")
    }
    fn clone_blocks(self) -> Self {
        self.verb("Clone multiply-claimed blocks", "CLONED")
    }
    fn stop(self) -> Self {
        Self {
            stops: true,
            ..self
        }
    }
    fn silent(self) -> Self {
        Self {
            silent: true,
            ..self
        }
    }
    fn ignored(self) -> Self {
        Self {
            ignored: true,
            ..self
        }
    }
    /// It is no error while it stays.
    fn small(self) -> Self {
        Self {
            stays: false,
            ..self
        }
    }
    /// The repair is not worth a word at the end.
    fn quiet(self) -> Self {
        Self {
            counts: false,
            ..self
        }
    }
    fn latched(self, first: String) -> Self {
        Self {
            latched: Some(first),
            ..self
        }
    }
    fn left(self) -> Self {
        Self {
            left: true,
            stops: true,
            silent: false,
            ..self
        }
    }
}
type Tell<'a> = Box<dyn FnMut(&[u8], Event) -> Result<bool> + 'a>;

/// A name with its control characters and high bytes spelled out.
pub fn visible(name: &[u8]) -> String {
    let mut text = String::new();
    for &c in name {
        if c >= 128 {
            text += "M-";
        }
        match c & 127 {
            c @ (0..=31 | 127) => {
                text.push('^');
                text.push((c ^ 64) as char)
            }
            c => text.push(c as char),
        }
    }
    text
}

/// The features whose volumes can be checked.
const COMPAT: usize = 1 // dir_prealloc
    | JOURNAL
    | 1 << 3 // ext_attr
    | RESIZE
    | INDEXES
    | SPARSE_2
    | FAST_COMMIT
    | ORPHAN_FILE;
const INCOMPAT: usize =
    FILETYPE | NEEDS_RECOVERY | EXTENTS | META_BG | WIDE | FLEX | SEED | LARGE_FOLDERS;
const RESTRICT: usize = SPARSE
    | LARGE_FILE
    | HUGE_FILE
    | GROUP_SUMS
    | MANY_FOLDERS
    | 1 << 6 // extra_isize
    | METADATA_SUMS
    | ORPHANS;

/// Check a volume. `time` stands for now, and `tell` hears what is found and
/// gives the answers.
pub fn check(
    f: &mut File,
    force: bool,
    mode: Mode,
    time: usize,
    tell: impl FnMut(&[u8], Event) -> Result<bool>,
) -> Result<Report> {
    let any = How {
        any: true,
        ..How::default()
    };
    let disk = Disk::open(f, any).map_err(|e| match Fault::of(&e) {
        // This is about the volume, and not about what was found in it.
        Some(fault) => Error::new(ErrorKind::InvalidData, fault.0),
        None => e,
    })?;
    let unknown = missing([COMPAT, INCOMPAT, RESTRICT], &disk.sb).join(", ");
    if !unknown.is_empty() {
        return Err(Error::new(
            ErrorKind::Unsupported,
            format!("the filesystem has features that this check does not know: {unknown}"),
        ));
    }
    let mut volume = Volume::new(f, disk, mode, time, Box::new(tell))?;
    let mut end = volume.whole(force);
    let mut halted = end.as_ref().err().and_then(Halt::of);
    if halted == Some(Halt::Stopped) {
        // What was said to be repaired is.
        end = volume.commit(End::Stopped).map(|()| false);
        halted = end.is_ok().then_some(Halt::Stopped);
    }
    let skipped = match end {
        Ok(skipped) => skipped,
        Err(_) if halted.is_some() => false,
        Err(e) => return Err(e),
    };
    let disk = &volume.disk;
    let (mounts, most) = (word(&disk.sb, 52), word(&disk.sb, 54));
    let left = most.saturating_sub(mounts).max(1);
    let stats = Counts {
        blocks: disk.blocks,
        inodes: long(&disk.sb, 0),
        free: disk.wide(12, 0x158),
        unused: long(&disk.sb, 16),
    };
    Ok(Report {
        stats,
        skipped,
        due: Some(left).filter(|&left| skipped && (1..32768).contains(&most) && left <= 5),
        errors: volume.tally.errors,
        modified: volume.tally.modified,
        repaired: volume.tally.repaired,
        fragmented: volume.fragmented,
        census: std::mem::take(&mut volume.census),
        halted,
        label: std::mem::take(&mut volume.label),
    })
}

impl<'a> Volume<'a> {
    /// The whole check. The answer says whether the volume was clean and nothing
    /// asked for more.
    fn whole(&mut self, force: bool) -> Result<bool> {
        self.device()?;
        let mut force = self.journal()? || force;
        self.superblock()?;
        let settled = self.descriptors()?;
        force |= self.orphans()?;
        // What a group says of itself is not trusted after that.
        if settled == Some(false) && !force {
            let why = "contains a file system with errors";
            (self.tell)(&self.label, Event::Forced(why))?;
        }
        force |= settled.is_some();
        if force {
            self.times()?;
        } else {
            let why = self.reason();
            if let Some(why) = &why {
                (self.tell)(&self.label, Event::Forced(why))?;
            }
            let listed =
                self.looks() && self.disk.restrict() & ORPHANS != 0 && self.orphan_file().is_some();
            if why.is_none() && !listed {
                self.totals()?;
                self.commit(End::Skipped)?;
                return Ok(true);
            }
        }
        self.tally.repaired |= !self.looks() && word(&self.disk.sb, 58) & 1 == 0;
        while let Err(e) = self.passes() {
            if Halt::of(&e) != Some(Halt::Restart) {
                return Err(e);
            }
            self.say("Restarting e2fsck from the beginning...")?;
            self.restart();
        }
        self.commit(if self.tally.hidden {
            End::Stopped
        } else {
            End::Done
        })?;
        Ok(false)
    }
    fn passes(&mut self) -> Result<()> {
        let passes: [fn(&mut Self) -> Result<()>; 6] = [
            Self::inodes_pass,
            Self::folders_pass,
            Self::tree_pass,
            Self::names_pass,
            Self::links_pass,
            Self::groups,
        ];
        for pass in passes {
            pass(self)?;
            if self.tally.hidden && !self.looks() {
                return self.say(
                    "What was left hides which blocks and inodes are in use, and the check ends here.",
                );
            }
        }
        Ok(())
    }
    /// The device must be as long as the volume says that it is.
    fn device(&mut self) -> Result<()> {
        let (blocks, held) = (self.disk.blocks, self.disk.held);
        if held >= blocks {
            return Ok(());
        }
        let text = format!(
            "The filesystem size (according to the superblock) is {blocks} blocks\nThe physical size of the device is {held} blocks\nEither the superblock or the partition table is likely to be corrupt!"
        );
        let problem = Problem::new(text).line().abort().stop().quiet().small();
        if self.ask(problem)? || !self.looks() {
            return Err(Error::other(Halt::Refused));
        }
        Ok(())
    }
    /// Refuse what cannot be true of a volume with these features.
    fn superblock(&mut self) -> Result<()> {
        let first = self.first_inode();
        self.unfeatured()?;
        let sb = &self.disk.sb;
        let reserved = self.disk.wide(8, 0x154);
        let start = usize::from(self.disk.size == 1024);
        let room = word(sb, 206);
        let desc = word(sb, 254);
        let text = if self.disk.first != start {
            format!(
                "Superblock first_data_block = {}, should have been {start}",
                self.disk.first
            )
        } else {
            let odd = [
                ("r_blocks_count", reserved, reserved > self.disk.blocks / 2),
                (
                    "first_ino",
                    first,
                    first < 11 || first > self.inodes().max(11),
                ),
                ("reserved_gdt_blocks", room, room > self.disk.size / 4),
                (
                    "desc_size",
                    desc,
                    desc != 0 && !(desc.is_power_of_two() && desc <= 1024),
                ),
                ("usr_quota_inum", long(sb, 576), long(sb, 576) != 0),
                ("grp_quota_inum", long(sb, 580), long(sb, 580) != 0),
                ("prj_quota_inum", long(sb, 620), long(sb, 620) != 0),
                (
                    "orphan_file_inum",
                    long(sb, 640),
                    self.orphan_file()
                        .map_or(long(sb, 640) != 0, |n| n < first || n > self.inodes()),
                ),
            ];
            match odd.iter().find(|(_, _, odd)| *odd) {
                Some((name, value, _)) => {
                    format!("Corruption found in superblock.  ({name} = {value}).")
                }
                None => return Ok(()),
            }
        };
        self.told(&text)?;
        self.tally.errors = true;
        Err(Error::other(Halt::Superblock))
    }
    /// Say what the superblock has of features that it does not name.
    fn unfeatured(&mut self) -> Result<()> {
        let compat = self.disk.compat();
        let room = word(&self.disk.sb, 206);
        let mut problems = Vec::new();
        if compat & JOURNAL == 0 && long(&self.disk.sb, 224) != 0 {
            let text = "Superblock has_journal flag is clear, but a journal is present.";
            problems.push(Problem::new(text).line().clear());
        }
        if compat & RESIZE == 0 && room != 0 {
            let text = format!(
                "Filesystem does not have resize_inode enabled, but s_reserved_gdt_blocks\nis {room}; should be zero."
            );
            problems.push(Problem::new(text));
        }
        let device = long(&self.disk.sb, 0xe4);
        if compat & JOURNAL != 0 && device != 0 && long(&self.disk.sb, 224) != 0 {
            // The kernel does not mount a volume with both.
            let text = format!(
                "Superblock names a device (0x{device:x}) for the journal, and an inode as well."
            );
            if self.ask(Problem::new(text).line().clear())? {
                put32(&mut self.disk.sb, 0xe4, 0);
            }
        }
        for problem in problems {
            if self.looks() {
                self.ask(problem.small())?;
            } else {
                self.leave(problem)?;
            }
        }
        Ok(())
    }
    /// Check what the groups say about themselves. The answer says whether all that
    /// was wrong is right now, if anything was.
    fn descriptors(&mut self) -> Result<Option<bool>> {
        let mut answer = None;
        let mut settled = None;
        let mut settle = |fixed| settled = Some(fixed && settled.unwrap_or(true));
        for g in 0..self.count() {
            let group = self.group(g);
            let Some(expected) = group.expected else {
                if group.flags & (INODES_UNUSED | BLOCKS_UNUSED) != 0 {
                    let text =
                        format!("Group descriptor {g} marked uninitialized without feature set.");
                    let fixed = self.ask(Problem::new(text).line().quiet())?;
                    if fixed {
                        self.describe(g, |d| d.clear(INODES_UNUSED | BLOCKS_UNUSED));
                    }
                    settle(fixed);
                }
                continue;
            };
            if expected != group.sum {
                if self.misled(g)? {
                    let text = format!(
                        "Group descriptor {g} is damaged, and names other bitmaps or inodes than its copy."
                    );
                    self.leave(Problem::new(text).line().relocate())?;
                    self.forget();
                    return Err(Error::other(Halt::Stopped));
                }
                let fix = match answer {
                    Some(fix) => fix,
                    None => {
                        let text = "One or more block group descriptor checksums are invalid.";
                        let problem = Problem::new(text).quiet().small();
                        *answer.insert(self.ask(problem)?)
                    }
                };
                let text = format!(
                    "Group descriptor {g} checksum is 0x{:04x}, should be 0x{expected:04x}.",
                    group.sum
                );
                self.settled(&text, fix)?;
                settle(fix);
                if fix {
                    // All of its bitmaps and inodes are read.
                    self.describe(g, |d| {
                        d.clear(INODES_UNUSED | BLOCKS_UNUSED);
                        d.unused(0);
                    });
                    continue;
                }
            }
            // The end of the volume is marked in the bitmap of the last group.
            if g + 1 == self.count() && group.flags & BLOCKS_UNUSED != 0 {
                let problem = Problem::new("Last group block bitmap uninitialized.");
                let fixed = self.ask(problem.quiet())?;
                if fixed {
                    self.describe(g, |d| d.clear(BLOCKS_UNUSED));
                }
                settle(fixed);
            }
            if group.unused > group.free_inodes.min(self.disk.ipg) {
                let text = format!(
                    "Group descriptor {g} has invalid unused inodes count {}.",
                    group.unused
                );
                let fixed = self.ask(Problem::new(text).quiet().small())?;
                if fixed {
                    self.describe(g, |d| d.unused(0));
                }
                settle(fixed);
            }
        }
        Ok(settled)
    }
    /// Whether the descriptor of a group leads to other places than its first
    /// copy, which has the checksum that it should.
    fn misled(&mut self, g: usize) -> Result<bool> {
        let each = self.disk.size / self.disk.desc;
        let copy = (1..self.count()).find_map(|at| {
            let copies = self.disk.copies(at);
            let (first, count) = copies.descriptors?;
            let copy = if copies.single {
                at / each == g / each
            } else {
                g / each < count
            };
            copy.then(|| {
                if copies.single {
                    first
                } else {
                    first + g / each
                }
            })
        });
        let Some(at) = copy.filter(|&at| at < self.disk.blocks) else {
            return Ok(false);
        };
        let block = self.block(at)?;
        let bytes = &block[g % each * self.disk.desc..][..self.disk.desc];
        let copy = self.disk.described(g, bytes);
        let group = self.group(g);
        Ok(!self.looks()
            && copy.expected == Some(copy.sum)
            && (copy.block_map, copy.inode_map, copy.table)
                != (group.block_map, group.inode_map, group.table))
    }
    /// A time that is still to come was set by a clock that was wrong.
    fn times(&mut self) -> Result<()> {
        for (name, at, high) in [("mount", 44, 0x275), ("write", 48, 0x274)] {
            let then = long(&self.disk.sb, at) | usize::from(self.disk.sb[high]) << 32;
            if then <= self.time {
                continue;
            }
            if then < self.time + 86400 {
                let text = format!(
                    "Superblock last {name} time is in the future.\n\t(by less than a day, probably due to the hardware clock being incorrectly set)"
                );
                self.told(&text)?;
                continue;
            }
            let (then, now) = (date(&zone(), then)?, date(&zone(), self.time)?);
            let text =
                format!("Superblock last {name} time ({then},\n\tnow = {now}) is in the future.");
            if self.ask(Problem::new(text).line().quiet().small())? {
                put32(&mut self.disk.sb, at, self.time);
                self.disk.sb[high] = (self.time >> 32) as u8;
            }
        }
        Ok(())
    }
    /// What the groups say is free.
    fn sums(&self) -> (usize, usize) {
        (0..self.count()).fold((0, 0), |(blocks, inodes), g| {
            let group = self.group(g);
            (blocks + group.free_blocks, inodes + group.free_inodes)
        })
    }
    /// Why a volume needs a check that nobody asked for.
    fn reason(&self) -> Option<String> {
        let sb = &self.disk.sb;
        let state = word(sb, 58);
        let (mounts, most) = (word(sb, 52), word(sb, 54));
        let (last, interval) = (long(sb, 64) | usize::from(sb[0x277]) << 32, long(sb, 68));
        // A mounted kernel keeps the groups' counts, and only sometimes the
        // volume's.
        let (free, unused) = self.sums();
        let odd = free.max(self.disk.wide(12, 0x158)) > self.disk.blocks
            || unused.max(long(sb, 16)) > self.inodes()
            || (0..self.count()).any(|g| self.group(g).free_inodes > self.disk.ipg);
        Some(
            if state & 2 != 0 || odd || self.disk.held < self.disk.blocks {
                "contains a file system with errors".to_owned()
            } else if state & 1 == 0 {
                "was not cleanly unmounted".to_owned()
            } else if (1..32768).contains(&most) && mounts >= most {
                format!("has been mounted {mounts} times without being checked")
            } else if interval != 0 && last > self.time {
                "has filesystem last checked time in the future".to_owned()
            } else if interval != 0 && self.time >= last + interval {
                let days = (self.time - last) / 86400;
                format!("has gone {days} days without being checked")
            } else {
                return None;
            },
        )
    }
    /// The totals of a clean volume follow from what its groups say.
    fn totals(&mut self) -> Result<()> {
        if self.looks() {
            return Ok(());
        }
        let (free, unused) = self.sums();
        let said = (self.disk.wide(12, 0x158), long(&self.disk.sb, 16));
        for (name, now, was) in [("inodes", unused, said.1), ("blocks", free, said.0)] {
            if now != was && self.mode != Mode::Preen {
                self.say(&format!("Setting free {name} count to {now} (was {was})"))?;
            }
        }
        self.free_in_all(free);
        put32(&mut self.disk.sb, 16, unused);
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{Format, Medium};

    const TIME: usize = 1700000000;

    /// Check without questions, and say yes to every repair. What is left is an
    /// error.
    fn repair(f: &mut File) -> Result<Report> {
        let mut left = String::new();
        let report = check(f, true, Mode::Yes, TIME, |_, event| {
            if let Event::Problem(problem) = event {
                if problem.left {
                    left = problem.text.clone();
                }
            }
            Ok(true)
        })?;
        if report.errors {
            return Err(Error::other(left));
        }
        Ok(report)
    }

    /// All but what the superblock says of the check: when it was, and that
    /// errors were left.
    fn all(f: &mut File) -> Vec<u8> {
        let mut all = read(f, 0, 4 << 20).unwrap();
        for (at, len) in [(48, 6), (58, 2), (64, 4)] {
            all[1024 + at..1024 + at + len].fill(0);
        }
        all
    }

    /// A volume of 4 MiB with one file of two blocks, /file, inode 12. Gives
    /// the place of the inode and that of the type in the directory entry.
    pub(in crate::admin) fn volume(name: &str) -> (File, usize, usize) {
        let path = std::env::temp_dir().join(format!("bu-ext2-{name}-{}", std::process::id()));
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        f.set_len(4 << 20).unwrap();
        let options = Format {
            blocks: 4096,
            count: Some(128),
            uuid: bu_uuid::Uuid([1; 16]),
            time: TIME,
            ..Format::default()
        };
        let plan = options.plan().unwrap();
        plan.write(&mut f, Medium::Fresh).unwrap();
        let sb = read(&mut f, 1024, 1024).unwrap();
        let table = long(&read(&mut f, 2048, 32).unwrap(), 8) * 1024;
        let root = long(&read(&mut f, table + word(&sb, 88) + 40, 4).unwrap(), 0) * 1024;
        // The entry of lost+found gives its slack to the one of the file.
        write(&mut f, root + 24 + 4, &20u16.to_le_bytes()).unwrap();
        let mut entry = vec![0; 1024 - 44];
        put32(&mut entry, 0, 12);
        put(&mut entry, 4, 1024 - 44);
        entry[6..12].copy_from_slice(&[4, 1, b'f', b'i', b'l', b'e']);
        write(&mut f, root + 44, &entry).unwrap();
        let node = table + 11 * word(&sb, 88);
        let mut inode = vec![0; 128];
        put(&mut inode, 0, 0o100644);
        put(&mut inode, 26, 1);
        put32(&mut inode, 4, 2000);
        put32(&mut inode, 28, 4);
        put32(&mut inode, 40, 3000);
        put32(&mut inode, 44, 3001);
        write(&mut f, node, &inode).unwrap();
        write(&mut f, 3000 * 1024, &[b'x'; 2000]).unwrap();
        assert!(repair(&mut f).unwrap().repaired);
        assert!(!repair(&mut f).unwrap().repaired);
        (f, node, root + 44 + 7)
    }

    #[test]
    fn what_no_feature_explains_is_refused() {
        let (mut f, node, _) = volume("settled");
        for (at, value) in [
            // The superblock: reserved blocks, clusters, the first inode, the
            // room for groups, a journal elsewhere and here, the group's size, and
            // quotas.
            (1024 + 8, 2049),
            (1024 + 28, 1),
            (1024 + 36, 100),
            (1024 + 84, 12),
            (1024 + 204, 0x0101_0000),
            (1024 + 208, 1),
            (1024 + 224, 12),
            (1024 + 252, 48 << 16),
            (1024 + 372, 32),
            (1024 + 576, 12),
            // The inode: names without case, which only a directory has.
            (node + 32, 0x4000_0000),
        ] {
            let was = read(&mut f, at, 4).unwrap();
            write(&mut f, at, &(value as u32).to_le_bytes()).unwrap();
            let before = all(&mut f);
            assert!(repair(&mut f).is_err(), "{at} {value:x}");
            assert!(all(&mut f) == before);
            write(&mut f, at, &was).unwrap();
        }
        // What was left is remembered until a check finds nothing.
        let state = |f: &mut File| read(f, 1024 + 58, 1).unwrap()[0];
        assert_eq!(state(&mut f), 3);
        assert!(!repair(&mut f).unwrap().repaired);
        assert_eq!(state(&mut f), 1);
        // Orphans in a file that there is none of are a mark to take away.
        let features = read(&mut f, 1024 + 100, 4).unwrap();
        write(&mut f, 1024 + 102, &[1]).unwrap();
        assert!(repair(&mut f).unwrap().repaired);
        assert_eq!(read(&mut f, 1024 + 100, 4).unwrap(), features);
    }

    #[test]
    fn a_file_with_a_damaged_type_keeps_its_data() {
        let (mut f, node, kind) = volume("type");
        let mut refused = |mode: u16, typed| {
            write(&mut f, node, &mode.to_le_bytes()).unwrap();
            write(&mut f, kind, &[typed]).unwrap();
            let before = all(&mut f);
            let e = repair(&mut f).map(|_| ()).unwrap_err();
            assert!(e.to_string().starts_with("Inode 12 may"), "{e}");
            assert!(all(&mut f) == before);
        };
        // A socket, also when the entry has no type to compare.
        refused(0o140644, 1);
        refused(0o140644, 0);
        // A socket by both, whose size is damaged, is repaired as before.
        write(&mut f, node, &0o140644u16.to_le_bytes()).unwrap();
        write(&mut f, node + 28, &[0; 72]).unwrap();
        write(&mut f, kind, &[6]).unwrap();
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(read(&mut f, node + 4, 4).unwrap(), [0; 4]);
        assert!(!repair(&mut f).unwrap().repaired);
    }
}
