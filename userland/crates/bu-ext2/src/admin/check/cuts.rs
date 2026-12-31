//! A volume that changes its shape, cut short after every write to the disk, and with the
//! writes that nothing waited for in another order: e2fsck brings back every file.
use super::super::files::{is_directory, mode, ATTRIBUTES};
use super::super::layout::*;
use super::super::*;
use super::edit::Editor;
use super::switch::{has_backups, is_marked, parts};
use super::tests::{asks, repair};
use super::{check, Event, Mode};
use crate::crc::crc32c;
use crate::features::{DIR_INDEX, DIR_NLINK, EXTRA_ISIZE, EXT_ATTR};
use crate::hash::attribute;
use crate::tape::{record, Event as Step};
use crate::{Format, Ground, Medium, Source};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Mutex;

const BLOCK: usize = 1024;
/// What a disk writes whole or not at all.
const SECTOR: usize = 512;

/// What a name leads to: the mode, the owner, the times, and the attributes of an inode, and
/// what it holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Thing {
    pub inode: Vec<u8>,
    attributes: Vec<(Vec<u8>, Vec<u8>)>,
    pub data: Vec<u8>,
}
pub(super) type Tree = BTreeMap<Vec<u8>, Thing>;

/// The mode, the owner, the size, and the times, also what a large inode has of them.
pub(super) fn kept(inode: &[u8]) -> Vec<u8> {
    let mut kept = inode[..20].to_vec();
    kept.extend(&inode[100..104]);
    kept.extend(&inode[120..124]);
    if is_directory(inode) {
        // Its index can go.
        kept[4..8].fill(0);
    }
    if word(inode, 128 % inode.len()) >= 28 && inode.len() > 128 {
        kept.extend(&inode[132..152]);
    }
    kept
}
/// Everything on a volume, but what lies in /lost+found.
pub(super) fn tree(f: &mut File) -> Result<Tree> {
    tree_with(f, false)
}
fn tree_with(f: &mut File, lost: bool) -> Result<Tree> {
    let disk = Disk::open(f, How::default())?;
    let mut found = Tree::new();
    let mut open = vec![(2, Vec::new())];
    while let Some((n, path)) = open.pop() {
        let inode = disk.inode(f, n)?;
        let mut data = Vec::new();
        if is_directory(&inode) {
            for entry in disk.entries(f, n, false)? {
                let special = [&b"."[..], b".."].contains(&&entry.name[..])
                    || !lost && entry.name == b"lost+found";
                if entry.inode != 0 && !special {
                    let path = [&path[..], b"/", &entry.name].concat();
                    open.push((entry.inode, path));
                }
            }
        } else {
            disk.contents(f, n, &inode, |part, len| {
                match part {
                    Some(part) => data.extend(part),
                    None => data.resize(data.len() + len, 0),
                }
                Ok(())
            })?;
        }
        let mut attributes: Vec<_> = disk
            .attributes(f, &inode)?
            .into_iter()
            .map(|a| (a.name, a.value))
            .collect();
        attributes.sort();
        let thing = Thing {
            inode: kept(&inode),
            attributes,
            data,
        };
        if found.insert(path.clone(), thing).is_some() {
            let text = format!("{} twice", String::from_utf8_lossy(&path));
            return Err(Error::other(text));
        }
    }
    Ok(found)
}
/// What is different, where something is.
fn differs(before: &Tree, now: &Tree) -> Option<String> {
    let mut text = String::new();
    for (path, thing) in before {
        let name = String::from_utf8_lossy(path);
        match now.get(path) {
            None => write!(text, "{name} is gone; ").unwrap(),
            Some(other) if other != thing => {
                let what = if other.data != thing.data {
                    "data"
                } else if other.inode != thing.inode {
                    "inode"
                } else {
                    "attributes"
                };
                write!(text, "{name} has other {what}; ").unwrap();
            }
            _ => {}
        }
    }
    let more = now.keys().filter(|path| !before.contains_key(*path));
    for path in more {
        write!(text, "{} is new; ", String::from_utf8_lossy(path)).unwrap();
    }
    text.truncate(400);
    (!text.is_empty()).then_some(text)
}

/// A path that no other test has, also of those that run at the same time in this process.
fn own_path(name: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("bu-ext2-{name}-{}-{n}", std::process::id()))
}

