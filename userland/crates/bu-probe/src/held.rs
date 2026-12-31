//! Which parts of a disk are in use, for a command that moves or discards what is on it. What
//! nobody uses stays so, because this program claims it until it is done.
use crate::{
    entry,
    loops::{Loops, Nodes, Under},
    target::{self, mounted, swapped, Number, DEVICES},
};
use bu_sys::storage::{partition, Partition};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

/// The range of a disk that is in use as a whole.
pub const WHOLE: [u64; 2] = [0, u64::MAX];

/// The parts of a disk that are in use, and the claims on the others, which end with this.
#[derive(Default)]
pub struct Held {
    /// Each part from its first byte to its end.
    pub parts: Vec<[u64; 2]>,
    whole: Option<File>,
    claims: Vec<File>,
    /// The claims on partitions of a disk of which another one is in use.
    apart: Vec<(Known, File)>,
}
/// The number that the kernel has for a partition, with its first byte and its end.
pub type Known = (u32, [u64; 2]);
impl Held {
    /// The claim on the whole disk, if there is one, and the others end. The kernel reads the
    /// table of a claimed disk again only for the one who claimed it, so that nobody can mount
    /// a partition of the old table before that.
    pub fn whole(self) -> Option<File> {
        self.whole
    }
    /// Have the kernel drop these partitions of the disk FILE, when no claim on the whole of it
    /// keeps them from being mounted until the table is read again. It drops only one that is
    /// not open, so each claim ends right before. Whoever comes in between is not missed: the
    /// kernel refuses then, and has all of them again. The result is what it dropped.
    pub fn forget(
        &mut self,
        file: &File,
        goes: impl Fn([u64; 2]) -> bool,
    ) -> Result<Vec<Known>, (u32, io::Error)> {
        let all = std::mem::take(&mut self.apart).into_iter();
        let (going, rest): (Vec<_>, _) = all.partition(|((_, range), _)| goes(*range));
        self.apart = rest;
        let mut gone = Vec::new();
        for (one, claim) in going {
            drop(claim);
            if let Err(e) = partition(file, Partition::Delete, one.0 as i32, 0, 0) {
                restore(file, &gone);
                return Err((one.0, e));
            }
            gone.push(one);
        }
        Ok(gone)
    }
}
/// Give the kernel partitions again that it dropped. The result says what it did not take.
pub fn restore(file: &File, gone: &[Known]) -> Vec<(u32, io::Error)> {
    let add = |&(n, [start, end]): &Known| {
        let size = (end - start) as i64;
        let done = partition(file, Partition::Add, n as i32, start as i64, size);
        done.err().map(|e| (n, e))
    };
    gone.iter().filter_map(add).collect()
}

/// A partition that the kernel has of a device.
struct Part {
    number: Number,
    /// Its number in the table.
    index: u32,
    name: OsString,
    dir: PathBuf,
    /// From the first byte to the end.
    range: [u64; 2],
}
/// `None` means that the system does not tell.
fn partitions(dir: &Path) -> Option<Vec<Part>> {
    let mut found = Vec::new();
    for one in fs::read_dir(dir).ok()? {
        let one = one.ok()?;
        let dir = one.path();
        if !dir.join("partition").exists() {
            continue;
        }
        let bytes = |name| Some(entry::number(&dir, name)? * 512);
        let start = bytes("start")?;
        found.push(Part {
            number: target::number(&dir)?,
            index: entry::number(&dir, "partition")? as u32,
            name: one.file_name(),
            range: [start, start + bytes("size")?],
            dir,
        });
    }
    Some(found)
}

/// The loop devices over an open image or disk, or over a partition of that disk: the number of each,
/// and whether it can be written to. The last value says whether there is surely no other.
pub fn loops_over(file: &File) -> io::Result<(Vec<(Number, bool)>, bool)> {
    let meta = file.metadata()?;
    let mut below = vec![Under::of(&meta)];
    if let Under::Device((major, minor)) = below[0] {
        let parts = partitions(&entry::sysfs(Path::new("/"), major, minor));
        below.extend(parts.into_iter().flatten().map(|p| Under::Device(p.number)));
    }
    let (loops, bytes) = (Loops::system(), target::size(file)?);
    let (mut found, mut sure) = (Vec::new(), true);
    for what in below {
        let (over, all) = loops.over(what, bytes);
        sure &= all;
        found.extend(over.into_iter().map(|one| {
            let flags = one.status.as_ref().map_or(0, |status| status.flags);
            (one.whole, flags & bu_sys::loopdev::READ_ONLY == 0)
        }));
    }
    Ok((found, sure))
}

