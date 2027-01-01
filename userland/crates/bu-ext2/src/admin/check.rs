//! The check of a volume of ext2, ext3, or ext4: first the journal and what was
//! left to do for deleted files, then five passes over the inodes, the entries
//! of directories, the way to each directory, the links, and the bitmaps. The
//! format is from the kernel.org ext4 documentation.
#[cfg(test)]
mod commits;
mod copies;
#[cfg(test)]
mod cuts;
#[cfg(test)]
mod damage;
mod edit;
pub(super) mod fast;
mod features;
mod folders;
mod groups;
mod hand;
mod inline;
mod inodes;
mod journal;
mod lost;
mod maps;
mod mend;
mod names;
mod orphans;
mod pack;
mod pages;
mod quota;
#[cfg(test)]
mod refused;
mod remade;
#[cfg(test)]
mod requests;
mod resize;
mod sums;
mod switch;
mod tree;
mod types;
mod values;
mod volume;
mod worn;

use super::header::{date, missing};
use super::layout::*;
use super::*;
use crate::crc::inode_sum;
pub(super) use copies::{load, Source};
pub(super) use edit::Editor;
pub(super) use features::{rework, NewJournal, Work};
pub(super) use hand::Zap;
pub(super) use inodes::kind as kind_of;
pub(super) use journal::{high, put_high, Log, Pen, COMMIT, DESCRIPTOR, ESCAPED, MAGIC, REVOKE};
use lost::places;
pub(super) use resize::{
    resize, smallest, unmoved, usable, Order, Shape, DAMAGED, NO_ROOM, TOO_MANY,
};
use std::io::ErrorKind;
use volume::{End, Volume};
pub use worn::Damaged;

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
    /// Whoever asked for the check does not want it any more.
    Canceled,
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
    /// How much of a pass is done: the pass, a count, and what it goes up to.
    Progress(u8, usize, usize),
    /// Another program may write next, when it looks for damaged blocks.
    Search,
    /// A repair too small to ask about. The answer says whether to make it.
    Note(&'a str),
    /// Something to say before the name of the volume, or after it.
    About(&'a str),
    Named(&'a str),
    /// Something that only a check without questions says after the name.
    Told(&'a str),
    Line(&'a str),
    /// The same, among the errors.
    Warning(&'a str),
    /// What was asked about before, for all of a kind, and what was done.
    Settled(&'a str, &'static str),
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
    /// Take away what is damaged of a list, or all of it where nothing is left.
    fn sift(self, left: bool) -> Self {
        if left {
            self
        } else {
            self.clear()
        }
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
    | STABLE_INODES
    | ORPHAN_FILE;
const INCOMPAT: usize = FILETYPE
    | NEEDS_RECOVERY
    | EXTENTS
    | META_BG
    | WIDE
    | FLEX
    | MMP
    | SEED
    | LARGE_FOLDERS
    | EA_INODES
    | INLINE_DATA
    | ENCRYPT
    | CASEFOLD;
const RESTRICT: usize = SPARSE
    | BIGALLOC
    | LARGE_FILE
    | HUGE_FILE
    | GROUP_SUMS
    | MANY_FOLDERS
    | 1 << 6 // extra_isize
    | METADATA_SUMS
    | QUOTA
    | 1 << 12 // read-only
    | PROJECT
    | VERITY
    | SHARED_BLOCKS
    | ORPHANS;

/// Refuse a superblock with a feature that this check does not know.
fn understood(sb: &[u8]) -> Result<()> {
    let unknown = missing([COMPAT, INCOMPAT, RESTRICT], sb).join(", ");
    // The only one is Unicode 12.1 in UTF-8.
    let encoding = word(sb, 0x27c);
    if long(sb, 96) & CASEFOLD != 0 && encoding != 1 {
        return Err(unsupported(&format!("casefold with encoding {encoding}")));
    }
    if unknown.is_empty() {
        return Ok(());
    }
    Err(unsupported(&unknown))
}
fn unsupported(features: &str) -> Error {
    let text = format!("the filesystem has features that are not supported here: {features}");
    Error::new(ErrorKind::Unsupported, text)
}
/// What is asked of a check.
pub struct Request<'a> {
    pub force: bool,
    pub mode: Mode,
    /// What stands for now.
    pub time: usize,
    /// The block of the superblock to go by.
    pub superblock: Option<usize>,
    /// The size of a block, for the search for a superblock.
    pub size: Option<usize>,
    /// What has to go on the list of damaged blocks.
    pub damaged: Option<Damaged<'a>>,
    /// Without `force`, nothing but the journal is looked at.
    pub replay: bool,
    /// Make directories as short as they can be.
    pub pack: bool,
    /// Give files with blocks of pointers trees of extents.
    pub convert: bool,
    /// Tell the device which blocks are free when all is well.
    pub discard: bool,
    /// Give each file of a volume whose files share blocks its own.
    pub unshare: bool,
    /// The device that has the journal to itself.
    pub journal: Option<PathBuf>,
    /// Gets what blocks hold before they are written.
    pub log: Option<&'a mut Undo>,
    /// The device, as other hosts see who has it.
    pub name: OsString,
}
impl Request<'_> {
    pub fn new(mode: Mode, time: usize) -> Self {
        Self {
            force: false,
            mode,
            time,
            superblock: None,
            size: None,
            damaged: None,
            replay: false,
            pack: false,
            convert: false,
            discard: false,
            unshare: false,
            journal: None,
            log: None,
            name: OsString::new(),
        }
    }
}
/// Check a volume. `tell` hears what is found and gives the answers.
pub fn check(
    f: &mut File,
    request: Request,
    mut tell: impl FnMut(&[u8], Event) -> Result<bool>,
) -> Result<Report> {
    let source = Source {
        asked: request.superblock,
        size: request.size,
        seek: request.mode != Mode::Preen,
        switched: true,
    };
    let loaded = load(f, source, &mut |event| tell(&[], event)).map_err(|e| {
        match Fault::of(&e) {
            // This is about the volume, and not about what was found in it.
            Some(fault) if e.kind() != ErrorKind::UnexpectedEof => {
                Error::new(ErrorKind::InvalidData, fault.0)
            }
            _ => e,
        }
    })?;
    understood(&loaded.disk.sb)?;
    let disk = &loaded.disk;
    let signed = disk.protected().map(|at| disk.protector(f, at));
    if !signed.is_some_and(|block| block.is_ok()) {
        return checked(f, loaded, source, request, Box::new(tell));
    }
    if request.mode == Mode::Read {
        sign::look(f, disk)?;
        return checked(f, loaded, source, request, Box::new(tell));
    }
    let name = request.name.clone();
    sign::take(f, disk, &name)?;
    // Another host can have changed it until now.
    let again = load(f, source, &mut |_| Ok(true))
        .and_then(|loaded| checked(f, loaded, source, request, Box::new(tell)));
    let released = sign::release(f, &name);
    again.and_then(|report| released.map(|()| report))
}
/// The same for a volume that no other host has.
fn checked<'a>(
    f: &'a mut File,
    loaded: copies::Loaded,
    source: Source,
    mut request: Request<'a>,
    tell: Tell<'a>,
) -> Result<Report> {
    let (force, discard) = (request.force || request.unshare, request.discard);
    let mut damaged = request.damaged.take();
    let mut volume = Volume::new(f, loaded, source, request, tell);
    let mut end = volume.whole(force, damaged.as_mut());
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
    if discard && !skipped && halted.is_none() {
        volume.discard()?;
    }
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
        fragmented: volume.in_pieces.unwrap_or(volume.fragmented),
        census: std::mem::take(&mut volume.census),
        halted,
        label: std::mem::take(&mut volume.label),
    })
}

/// What is known of the places that a descriptor leads to.
enum Word {
    Right,
    Wrong(&'static str),
    Nothing,
}
impl<'a> Volume<'a> {
    /// The whole check. The answer says whether the volume was clean and nothing
    /// asked for more.
    fn whole(&mut self, asked: bool, damaged: Option<&mut Damaged>) -> Result<bool> {
        self.device()?;
        if let Some(moved) = self.switch.take() {
            self.end_switch(&moved)?;
        }
        // Nothing mounts the volume as it is.
        self.tally.errors |= self.given_up && self.looks();
        self.tally.modified |= self.given_up && !self.looks();
        let lent = self.lend()?;
        let mut force = self.journal()? || asked;
        self.take_back(lent);
        if self.replay && !force {
            return Ok(true);
        }
        self.superblock()?;
        force |= self.sign()?;
        let settled = self.descriptors()?;
        force |= self.orphans()?;
        // What a group says of itself is not trusted after that.
        if settled == Some(false) && !force {
            let why = "contains a file system with errors";
            (self.tell)(&self.label, Event::Forced(why))?;
        }
        force |= settled.is_some() && !self.old;
        if let Some(damaged) = damaged {
            self.look_for_damaged(damaged)?;
            force = true;
        }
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
        self.tally.repaired |= !self.looks() && (self.old || word(&self.disk.sb, 58) & 1 == 0);
        // The copies take the place of what was damaged.
        self.tally.modified |= !self.looks() && self.old;
        // What was noted until now is no reason to say more of a volume that is clean.
        let quiet = self.followed && !asked && self.mode == Mode::Preen && !self.tally.repaired;
        if quiet {
            self.totals()?;
        }
        let noted = quiet && std::mem::take(&mut self.tally.modified);
        let before = self.before();
        while let Err(e) = self.passes() {
            if Halt::of(&e) != Some(Halt::Restart) {
                return Err(e);
            }
            self.say("Restarting e2fsck from the beginning...")?;
            self.shown = 0;
            self.go_back(&before)?;
            self.restart();
        }
        if !self.tally.hidden && !self.looks() {
            self.new_journal()?;
            self.new_sign()?;
            if self.unshare && !self.tally.errors {
                let restrict = self.disk.restrict() & !SHARED_BLOCKS;
                put32(&mut self.disk.sb, 100, restrict);
                (self.tally.modified, self.tally.repaired) = (true, true);
            }
        }
        self.commit(if self.tally.hidden {
            End::Stopped
        } else {
            End::Done
        })?;
        let found = self.tally.modified || self.tally.repaired || self.tally.errors;
        self.tally.modified |= noted;
        Ok(quiet && !found)
    }
    fn passes(&mut self) -> Result<()> {
        let passes: [fn(&mut Self) -> Result<()>; 7] = [
            Self::inodes_pass,
            Self::folders_pass,
            Self::tree_pass,
            Self::names_pass,
            Self::links_pass,
            Self::groups,
            Self::quotas,
        ];
        let mut next = 0;
        let mut rounds = 0;
        while let Some(pass) = passes.get(next) {
            pass(self)?;
            if self.tally.hidden && !self.looks() {
                return self.say(
                    "What was left hides which blocks and inodes are in use, and the check ends here.",
                );
            }
            if std::mem::take(&mut self.redo) && !self.looks() {
                // What was found is out of date. The repairs are made by now, so that
                // nothing is asked again.
                rounds += 1;
                if rounds > 6 {
                    return Err(Error::other("the repairs did not come to an end"));
                }
                self.restart();
                next = 0;
                continue;
            }
            next += 1;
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
        let start = usize::from(self.disk.size == 1024 && self.disk.ratio == 1);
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
            ];
            match odd.iter().find(|(_, _, odd)| *odd) {
                Some((name, value, _)) => {
                    format!("Corruption found in superblock.  ({name} = {value}).")
                }
                None => return self.names_orphan_file(),
            }
        };
        self.told(&text)?;
        self.tally.errors = true;
        Err(Error::other(Halt::Superblock))
    }
    /// Check the block that keeps two hosts from having the volume at once. The answer says
    /// whether another one takes its place, for which it must be known what is free.
    fn sign(&mut self) -> Result<bool> {
        if self.disk.incompat() & MMP == 0 {
            return Ok(false);
        }
        let at = long(&self.disk.sb, 0x168) | long(&self.disk.sb, 0x16c) << 32;
        let block = if self.exists(at, 1) {
            self.block(at).ok()
        } else {
            None
        };
        let sound = |block: &Vec<u8>| long(block, 0) == 0x4d_4d50;
        let text = match &block {
            None => "Superblock has invalid MMP block.",
            Some(block) if !sound(block) => "Superblock has invalid MMP magic.",
            Some(_) if self.disk.protector(self.f, at).is_err() => {
                "Superblock MMP block checksum does not match."
            }
            Some(_) => return Ok(false),
        };
        if !self.ask(Problem::new(text))? {
            return Ok(false);
        }
        let new = sign::fresh(&self.disk, &self.name)?;
        if block.is_some_and(|block| sound(&block)) {
            self.stage(at, new);
            return Ok(false);
        }
        // What lies there can be a file's.
        put32(&mut self.disk.sb, 0x168, 0);
        put32(&mut self.disk.sb, 0x16c, 0);
        self.remake_sign = true;
        Ok(true)
    }
    /// Give the volume another block for that.
    fn new_sign(&mut self) -> Result<()> {
        if !std::mem::take(&mut self.remake_sign) {
            return Ok(());
        }
        if self.room() == 0 {
            let incompat = self.disk.incompat() & !MMP;
            put32(&mut self.disk.sb, 96, incompat);
            return self.say("There is no room for the MMP block, and the volume has none.");
        }
        let at = self.fresh(1)?.start;
        put32(&mut self.disk.sb, 0x168, at & 0xffff_ffff);
        put32(&mut self.disk.sb, 0x16c, at >> 32);
        let block = sign::fresh(&self.disk, &self.name)?;
        self.stage(at, block);
        Ok(())
    }
    /// Say what the superblock has of features that it does not name.
    fn unfeatured(&mut self) -> Result<()> {
        let compat = self.disk.compat();
        let room = word(&self.disk.sb, 206);
        if compat & JOURNAL == 0 && long(&self.disk.sb, 224) != 0 {
            let text = "Superblock has_journal flag is clear, but a journal is present.";
            if self.ask(Problem::new(text).line().clear())? {
                self.forget_journal(true);
            }
        }
        if compat & RESIZE == 0 && room != 0 {
            let text = format!(
                "Filesystem does not have resize_inode enabled, but s_reserved_gdt_blocks\nis {room}; should be zero."
            );
            if self.ask(Problem::new(text))? {
                put(&mut self.disk.sb, 206, 0);
            }
        }
        let device = long(&self.disk.sb, 0xe4);
        let named = self.disk.sb[0xd0..0xe0] != [0; 16];
        if named && !self.has_journal_apart() {
            let text =
                "Superblock names a journal on another device, which the volume does not use.";
            if self.ask(Problem::new(text).line().clear())? {
                self.disk.sb[0xd0..0xe0].fill(0);
            }
        }
        if compat & JOURNAL != 0 && device != 0 && long(&self.disk.sb, 224) != 0 {
            // The kernel does not mount a volume with both.
            let text = format!(
                "Superblock names a device (0x{device:x}) for the journal, and an inode as well."
            );
            if self.ask(Problem::new(text).line().clear())? {
                put32(&mut self.disk.sb, 0xe4, 0);
            }
        }
        // How much more than its first 128 bytes the fields of an inode take.
        let bytes = self.disk.inode_bytes();
        for (at, what) in [(0x15c, "required"), (0x15e, "desired")] {
            let extra = word(&self.disk.sb, at);
            if bytes == 128 || extra == 0 || extra % 4 == 0 && extra <= bytes - 128 {
                continue;
            }
            let text = format!("Bad {what} extra isize in superblock ({extra}).");
            if self.ask(Problem::new(text).stop().small())? {
                put(&mut self.disk.sb, at, 32);
            }
        }
        Ok(())
    }
    /// Check what the groups say about themselves. The answer says whether all that
    /// was wrong is right now, if anything was.
    fn descriptors(&mut self) -> Result<Option<bool>> {
        let mut answer = None;
        let mut found = None;
        let mut settled = None;
        let mut settle = |fixed| settled = Some(fixed && settled.unwrap_or(true));
        if self.disk.incompat() & SEED != 0 && !self.disk.has_sums() {
            let text = "Superblock metadata_csum_seed is not necessary without metadata_csum.";
            let fixed = self.ask(Problem::new(text).after("").quiet())?;
            if fixed {
                let features = self.disk.incompat() & !SEED;
                put32(&mut self.disk.sb, 96, features);
            }
            settle(fixed);
        }
        for g in 0..self.count() {
            let group = self.group(g);
            let placed = self.is_placed(&group, g);
            let word = if placed && group.expected != Some(group.sum) {
                self.misled(g)?
            } else {
                Word::Right
            };
            let unknown = matches!(word, Word::Nothing) && group.expected.is_some();
            if !placed || unknown || matches!(word, Word::Wrong(_)) {
                let found = match &mut found {
                    Some(found) => found,
                    None => found.insert(self.lost()?),
                };
                let other = found.get(&g).map(|&(places, _)| places);
                if let Some(places) = other.filter(|&at| at != places(&group)) {
                    let text = format!(
                        "Group descriptor {g} is damaged.  Its bitmaps and inodes were found without it."
                    );
                    if self.ask(Problem::new(text).line().stop())? {
                        self.describe(g, |d| d.anew(places));
                        settle(true);
                        continue;
                    }
                }
                if let Word::Wrong(how) = word {
                    let text = format!("Group descriptor {g} is damaged, and {how}.");
                    self.give_up(Problem::new(text).line().relocate())?;
                }
            }
            let Some(expected) = group.expected else {
                if group.flags & (INODES_UNUSED | BLOCKS_UNUSED) != 0 || group.unused != 0 {
                    let text =
                        format!("Group descriptor {g} marked uninitialized without feature set.");
                    let fixed = self.ask(Problem::new(text).line().quiet())?;
                    if fixed {
                        self.describe(g, |d| {
                            d.clear(INODES_UNUSED | BLOCKS_UNUSED);
                            d.unused(0);
                        });
                    }
                    settle(fixed);
                }
                continue;
            };
            if expected != group.sum {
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
    /// Whether the descriptor of a group, which has no checksum or a wrong one,
    /// leads to the right places. Its copies tell, or else the checksums of
    /// the inodes that lie there, or the directories among them.
    fn misled(&mut self, g: usize) -> Result<Word> {
        if self.looks() {
            return Ok(Word::Right);
        }
        let group = self.group(g);
        let copies = self.copies_of(g);
        if copies.contains(&places(&group)) {
            return Ok(Word::Right);
        }
        if !copies.is_empty() {
            return Ok(Word::Wrong("names other bitmaps or inodes than its copy"));
        }
        if !self.disk.places(g, group.table, self.disk.table) {
            return Ok(Word::Nothing);
        }
        if !self.disk.has_sums() {
            let (own, others) = self.directories(g)?;
            return Ok(match others > own {
                true => Word::Wrong("leads to the inodes of other files"),
                false => Word::Nothing,
            });
        }
        let table = self.run(group.table, self.disk.table)?;
        let inodes = table.chunks_exact(self.disk.inode_bytes());
        // The root is always there.
        let mut used = usize::from(g == 0);
        for (i, inode) in inodes.take(self.disk.ipg).enumerate() {
            if inode.iter().all(|&b| b == 0) {
                continue;
            }
            if inode_sum(self.disk.seed, g * self.disk.ipg + i + 1, inode) == stored_sum(inode) {
                return Ok(Word::Right);
            }
            used += 1;
        }
        Ok(if used > 0 {
            Word::Wrong("no inode lies where it says")
        } else {
            Word::Nothing
        })
    }
    /// Where the copies of the descriptor of a group that are whole say that its bitmaps and
    /// its inodes are.
    fn copies_of(&mut self, g: usize) -> Vec<lost::Places> {
        let each = self.disk.size / self.disk.desc;
        let (i, leader) = (g / each, g - g % each);
        let single = self.disk.copies(leader).single;
        let groups = if single {
            leader + 1..(leader + each).min(self.count())
        } else {
            1..self.count()
        };
        let mut found = Vec::new();
        for at in groups {
            let backups = self.disk.copies(at);
            let first = backups.descriptors.filter(|_| backups.single == single);
            let Some((first, _)) = first else {
                continue;
            };
            if !copies::is_alike(self.f, &self.disk, at) {
                continue;
            }
            let Ok(block) = self.block(if single { first } else { first + i }) else {
                continue;
            };
            let bytes = &block[g % each * self.disk.desc..][..self.disk.desc];
            let copy = self.disk.described(g, bytes);
            // A copy can be damaged as well, or never have been written.
            let sound = match copy.expected {
                Some(sum) => sum == copy.sum,
                None => {
                    let ones = [copy.block_map, copy.inode_map];
                    ones.iter().all(|&at| self.disk.places(g, at, 1))
                        && self.disk.places(g, copy.table, self.disk.table)
                }
            };
            if sound {
                found.push(places(&copy));
            }
        }
        found
    }
    /// How many directories in the table of a group say that they have the number of their
    /// place there, and how many that they have another one. A few are enough to tell.
    pub(super) fn directories(&mut self, g: usize) -> Result<(usize, usize)> {
        const FEW: usize = 64;
        let table = self.run(self.group(g).table, self.disk.table)?;
        let (mut own, mut others) = (0, 0);
        let inodes = table.chunks_exact(self.disk.inode_bytes());
        for (i, inode) in inodes.take(self.disk.ipg).enumerate() {
            if own + others == FEW {
                break;
            }
            let n = g * self.disk.ipg + i + 1;
            match self.own_number(n, inode) {
                Some(named) if named == n => own += 1,
                // In the root it can be the entry that is wrong.
                Some(named) if n != 2 || self.root_is_before(named) => others += 1,
                _ => {}
            }
        }
        Ok((own, others))
    }
    /// The number that a directory gives itself, if it can be one.
    fn own_number(&mut self, n: usize, inode: &[u8]) -> Option<usize> {
        if kind_of(inode) != 2 || word(inode, 26) == 0 {
            return None;
        }
        // A damaged one can lead anywhere, and says nothing.
        let parts = self.disk.map(self.f, n, inode).ok()?;
        let first = |run: &&files::Run| matches!(run.place, files::Use::Data(0));
        let first = parts.iter().find(first)?.block;
        let block = self.block(first).ok()?;
        let named = long(&block, 0);
        let sound = word(&block, 4) == 12 && block[6] == 1 && block[8] == b'.';
        (sound && (1..=self.inodes()).contains(&named)).then_some(named)
    }
    /// Whether the root lies where it must be if the inode in its place has another number.
    fn root_is_before(&mut self, named: usize) -> bool {
        let bytes = self.disk.inode_bytes();
        let place = self.group(0).table * self.disk.size + 3 * bytes;
        let Some(at) = place.checked_sub(named * bytes) else {
            return false;
        };
        let Ok(block) = self.block(at / self.disk.size) else {
            return false;
        };
        let inode = block.get(at % self.disk.size..).unwrap_or_default();
        let inode = inode.get(..bytes).map(<[u8]>::to_vec);
        inode.is_some_and(|inode| self.own_number(2, &inode) == Some(2))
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
            (
                blocks + group.free_blocks * self.disk.ratio,
                inodes + group.free_inodes,
            )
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
            } else if state & 1 == 0 || self.old {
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
    use crate::admin::files::Use;
    use crate::{features, Format, Ground, Source};

    const TIME: usize = 1700000000;

    pub(super) fn asks(mode: Mode) -> Request<'static> {
        Request {
            force: true,
            ..Request::new(mode, TIME)
        }
    }
    /// Check without questions, and say yes to every repair. What is left is an
    /// error.
    pub(super) fn repair(f: &mut File) -> Result<Report> {
        let mut left = String::new();
        let report = check(f, asks(Mode::Yes), |_, event| {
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
        volume_of(name, Format::default())
    }
    pub(super) fn volume_of(name: &str, options: Format) -> (File, usize, usize) {
        let mut f = image(name, options);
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

    /// Nothing but the directories shows that the one descriptor of a small volume leads to
    /// the wrong inodes. Those of files would then be the reserved ones, which are cleared.
    #[test]
    fn a_table_of_inodes_in_the_wrong_place_costs_no_file() {
        for (inode, folder) in [(128, true), (128, false), (256, true), (256, false)] {
            let options = Format {
                inode,
                ..Format::default()
            };
            let (mut f, _, _) = volume_of("elsewhere", options);
            let table = long(&read(&mut f, 2048, 32).unwrap(), 8);
            if !folder {
                let mode = 0o100644_u16.to_le_bytes();
                write(&mut f, table * 1024 + 10 * inode as usize, &mode).unwrap();
            }
            write(&mut f, 2048 + 8, &(table as u32 + 1).to_le_bytes()).unwrap();
            let before = all(&mut f);
            let error = repair(&mut f).err().expect("no repair").to_string();
            assert!(all(&mut f) == before, "{inode} {folder} {error}");
            assert_eq!(error.contains("inodes of other files"), folder, "{error}");
        }
    }

    /// A wrong number in the only directory is no sign that the table lies elsewhere.
    #[test]
    fn the_root_gets_its_own_number_back() {
        for inode in [128, 256] {
            let options = Format {
                inode,
                ..Format::default()
            };
            let (mut f, _, _) = volume_of("number", options);
            let table = long(&read(&mut f, 2048, 32).unwrap(), 8);
            let size = inode as usize;
            write(&mut f, table * 1024 + 10 * size, &vec![0; size]).unwrap();
            let root = read(&mut f, table * 1024 + size + 40, 4).unwrap();
            let root = long(&root, 0) * 1024;
            for named in [12, 10] {
                write(&mut f, root, &[named]).unwrap();
                assert!(repair(&mut f).unwrap().modified);
                assert_eq!(read(&mut f, root, 1).unwrap(), [2]);
                assert!(!repair(&mut f).unwrap().repaired);
            }
        }
    }

    /// A new volume of 4 MiB.
    pub(in crate::admin) fn image(name: &str, options: Format) -> File {
        filled(name, options, None)
    }
    /// The same with the files of a folder.
    fn filled(name: &str, options: Format, folder: Option<&Path>) -> File {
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
            count: options.count.or(Some(128)),
            uuid: bu_uuid::Uuid([1; 16]),
            time: TIME,
            ..options
        };
        let mut plan = options.plan().unwrap();
        if let Some(folder) = folder {
            plan.fill(&Source::read(folder, true, None).unwrap())
                .unwrap();
        }
        assert!(plan.write(Ground::fresh(&mut f)).unwrap().is_empty());
        f
    }

    /// With a journal of 1 MiB.
    fn journaled() -> Format<'static> {
        Format {
            compat: JOURNAL,
            journal: Some(1024),
            ..Format::default()
        }
    }
    /// The blocks of the journal.
    fn journal_of(f: &mut File) -> Vec<usize> {
        let disk = Disk::open(f, How::default()).unwrap();
        let table = long(&read(f, 2048, 32).unwrap(), 8) * 1024;
        let inode = read(f, table + 7 * word(&disk.sb, 88), 128).unwrap();
        let runs = disk.map(f, 8, &inode).unwrap();
        let runs = runs.iter().filter(|run| matches!(run.place, Use::Data(_)));
        runs.flat_map(|run| run.block..run.block + run.count)
            .collect()
    }
    /// Write words of the journal, which begin with their highest byte.
    fn put_words(f: &mut File, block: usize, at: usize, words: &[u32]) {
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
        write(f, block * 1024 + at, &bytes).unwrap();
    }

    #[test]
    fn what_no_feature_explains_is_refused() {
        let (mut f, node, _) = volume("settled");
        for (at, value) in [
            // The superblock: reserved blocks, clusters, the first inode, and the
            // group's size.
            (1024 + 8, 2049),
            (1024 + 28, 1),
            (1024 + 36, 100),
            (1024 + 84, 12),
            (1024 + 252, 48 << 16),
            (1024 + 372, 32),
        ] {
            let was = read(&mut f, at, 4).unwrap();
            write(&mut f, at, &(value as u32).to_le_bytes()).unwrap();
            let before = all(&mut f);
            assert!(repair(&mut f).is_err(), "{at} {value:x}");
            assert!(all(&mut f) == before);
            write(&mut f, at, &was).unwrap();
        }
        // Room for groups without their feature is taken away, and where a journal
        // is named, there is one in the end. A file of quota is not, without the feature,
        // and neither is a journal on another device.
        let wrong = [
            (1024 + 208, 1, 0),
            (1024 + 206, 0x0101u16, 0),
            (1024 + 224, 12, 8),
            (1024 + 576, 12, 0),
        ];
        for (at, value, right) in wrong {
            write(&mut f, at, &value.to_le_bytes()).unwrap();
            assert!(repair(&mut f).unwrap().repaired);
            assert!(!repair(&mut f).unwrap().repaired);
            assert_eq!(read(&mut f, at, 2).unwrap(), [right, 0]);
        }
        // So is the flag for names without case, which only a directory has.
        write(&mut f, node + 32, &0x4000_0000u32.to_le_bytes()).unwrap();
        // While it is left, that is remembered.
        let state = |f: &mut File| read(f, 1024 + 58, 1).unwrap()[0];
        let report = check(&mut f, asks(Mode::Ask), |_, _| Ok(false)).unwrap();
        assert!(report.errors && !report.modified);
        assert_eq!(state(&mut f), 3);
        assert!(repair(&mut f).unwrap().repaired);
        assert_eq!(state(&mut f), 1);
        assert_eq!(read(&mut f, node + 32, 4).unwrap(), [0; 4]);
        // Orphans in a file that there is none of are a mark to take away.
        let features = read(&mut f, 1024 + 100, 4).unwrap();
        write(&mut f, 1024 + 102, &[1]).unwrap();
        assert!(repair(&mut f).unwrap().repaired);
        assert_eq!(read(&mut f, 1024 + 100, 4).unwrap(), features);
    }

    #[test]
    fn a_file_with_a_damaged_type_keeps_its_data() {
        let (mut f, node, kind) = volume("type");
        let good = read(&mut f, node, 8).unwrap();
        // A socket, a directory, a symbolic link, and nothing at all, also when the
        // entry has no type to compare.
        for (mode, typed) in [
            (0o140644u16, 1),
            (0o140644, 0),
            (0o040644, 1),
            (0o120644, 1),
            (0o644, 1),
            (0o644, 0),
        ] {
            write(&mut f, node, &mode.to_le_bytes()).unwrap();
            write(&mut f, kind, &[typed]).unwrap();
            assert!(repair(&mut f).unwrap().modified);
            assert_eq!(read(&mut f, node, 8).unwrap(), good, "{mode:o} {typed}");
            assert_eq!(read(&mut f, 3000 * 1024, 2000).unwrap(), [b'x'; 2000]);
            assert!(!repair(&mut f).unwrap().repaired);
        }
        // A socket by both, whose size is damaged, is repaired as before.
        write(&mut f, node, &0o140644u16.to_le_bytes()).unwrap();
        write(&mut f, node + 28, &[0; 72]).unwrap();
        write(&mut f, kind, &[6]).unwrap();
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(read(&mut f, node + 4, 4).unwrap(), [0; 4]);
        assert!(!repair(&mut f).unwrap().repaired);
    }

    #[test]
    fn a_file_whose_links_were_lost_keeps_its_data() {
        let (mut f, node, _) = volume("links");
        write(&mut f, node + 26, &[0; 2]).unwrap();
        // Its bit in the bitmap was lost as well.
        let map = long(&read(&mut f, 2048, 32).unwrap(), 4) * 1024;
        let bits = read(&mut f, map + 1, 1).unwrap()[0];
        assert_eq!(bits & 1 << 3, 1 << 3);
        write(&mut f, map + 1, &[bits & !(1 << 3)]).unwrap();
        // Whoever only looks changes nothing, whatever the answers are.
        let before = read(&mut f, 0, 4 << 20).unwrap();
        let report = check(&mut f, asks(Mode::Read), |_, _| Ok(true)).unwrap();
        assert!(report.errors);
        assert!(read(&mut f, 0, 4 << 20).unwrap() == before);
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(read(&mut f, node + 26, 2).unwrap(), [1, 0]);
        assert_eq!(read(&mut f, map + 1, 1).unwrap(), [bits]);
        assert_eq!(read(&mut f, 3000 * 1024, 2000).unwrap(), [b'x'; 2000]);
        assert!(!repair(&mut f).unwrap().repaired);
        // With a time of deletion it was deleted, and its name is the mistake.
        write(&mut f, node + 26, &[0; 2]).unwrap();
        write(&mut f, node + 20, &(TIME as u32).to_le_bytes()).unwrap();
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(read(&mut f, node + 26, 2).unwrap(), [0; 2]);
        assert_eq!(read(&mut f, map + 1, 1).unwrap()[0] & 1 << 3, 0);
    }

    #[test]
    fn an_old_block_is_not_copied_over_a_file_whose_links_were_lost() {
        let (mut f, node, _) = volume_of("old", journaled());
        let places = journal_of(&mut f);
        write(&mut f, 1024 + 96, &[2 | 4]).unwrap();
        write(&mut f, node + 26, &[0; 2]).unwrap();
        let magic = 0xc03b_3998;
        // The first transaction has an older copy of a block of the file. In the
        // second, the list that gives the block up is damaged.
        put_words(&mut f, places[0], 24, &[1, 1]);
        put_words(&mut f, places[1], 0, &[magic, 1, 1, 3000, 8 | 2]);
        put_words(&mut f, places[2], 0, &[0x6c6c_6c6c; 256]);
        put_words(&mut f, places[3], 0, &[magic, 2, 1, 0]);
        put_words(&mut f, places[4], 0, &[magic, 5, 2, 21, 7]);
        put_words(&mut f, places[5], 0, &[magic, 2, 2, 0]);
        let before = all(&mut f);
        assert!(repair(&mut f).is_err());
        assert!(all(&mut f) == before);
        // The same with an older copy of the root, which does not name the file yet.
        let table = long(&read(&mut f, 2048, 32).unwrap(), 8) * 1024;
        // The root is inode 2, and the file is inode 12.
        let root = table + (node - table) / 11;
        let root = long(&read(&mut f, root + 40, 4).unwrap(), 0);
        let mut older = read(&mut f, root * 1024, 1024).unwrap();
        put(&mut older, 24 + 4, 1024 - 24);
        older[44..].fill(0);
        put_words(&mut f, places[1], 0, &[magic, 1, 1, root as u32, 2]);
        write(&mut f, places[2] * 1024, &older).unwrap();
        put_words(&mut f, places[1], 20, &[3000, 8 | 2]);
        put_words(&mut f, places[3], 0, &[0x6c6c_6c6c; 256]);
        put_words(&mut f, places[4], 0, &[magic, 2, 1, 0]);
        put_words(&mut f, places[5], 0, &[magic, 5, 2, 21, 7]);
        put_words(&mut f, places[6], 0, &[magic, 2, 2, 0]);
        let before = all(&mut f);
        assert!(repair(&mut f).is_err());
        assert!(all(&mut f) == before);
        // Once the file was deleted, the copy goes to its place.
        write(&mut f, node + 20, &(TIME as u32).to_le_bytes()).unwrap();
        let _ = repair(&mut f);
        assert_eq!(read(&mut f, 3000 * 1024, 1024).unwrap(), [b'l'; 1024]);
    }

    #[test]
    fn a_time_of_deletion_can_be_below_the_number_of_inodes() {
        let (mut f, node, _) = volume("times");
        let mut deleted = vec![0; 128];
        put(&mut deleted, 0, 0o100644);
        put32(&mut deleted, 20, 100);
        write(&mut f, node + 128, &deleted).unwrap();
        // The number is one of the chain of orphans while the times of the volume are
        // larger than the number of its inodes, which is 128. After that it is a time.
        let good = read(&mut f, 0, 4 << 20).unwrap();
        for (times, repaired) in [(TIME, true), (120, false)] {
            write(&mut f, 0, &good).unwrap();
            for at in [0x2c, 0x30, 0x108] {
                write(&mut f, 1024 + at, &(times as u32).to_le_bytes()).unwrap();
            }
            assert_eq!(repair(&mut f).unwrap().repaired, repaired);
        }
        assert!(read(&mut f, node + 128, 128).unwrap() == deleted);
    }

    #[test]
    fn a_journal_with_changes_goes_only_with_an_answer() {
        let mut f = image("waiting", journaled());
        assert!(!repair(&mut f).unwrap().repaired);
        let places = journal_of(&mut f);
        let good = read(&mut f, 0, 4 << 20).unwrap();
        write(&mut f, 1024 + 96, &[2 | 4]).unwrap();
        put_words(&mut f, places[0], 0, &[0]);
        let before = all(&mut f);
        let report = check(&mut f, asks(Mode::Preen), |_, _| Ok(true)).unwrap();
        assert_eq!(report.halted, Some(Halt::Stopped));
        assert!(all(&mut f) == before);
        // The number of the journal is wrong, and is right after the replay.
        write(&mut f, 0, &good).unwrap();
        write(&mut f, 1024 + 96, &[2 | 4]).unwrap();
        write(&mut f, 1024 + 224, &[12]).unwrap();
        let magic = 0xc03b_3998;
        put_words(&mut f, places[0], 24, &[1, 1]);
        put_words(&mut f, places[1], 0, &[magic, 1, 1, 4000, 8 | 2]);
        put_words(&mut f, places[2], 0, &[0x6c6c_6c6c; 256]);
        put_words(&mut f, places[3], 0, &[magic, 2, 1, 0]);
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(read(&mut f, 4000 * 1024, 1024).unwrap(), [b'l'; 1024]);
        assert_eq!(read(&mut f, 1024 + 224, 2).unwrap(), [8, 0]);
        assert_eq!(journal_of(&mut f), places);
        assert!(!repair(&mut f).unwrap().repaired);
    }

    #[test]
    fn a_list_that_is_damaged_in_part_keeps_the_rest() {
        let (mut f, node, _) = volume("list");
        // 12 blocks that the inode names, and 88 behind a list.
        let list: Vec<u8> = (3200..3288u32).flat_map(u32::to_le_bytes).collect();
        let first: Vec<u8> = (3000..3012u32).flat_map(u32::to_le_bytes).collect();
        write(&mut f, node + 4, &(100u32 * 1024).to_le_bytes()).unwrap();
        write(&mut f, node + 40, &first).unwrap();
        write(&mut f, node + 88, &3100u32.to_le_bytes()).unwrap();
        write(&mut f, 3100 * 1024, &list).unwrap();
        assert!(repair(&mut f).unwrap().repaired);
        assert!(!repair(&mut f).unwrap().repaired);
        // What was there, as a fill, as numbers that look like chance, and as a list
        // that was never one.
        let odd: Vec<u8> = (1..129u32)
            .flat_map(|i| (i.wrapping_mul(0x9e37_79b9) | 1 << 20).to_le_bytes())
            .collect();
        for (at, bytes, left) in [
            (512, vec![0xff; 512], &list[..]),
            (512, odd.clone(), &list),
            (0, [odd.clone(), odd].concat(), &[]),
        ] {
            write(&mut f, 3100 * 1024 + at, &bytes).unwrap();
            assert!(repair(&mut f).unwrap().modified);
            let now = read(&mut f, node + 88, 4).unwrap();
            assert_eq!(long(&now, 0), if left.is_empty() { 0 } else { 3100 });
            if !left.is_empty() {
                assert_eq!(read(&mut f, 3100 * 1024, left.len()).unwrap(), left);
            }
            assert!(!repair(&mut f).unwrap().repaired);
        }
    }

    #[test]
    fn a_type_that_no_name_confirms_loses_nothing() {
        let (mut f, node, kind) = volume("untyped");
        // Without types in directories, only the inode tells.
        write(&mut f, 1024 + 96, &[0]).unwrap();
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(read(&mut f, kind, 1).unwrap(), [0]);
        let good = read(&mut f, node, 128).unwrap();
        for data in [&b"\0data"[..], b"text\n", b"text\0data"] {
            write(&mut f, 3000 * 1024, data).unwrap();
            write(&mut f, node, &0o120644u16.to_le_bytes()).unwrap();
            assert!(repair(&mut f).unwrap().modified);
            assert_eq!(read(&mut f, node, 100).unwrap(), good[..100]);
            assert!(!repair(&mut f).unwrap().repaired);
        }
        // An empty file is one as well, and a link stays one whatever its size says,
        // or when it says that it is a file.
        let mut link = good.clone();
        put32(&mut link, 28, 0);
        link[40..100].fill(0);
        let mut empty = link.clone();
        put32(&mut empty, 4, 0);
        put(&mut link, 0, 0o120777);
        put32(&mut link, 4, 6);
        link[40..46].copy_from_slice(b"target");
        // Text in ISO-2022-JP begins with an escape. No block has that number.
        let mut other = link.clone();
        other[40..46].copy_from_slice(b"\x1b$B4A;");
        for (inode, at, value) in [
            (&empty, 0, 0o120644),
            (&link, 4, 9),
            (&link, 0, 0o100777),
            (&other, 4, 9),
        ] {
            write(&mut f, node, inode).unwrap();
            repair(&mut f).unwrap();
            write(&mut f, node + at, &(value as u16).to_le_bytes()).unwrap();
            assert!(repair(&mut f).unwrap().modified);
            assert_eq!(read(&mut f, node, 100).unwrap(), inode[..100], "{value:o}");
        }
    }

    #[test]
    fn a_pipe_does_not_share_its_attributes_with_a_file() {
        let (mut f, node, _) = volume("pipe");
        // The first block of the file looks like a block of attributes.
        let mut block = vec![0; 1024];
        put32(&mut block, 0, 0xea02_0000);
        put32(&mut block, 4, 1);
        put32(&mut block, 8, 1);
        block[32..34].copy_from_slice(&[1, 1]);
        put32(&mut block, 44, usize::from(b'a'));
        block[48] = b'a';
        write(&mut f, 3000 * 1024, &block).unwrap();
        let mut pipe = vec![0; 128];
        put(&mut pipe, 0, 0o010644);
        put(&mut pipe, 26, 1);
        put32(&mut pipe, 28, 2);
        put32(&mut pipe, 104, 3000);
        write(&mut f, node + 128, &pipe).unwrap();
        assert!(repair(&mut f).unwrap().modified);
        assert_eq!(long(&read(&mut f, node + 128 + 104, 4).unwrap(), 0), 3000);
        let first = long(&read(&mut f, node + 40, 4).unwrap(), 0);
        assert_ne!(first, 3000);
        assert_eq!(read(&mut f, first * 1024, 1024).unwrap(), block);
        assert!(!repair(&mut f).unwrap().repaired);
    }

    #[test]
    fn a_folder_is_copied_to_a_new_volume() {
        let folder = std::env::temp_dir().join(format!("bu-ext2-folder-{}", std::process::id()));
        let deep = folder.join("deep");
        std::fs::create_dir_all(&deep).unwrap();
        // A folder of many blocks, a file with a map of its own, and a hole.
        for i in 0..300 {
            std::fs::write(deep.join(format!("a rather long name {i}")), i.to_string()).unwrap();
        }
        let long_file: Vec<u8> = (0..700_000usize).map(|i| (i / 1024 + i) as u8).collect();
        std::fs::write(folder.join("long"), &long_file).unwrap();
        let holes = File::create(folder.join("holes")).unwrap();
        std::os::unix::fs::FileExt::write_all_at(&holes, b"end", 300_000).unwrap();
        std::fs::hard_link(folder.join("long"), deep.join("again")).unwrap();
        std::os::unix::fs::symlink("long", folder.join("link")).unwrap();
        std::os::unix::fs::symlink("x".repeat(200), folder.join("long link")).unwrap();
        let formats = [
            Format::default(),
            Format {
                inode: 256,
                compat: features::JOURNAL | features::EXT_ATTR,
                incompat: features::FILETYPE | features::EXTENTS | features::WIDE,
                restrict: features::METADATA_SUMS | features::EXTRA_ISIZE,
                journal: Some(1024),
                ..Format::default()
            },
        ];
        for format in formats {
            let format = Format {
                count: Some(400),
                ..format
            };
            let mut f = filled("filled", format, Some(&folder));
            let report = check(&mut f, asks(Mode::Read), |_, event| match event {
                Event::Problem(problem) => panic!("{}", problem.text),
                _ => Ok(true),
            });
            assert!(!report.unwrap().errors);
            let disk = Disk::open(&mut f, How::default()).unwrap();
            let mut holds = |path: &str| {
                let n = path.split('/').fold(2, |dir, name| {
                    disk.find(&mut f, dir, name.as_bytes()).unwrap().unwrap()
                });
                let inode = disk.inode(&mut f, n).unwrap();
                let mut bytes = Vec::new();
                disk.contents(&mut f, n, &inode, |part, len| {
                    match part {
                        Some(part) => bytes.extend(part),
                        None => bytes.resize(bytes.len() + len, 0),
                    }
                    Ok(())
                })
                .unwrap();
                (word(&inode, 26), bytes)
            };
            assert!(holds("long") == (2, long_file.clone()));
            assert!(holds("deep/again") == (2, long_file.clone()));
            let mut sparse = vec![0; 300_000];
            sparse.extend(b"end");
            assert!(holds("holes") == (1, sparse));
            assert_eq!(holds("link").1, b"long");
            assert_eq!(holds("long link").1, [b'x'; 200]);
            for i in 0..300 {
                let (_, bytes) = holds(&format!("deep/a rather long name {i}"));
                assert_eq!(bytes, i.to_string().as_bytes());
            }
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_block_given_up_stays_after_the_numbers_begin_again() {
        const AT: usize = 4000 * 1024;
        let mut f = image("wrap", journaled());
        assert!(!repair(&mut f).unwrap().repaired);
        let places = journal_of(&mut f);
        let put =
            |f: &mut File, block: usize, at, words: &[u32]| put_words(f, places[block], at, words);
        let magic = 0xc03b_3998;
        for (kind, left) in [(5, b'n'), (9, b'l')] {
            write(&mut f, 1024 + 96, &[2 | 4]).unwrap();
            write(&mut f, AT, &[b'n'; 1024]).unwrap();
            // The last number has an older copy of the block, and zero, which comes
            // next, gives the block up, or is no such list.
            put(&mut f, 0, 24, &[u32::MAX, 1]);
            put(&mut f, 1, 0, &[magic, 1, u32::MAX, 4000, 8 | 2]);
            put(&mut f, 2, 0, &[0x6c6c_6c6c; 256]);
            put(&mut f, 3, 0, &[magic, 2, u32::MAX, 0]);
            put(&mut f, 4, 0, &[magic, kind, 0, 20, 4000]);
            put(&mut f, 5, 0, &[magic, 2, 0, 0]);
            let _ = repair(&mut f);
            assert_eq!(read(&mut f, AT, 1024).unwrap(), [left; 1024]);
        }
    }
}