/// A folder with files of each kind.
pub(super) struct Folder(PathBuf);
impl Folder {
    pub(super) fn new() -> Self {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let top = own_path("cuts");
        let _ = fs::remove_dir_all(&top);
        let deep = top.join("a folder/deep/deeper");
        fs::create_dir_all(&deep).unwrap();
        let many = top.join("many");
        fs::create_dir(&many).unwrap();
        let data = |n: usize| -> Vec<u8> { (0..n).map(|i| (i / 7 + n) as u8).collect() };
        for i in 0..90 {
            let folder = [&top, &deep, &many][i % 3];
            let path = folder.join(format!("file-{i}"));
            fs::write(&path, data(i * 53)).unwrap();
            let bits = [0o644, 0o600, 0o4755][i / 3 % 3];
            fs::set_permissions(&path, fs::Permissions::from_mode(bits)).unwrap();
            if i % 9 == 0 {
                let len = if i % 2 == 0 { 20 } else { 700 };
                bu_sys::xattr::path::set(&path, true, b"user.about", &data(len)).unwrap();
            }
        }
        // Blocks of pointers, and holes.
        fs::write(top.join("long"), data(300 * BLOCK)).unwrap();
        let holes = File::create(deep.join("holes")).unwrap();
        for i in 0..40 {
            let at = i * 3 * BLOCK as u64;
            holes.write_all_at(&data(BLOCK), at).unwrap();
        }
        symlink("a folder/deep", top.join("short")).unwrap();
        symlink("x/".repeat(60), top.join("slow")).unwrap();
        // Folders with the last inodes.
        let last = top.join("zone/inner");
        fs::create_dir_all(&last).unwrap();
        for i in 0..5 {
            fs::write(last.join(format!("z-{i}")), data(i * 700)).unwrap();
            fs::write(top.join(format!("zone/y-{i}")), data(i * 900)).unwrap();
        }
        // One file by many names, whose folder gets an index.
        for i in 0..90 {
            let name = format!("many/another name of the same file, number {i}");
            fs::hard_link(top.join("long"), top.join(name)).unwrap();
        }
        Self(top)
    }
    /// The files of a crowd: a link has its target in the inode alone, and says which it is.
    fn of(name: &str, crowd: &Crowd) -> Self {
        let top = own_path(name);
        let _ = fs::remove_dir_all(&top);
        fs::create_dir_all(top.join("a")).unwrap();
        fs::create_dir_all(top.join("b")).unwrap();
        for i in 0..crowd.front {
            fs::write(top.join(format!("a/{i:05}")), "").unwrap();
        }
        for i in 0..crowd.tail {
            let path = top.join(format!("b/{i:05}"));
            match i % 6 {
                0 => fs::write(path, format!("block {i}").repeat(90)).unwrap(),
                3 => fs::write(path, vec![7; crowd.gap * BLOCK]).unwrap(),
                _ => std::os::unix::fs::symlink(format!("link {i}"), path).unwrap(),
            }
        }
        Self(top)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Many files past the new end. Those of `front` go before the change, so that there are
/// inodes for the others. Of those of `tail`, some go that have `gap` blocks each. What is left
/// has a block here and there, so that the longest run past the new end that no file has is
/// that of the bitmaps and the inodes.
#[derive(Clone, Copy)]
pub(super) struct Crowd {
    front: usize,
    tail: usize,
    gap: usize,
}
/// One volume, and what is done to it.
pub(super) struct Case {
    crowd: Option<Crowd>,
    pub name: &'static str,
    pub format: Format<'static>,
    tool: &'static str,
    /// What stands before the name of the image, and after it.
    args: (&'static [&'static str], &'static [&'static str]),
}
impl Case {
    pub fn of(name: &'static str, format: Format<'static>) -> Self {
        Self {
            crowd: None,
            name,
            format,
            tool: "",
            args: (&[], &[]),
        }
    }
}
pub(super) struct Image {
    pub f: File,
    pub path: PathBuf,
    /// The repair is that of a start (-p), which has to know itself that it must check all.
    pub at_start: bool,
}
impl Image {
    pub(super) fn new(name: &str) -> Self {
        let path = own_path(&format!("cut-{name}"));
        let mut options = fs::OpenOptions::new();
        options.create(true).truncate(true).read(true).write(true);
        let f = options.open(&path).unwrap();
        let at_start = false;
        Self { f, path, at_start }
    }
    pub(super) fn hold(&mut self, bytes: &[u8]) {
        self.f.set_len(bytes.len() as u64).unwrap();
        self.f.write_all_at(bytes, 0).unwrap();
    }
    pub(super) fn bytes(&mut self) -> Vec<u8> {
        let len = self.f.metadata().unwrap().len() as usize;
        read(&mut self.f, 0, len).unwrap()
    }
    /// Repair what is there, and compare the files.
    pub(super) fn whole(&mut self, before: &Tree) -> std::result::Result<(), String> {
        let repaired = match self.at_start {
            true => super::commits::replay(self).0,
            false => repair(&mut self.f).map_err(|e| e.to_string()),
        };
        let repaired = repaired.map_err(|e| format!("e2fsck: {e}"))?;
        if let Some(halted) = repaired.halted {
            return Err(format!("e2fsck halted: {halted:?}"));
        }
        let now = tree(&mut self.f).map_err(|e| format!("reading: {e}"))?;
        if let Some(text) = differs(before, &now) {
            return Err(text);
        }
        let mut left = String::new();
        let report = check(&mut self.f, asks(Mode::Read), |_, event| {
            if let Event::Problem(problem) = event {
                left.push_str(&problem.text);
            }
            Ok(false)
        });
        match report {
            Ok(report) if !report.errors && left.is_empty() => Ok(()),
            _ => Err(format!("a second look finds: {left}")),
        }
    }
}
impl Drop for Image {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Image {
    /// The same when the copy that the change made is damaged as well. Without backups there
    /// can be nothing left to go by, and then nothing is written. Where inodes got other
    /// numbers, some of the files can be in /lost+found.
    fn whole_without_copy(&mut self, before: &Tree) -> std::result::Result<(), String> {
        let mut bytes = self.bytes();
        let mut sb = bytes[1024..2048].to_vec();
        put(&mut sb, 56, 0xef53);
        let (runs, numbers) = parts(&sb);
        let at = runs[0].start * BLOCK;
        bytes[at..at + BLOCK].fill(0x55);
        self.hold(&bytes);
        let Err(text) = self.whole(before) else {
            return Ok(());
        };
        let how = How {
            unchecked: true,
            ..How::default()
        };
        if self.bytes() == bytes && !has_backups(&Disk::of(sb, how).unwrap()) {
            return Ok(());
        }
        if numbers > 0 {
            let all = tree_with(&mut self.f, true).map_err(|e| format!("reading all: {e}"))?;
            let all: BTreeSet<_> = all
                .values()
                .map(|thing| (&thing.data, &thing.attributes))
                .collect();
            if before
                .values()
                .all(|thing| all.contains(&(&thing.data, &thing.attributes)))
            {
                return Ok(());
            }
        }
        Err(format!("without the copy: {text}"))
    }
}

/// Numbers that look like chance, and are the same each time.
pub(super) struct Chance(pub u64);
impl Chance {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }
}