/// Claim a device. The kernel refuses that while anyone else has a claim on it, or on a part
/// of it, as a mount has.
fn claim(node: &Path, number: Number) -> Option<File> {
    let mut options = OpenOptions::new();
    let options = options.read(true).custom_flags(bu_sys::OpenFlags::EXCL as i32);
    let file = options.open(node).ok()?;
    let meta = file.metadata().ok()?;
    (Under::of(&meta) == Under::Device(number)).then_some(file)
}

/// The parts of the disk at PATH that are in use now. FILE is the same disk or image, open,
/// and CLAIMED tells that it is the claim on the disk. `None` means that the system does not
/// tell. As long as the result lives, the kernel refuses to mount what is free now. Only a new
/// loop device over the disk or the image gets around that.
pub fn held(path: &Path, file: &File, claimed: bool) -> Option<Held> {
    let meta = file.metadata().ok()?;
    let mut held = Held::default();
    if meta.is_file() && bu_sys::is_alone(file) {
        return Some(held);
    }
    let root = Path::new("/");
    let (nodes, loops) = (Nodes::new(root), Loops::system());
    let used = |number| mounted(number) || swapped(number);
    // The devices that this program has claimed, and what is to be claimed over them.
    let mut below = vec![(Under::of(&meta), [0, target::size(file).ok()?])];
    let mut sysfs = true;
    if DEVICES && meta.file_type().is_block_device() {
        let disk = bu_mount::device(meta.rdev());
        let parts = partitions(&entry::sysfs(root, disk.0, disk.1));
        sysfs = parts.is_some();
        held.whole = if claimed { None } else { claim(path, disk) };
        if claimed || held.whole.is_some() {
            let parts = parts.into_iter().flatten();
            below.extend(parts.map(|p| (Under::Device(p.number), p.range)));
        } else {
            below.clear();
            // One partition that has its own user, or none, shows that nobody has the whole.
            let mut divided = false;
            for p in parts? {
                let busy = used(p.number);
                let free = match busy {
                    true => None,
                    false => nodes.find(p.number, &p.name).and_then(|node| claim(&node, p.number)),
                };
                let mut holders = fs::read_dir(p.dir.join("holders")).into_iter().flatten();
                divided |= busy || free.is_some() || holders.next().is_some();
                match free {
                    Some(free) => {
                        held.apart.push(((p.index, p.range), free));
                        below.push((Under::Device(p.number), p.range));
                    }
                    None => held.parts.push(p.range),
                }
            }
            if !divided || used(disk) {
                held.parts.push(WHOLE);
            }
            // A loop device over the whole claims nothing of it.
            below.push((Under::Device(disk), [0, target::size(file).ok()?]));
        }
    }
    let mut seen = BTreeSet::new();
    while let Some((what, [from, end])) = below.pop() {
        let (over, sure) = loops.over(what, end - from);
        if !sure {
            return None;
        }
        for one in over {
            if !seen.insert(one.whole) {
                continue;
            }
            let (offset, limit) = one.status.as_ref().map_or((0, 0), |s| (s.offset, s.size_limit));
            let start = from.saturating_add(offset).min(end);
            let end = if limit == 0 { end } else { start.saturating_add(limit).min(end) };
            let parts = partitions(&one.dir);
            sysfs &= parts.is_some();
            let parts = parts.unwrap_or_default();
            let busy = used(one.whole) || parts.iter().any(|p| used(p.number));
            let node = one.node.as_ref().filter(|_| !busy);
            let Some(claim) = node.and_then(|node| claim(node, one.whole)) else {
                held.parts.push([start, end]);
                continue;
            };
            held.claims.push(claim);
            below.push((Under::Device(one.whole), [start, end]));
            let at = |[a, b]: [u64; 2]| [a, b].map(|n| start.saturating_add(n).min(end));
            below.extend(parts.iter().map(|p| (Under::Device(p.number), at(p.range))));
        }
    }
    // Without sysfs, nobody tells whether one is over a partition of the disk.
    let over_disk = |status: &bu_sys::loopdev::Status| status.rdevice != 0;
    let mut others = loops.all.iter().filter(|one| !seen.contains(&one.whole));
    if !sysfs && others.any(|one| one.status.as_ref().is_some_and(over_disk)) {
        return None;
    }
    Some(held)
}