/// Cut the writes after each sector, and in other orders. The answer is how many cuts there
/// were, and what the first bad ones did.
pub(super) fn cut(
    image: &mut Image,
    start: &[u8],
    steps: &[Step],
    before: &Tree,
    every: usize,
) -> (usize, Vec<String>) {
    // What is on the disk for certain, and all that was written.
    let mut settled = start.to_vec();
    let mut now = settled.clone();
    let mut waiting: Vec<(usize, &[u8])> = Vec::new();
    let (mut cuts, mut bad, mut blocks) = (0, Vec::new(), 0);
    let mut chance = Chance(0x9e37_79b9_7f4a_7c15);
    let mut look = |bytes: &[u8], what: &dyn Fn() -> String| {
        cuts += 1;
        image.hold(bytes);
        if let Err(text) = image.whole(before) {
            bad.push(format!("{}: {text}", what()));
        }
        if is_marked(&bytes[1024..2048]) {
            cuts += 1;
            image.hold(bytes);
            if let Err(text) = image.whole_without_copy(before) {
                bad.push(format!("{}: {text}", what()));
            }
        }
    };
    for (i, step) in steps.iter().enumerate() {
        match step {
            Step::Settle => {
                settled = now.clone();
                waiting.clear();
            }
            Step::Length(len) => {
                now.resize(*len, 0);
                settled.resize(*len, 0);
                look(&now, &|| format!("step {i}, length {len}"));
            }
            Step::Write(at, data) => {
                // Any superblock can be cut in two, and no order of writes helps where there is
                // no other. This is about one with a mark, which nothing else can read.
                let marks = *at == 1024 && (is_marked(&now[1024..2048]) || is_marked(data));
                let piece = if *at == 1024 && !marks { BLOCK } else { SECTOR };
                for (k, part) in data.chunks(piece).enumerate() {
                    let at = at + k * piece;
                    put_at(&mut now, at, part);
                    waiting.push((at, part));
                    let place = at / BLOCK;
                    blocks += 1;
                    if blocks % every != 0 && place != 1 {
                        continue;
                    }
                    look(&now, &|| format!("step {i}, block {place}"));
                    if waiting.len() == 1 {
                        continue;
                    }
                    // This one alone is there, and then any of those since the last wait.
                    let mut other = settled.clone();
                    put_at(&mut other, at, part);
                    look(&other, &|| format!("step {i}, block {place} alone"));
                    let mut other = settled.clone();
                    for &(at, part) in &waiting {
                        if chance.below(2) == 0 {
                            put_at(&mut other, at, part);
                        }
                    }
                    look(&other, &|| format!("step {i}, some to {place}"));
                }
            }
        }
    }
    (cuts, bad)
}

/// The disk once some steps are done.
fn after(start: &[u8], steps: &[Step]) -> Vec<u8> {
    let mut bytes = start.to_vec();
    for step in steps {
        match step {
            Step::Settle => {}
            Step::Length(len) => bytes.resize(*len, 0),
            Step::Write(at, data) => put_at(&mut bytes, *at, data),
        }
    }
    bytes
}
fn put_at(bytes: &mut Vec<u8>, at: usize, data: &[u8]) {
    if bytes.len() < at + data.len() {
        bytes.resize(at + data.len(), 0);
    }
    bytes[at..at + data.len()].copy_from_slice(data);
}

pub(super) fn cases() -> Vec<Case> {
    let old = Format {
        blocks: 4096,
        count: Some(192),
        per: Some(1024),
        compat: EXT_ATTR | RESIZE | DIR_INDEX,
        incompat: FILETYPE,
        restrict: SPARSE | LARGE_FILE,
        growth: Some(8192),
        lazy_tables: true,
        ..Format::default()
    };
    let new = Format {
        inode: 256,
        flex: 4,
        incompat: FILETYPE | EXTENTS | WIDE | FLEX,
        restrict: SPARSE | LARGE_FILE | METADATA_SUMS | EXTRA_ISIZE | DIR_NLINK,
        ..old.clone()
    };
    let small = |format: &Format<'static>| Format {
        inode: 128,
        restrict: format.restrict & !EXTRA_ISIZE,
        ..format.clone()
    };
    let narrow = |format: &Format<'static>| Format {
        incompat: format.incompat & !WIDE,
        ..format.clone()
    };
    // Descriptors of 8 groups, and of so many that they have two blocks and more.
    let groups = |format: &Format<'static>, count: usize| Format {
        per: Some(512),
        blocks: count * 512,
        count: Some(count * 24),
        ..format.clone()
    };
    let one = |format: &Format<'static>| Format {
        per: Some(4096),
        flex: 1,
        incompat: format.incompat & !FLEX,
        compat: format.compat & !RESIZE,
        growth: None,
        ..format.clone()
    };
    let meta = |format: &Format<'static>| Format {
        compat: format.compat & !RESIZE,
        incompat: format.incompat | META_BG,
        growth: None,
        ..format.clone()
    };
    let bare = |format: &Format<'static>| Format {
        compat: format.compat & !RESIZE | SPARSE_2,
        copies: 0,
        growth: None,
        ..format.clone()
    };
    let journal = |format: &Format<'static>| Format {
        compat: format.compat | JOURNAL | ORPHAN_FILE,
        journal: Some(1024),
        ..format.clone()
    };
    let orphans = |format: &Format<'static>| Format {
        compat: format.compat | ORPHAN_FILE,
        ..format.clone()
    };
    let quota = |format: &Format<'static>| Format {
        restrict: format.restrict | QUOTA | PROJECT,
        quotas: [true; 3],
        ..format.clone()
    };
    let plain = |format: &Format<'static>| Format {
        restrict: format.restrict & !METADATA_SUMS,
        ..format.clone()
    };
    let grouped = |format: &Format<'static>| Format {
        restrict: format.restrict & !METADATA_SUMS | GROUP_SUMS,
        ..format.clone()
    };
    let sums: (&[_], &[_]) = (&["-O", "metadata_csum"], &[]);
    let uuid: (&[_], &[_]) = (&["-f", "-U", "01234567-89ab-cdef-0123-456789abcdef"], &[]);
    let values = |format: &Format<'static>| Format {
        incompat: format.incompat | EA_INODES,
        ..format.clone()
    };
    let widen: (&[_], &[_]) = (&["-I", "256"], &[]);
    let more: (&[_], &[_]) = (&["-b"], &[]);
    let less: (&[_], &[_]) = (&["-s"], &[]);
    let least: (&[_], &[_]) = (&["-M"], &[]);
    let size = |size: &'static [&'static str]| (&[][..], size);
    let all = [
        ("inodes", old.clone(), "tune2fs", widen),
        ("inodes-sums", small(&new), "tune2fs", widen),
        ("inodes-one", one(&old), "tune2fs", widen),
        ("inodes-meta", meta(&small(&new)), "tune2fs", widen),
        ("inodes-journal", journal(&small(&new)), "tune2fs", widen),
        ("wider", groups(&narrow(&new), 8), "resize2fs", more),
        ("wider-one", one(&narrow(&new)), "resize2fs", more),
        ("wider-meta", meta(&narrow(&new)), "resize2fs", more),
        ("wider-bare", bare(&narrow(&new)), "resize2fs", more),
        ("wider-far", groups(&narrow(&new), 40), "resize2fs", more),
        ("narrower-far", groups(&new, 40), "resize2fs", less),
        ("narrower", groups(&new, 8), "resize2fs", less),
        ("narrower-one", one(&new), "resize2fs", less),
        ("narrower-meta", meta(&new), "resize2fs", less),
        ("sums", small(&plain(&new)), "tune2fs", sums),
        (
            "sums-old",
            old.clone(),
            "tune2fs",
            (&["-O", "uninit_bg"], &[]),
        ),
        (
            "no-sums",
            new.clone(),
            "tune2fs",
            (&["-O", "^metadata_csum"], &[]),
        ),
        ("sums-both", small(&grouped(&new)), "tune2fs", sums),
        ("uuid", journal(&new), "tune2fs", uuid),
        ("uuid-old", bare(&grouped(&new)), "tune2fs", uuid),
        ("larger", old.clone(), "resize2fs", size(&["7000"])),
        ("larger-far", bare(&new), "resize2fs", size(&["40000"])),
        ("larger-meta", meta(&new), "resize2fs", size(&["7000"])),
        ("smaller", old.clone(), "resize2fs", size(&["3000"])),
        ("smaller-new", quota(&new), "resize2fs", size(&["3000"])),
        ("smaller-meta", meta(&new), "resize2fs", size(&["3000"])),
        ("less", old.clone(), "resize2fs", size(&["2049"])),
        (
            "less-sums",
            values(&quota(&new)),
            "resize2fs",
            size(&["-f", "2048"]),
        ),
        (
            "less-pointers",
            orphans(&small(&plain(&new))),
            "resize2fs",
            least,
        ),
        ("less-orphans", orphans(&new), "resize2fs", least),
        ("least", journal(&new), "resize2fs", least),
        ("least-old", old.clone(), "resize2fs", least),
    ];
    // Groups without room for more of them, whose tables are longer than any gap.
    let crowded = |format: &Format<'static>, groups: usize, inodes: usize| Format {
        blocks: groups * 1024 + 1,
        count: Some(groups * inodes),
        compat: format.compat & !RESIZE,
        growth: None,
        ..format.clone()
    };
    let crowd = |front, tail, gap| Some(Crowd { front, tail, gap });
    let crowds = [
        // The copy has 5 blocks and more, and a group begins with 2 bitmaps.
        (
            "crowd",
            crowded(&old, 4, 256),
            size(&["-f", "2049"]),
            crowd(500, 500, 24),
        ),
        // The same with 11 blocks behind the 8 bitmaps of four groups.
        (
            "crowd-flex",
            crowded(&new, 8, 384),
            size(&["-f", "4097"]),
            crowd(1520, 1500, 10),
        ),
        (
            "crowd-thousands",
            crowded(&old, 8, 1024),
            size(&["-f", "4097"]),
            crowd(4080, 4000, 4),
        ),
        (
            "crowd-least",
            crowded(&small(&new), 8, 1024),
            least,
            crowd(4080, 4000, 4),
        ),
    ];
    let crowds = crowds.map(|(name, format, args, crowd)| Case {
        crowd,
        name,
        format,
        tool: "resize2fs",
        args,
    });
    let all = all.map(|(name, format, tool, args)| Case {
        crowd: None,
        name,
        format,
        tool,
        args,
    });
    all.into_iter().chain(crowds).collect()
}

/// Make a file the value of an attribute of another one, as the kernel keeps a long value.
fn make_value(f: &mut File) {
    let disk = Disk::open(f, How::default()).unwrap();
    let mut find = |path: &[&[u8]]| {
        let step = |dir, name: &&[u8]| disk.find(f, dir, name).unwrap().unwrap();
        path.iter().fold(2, step)
    };
    let value = find(&[b"zone", b"inner", b"z-4"]);
    let folder = find(&[b"zone", b"inner"]);
    let user = find(&[b"many", b"file-80"]);
    let mut inode = disk.inode(f, value).unwrap();
    let mut data = Vec::new();
    let mut take = |part: Option<&[u8]>, _| {
        data.extend(part.unwrap());
        Ok(())
    };
    disk.contents(f, value, &inode, &mut take).unwrap();
    let sum = crc32c(disk.seed, &data);
    let flags = long(&inode, 32) | HOLDS_VALUE;
    for (at, to) in [(8, sum as usize), (12, 0), (32, flags), (36, 1)] {
        put32(&mut inode, at, to);
    }
    let mut entry = vec![3, 1, 0, 0];
    let hash = attribute(b"big", &sum.to_le_bytes());
    for n in [value as u32, data.len() as u32, hash] {
        entry.extend(n.to_le_bytes());
    }
    entry.extend(b"big");
    let mut owner = disk.inode(f, user).unwrap();
    let inner = 128 + word(&owner, 128);
    put32(&mut owner, inner, ATTRIBUTES);
    owner[inner + 4..inner + 4 + entry.len()].copy_from_slice(&entry);
    let mut ed = Editor::new(f, disk, true, None).unwrap();
    ed.stage_inode(value, inode).unwrap();
    ed.stage_inode(user, owner).unwrap();
    ed.unname(folder, b"z-4").unwrap();
    ed.finish().unwrap();
}
/// The volume of a case with its files, and an index in the folder that is long enough.
pub(super) fn made(case: &Case, folder: &Folder, image: &mut Image) -> Tree {
    let options = Format {
        uuid: bu_uuid::Uuid([1; 16]),
        seed: bu_uuid::Uuid([2; 16]),
        time: 1_700_000_000,
        ..case.format.clone()
    };
    // Whatever nobody wrote is not zero.
    image.hold(&vec![0xa5; options.blocks * options.size]);
    let own = case.crowd.map(|crowd| Folder::of(case.name, &crowd));
    let folder = own.as_ref().unwrap_or(folder);
    let source = Source::read(&folder.0, true, None).unwrap();
    let mut plan = options.plan().unwrap();
    plan.fill(&source).unwrap();
    let mut ground = Ground::fresh(&mut image.f);
    ground.medium = Medium::Used;
    plan.write(ground).unwrap();
    if case.name.starts_with("less") || case.crowd.is_some() {
        // The last inodes have room before them.
        let list = own_path(&format!("list-{}", case.name));
        let gone = |i: usize| ["", "a folder/deep/deeper/", "many/"][i % 3].to_owned();
        let lines = (0..60).map(|i| format!("rm \"/{}file-{i}\"\n", gone(i)));
        let mut lines: Vec<_> = lines.collect();
        if let Some(crowd) = &case.crowd {
            lines = (0..crowd.front)
                .map(|i| format!("rm /a/{i:05}\n"))
                .collect();
            let gaps = (3..crowd.tail).step_by(6);
            lines.extend(gaps.map(|i| format!("rm /b/{i:05}\n")));
        }
        fs::write(&list, lines.concat()).unwrap();
        let args = ["-w", "-f"].map(OsString::from).into_iter();
        let args: Vec<_> = args
            .chain([list.clone().into(), image.path.clone().into()])
            .collect();
        run("debugfs", "", &args, &mut io::sink()).unwrap();
        fs::remove_file(list).unwrap();
    }
    if case.format.incompat & EA_INODES != 0 {
        make_value(&mut image.f);
    }
    let pack = super::Request {
        pack: true,
        ..asks(Mode::Yes)
    };
    let report = check(&mut image.f, pack, |_, _| Ok(true)).unwrap();
    assert!(!report.errors, "{}", case.name);
    let tree = tree(&mut image.f).unwrap();
    if let Some(crowd) = &case.crowd {
        assert_eq!(tree.len(), 3 + crowd.tail - (crowd.tail + 2) / 6);
        return tree;
    }
    assert!(tree.len() > 130, "{}: {}", case.name, tree.len());
    let has = |name: &[u8]| {
        let mut all = tree.values().flat_map(|thing| &thing.attributes);
        all.any(|a| a.0 == name)
    };
    assert!(has(b"user.about"));
    assert_eq!(has(b"user.big"), case.format.incompat & EA_INODES != 0);
    assert!(tree.values().any(|thing| mode(&thing.inode) >> 12 == 10));
    tree
}
/// Do it once, and then again up to each write.
fn cut_case(case: &Case, folder: &Folder) -> (usize, Vec<String>) {
    let mut image = Image::new(case.name);
    let before = made(case, folder, &mut image);
    let start = image.bytes();
    let (first, last) = case.args;
    let place = image.path.clone().into_os_string();
    let args: Vec<_> = first
        .iter()
        .map(OsString::from)
        .chain([place])
        .chain(last.iter().map(OsString::from))
        .collect();
    let mut out = Vec::new();
    let (done, steps) = record(|| run(case.tool, "", &args, &mut out));
    if let Err(e) = done {
        let said = e.get_ref().and_then(|e| e.downcast_ref::<Reported>());
        let said = said.map(|said| String::from_utf8_lossy(&said.text).into_owned());
        panic!("{}: {e} {said:?}", case.name);
    }
    image
        .whole(&before)
        .unwrap_or_else(|text| panic!("{} is not whole at its end: {text}", case.name));
    // All cuts take minutes, so CUT_ALL asks for them.
    let every = match (std::env::var_os("CUT_ALL"), case.crowd) {
        (Some(_), _) => 1,
        (None, None) => 7,
        (None, Some(_)) => 61,
    };
    let (mut cuts, mut bad) = cut(&mut image, &start, &steps, &before, every);
    // The repair can be cut short as well.
    for part in 1..4 {
        let bytes = after(&start, &steps[..steps.len() * part / 4]);
        image.hold(&bytes);
        if is_marked(&bytes[1024..2048]) {
            // One that only looks finds nothing wrong but that.
            let looked = check(&mut image.f, asks(Mode::Read), |_, _| Ok(false));
            assert!(looked.unwrap().errors, "{}: nothing to do", case.name);
            assert!(image.bytes() == bytes, "{}: it only looks", case.name);
        }
        let (done, steps) = record(|| repair(&mut image.f));
        if done.is_err() {
            continue;
        }
        let (more, wrong) = cut(&mut image, &bytes, &steps, &before, every);
        cuts += more;
        bad.extend(
            wrong
                .into_iter()
                .map(|text| format!("repair {part}: {text}")),
        );
    }
    for text in &mut bad {
        text.insert_str(0, &format!("{}: ", case.name));
    }
    (cuts, bad)
}

#[test]
fn a_change_that_is_cut_short_costs_no_file() {
    let folder = Folder::new();
    let only = std::env::var("CUT_CASE").ok();
    let cases = cases();
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Relaxed)) {
                    if only.as_deref().is_none_or(|only| case.name == only) {
                        let (cuts, bad) = cut_case(case, &folder);
                        bu_sys::println!("{}: {cuts} cuts, {} bad", case.name, bad.len());
                        results.lock().unwrap().push((cuts, bad));
                    }
                }
            });
        }
    });
    let results = results.into_inner().unwrap();
    let all: usize = results.iter().map(|(cuts, _)| cuts).sum();
    let bad = results
        .into_iter()
        .flat_map(|(_, bad)| bad.into_iter().take(4));
    let bad: Vec<_> = bad.collect();
    bu_sys::println!("{all} cuts");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
