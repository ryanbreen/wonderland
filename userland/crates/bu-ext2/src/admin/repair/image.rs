//! Images that e2image writes: the metadata packed together, or in the places where
//! it lies on the volume, or that in the QCOW2 format. What counts as metadata, what
//! is said, and the layout of the packed form are as Debian 13's e2image has them.
use super::super::dump::Choice;
use super::super::files::{attribute_block, has_extents, is_inline, mode};
use super::super::layout::{How, EXTENT_NODE, INODES_UNUSED};
use super::*;
use std::collections::BTreeSet;
use std::ops::Range;
use std::os::unix::fs::fchown;
use std::time::Instant;
mod qcow;

const USAGE: &str =
    "Usage: e2image [ -r|-Q ] [ -af ] [ -b superblock ] [ -B blocksize ] device image-file
       e2image -r [ -acfnp ] [ -b superblock ] [ -B blocksize ] device image-file
";
const IN_USE: &str = "
Running e2image on a R/W mounted filesystem can result in an
inconsistent image which will not be useful for debugging purposes.
Use -f option if you really want to do that.
";
/// How much is read at once.
const CHUNK: usize = 1 << 20;

fn refused(text: impl Into<Vec<u8>>) -> Error {
    reported(text.into(), 1)
}

/// Part of a volume, and where its bytes lie in the source. Without a place it is
/// all zeros.
struct Piece {
    at: usize,
    from: Option<usize>,
    len: usize,
}

/// Read as much as can be read. What is left out is told, by its number, and noted.
struct Source<'a> {
    f: &'a mut File,
    size: usize,
    failed: bool,
}
impl Source<'_> {
    /// The blocks from a place on, each of them if it could be read.
    fn blocks(&mut self, at: usize, piece: &Piece) -> Result<Vec<Option<Vec<u8>>>> {
        let size = self.size;
        let Some(from) = piece.from else {
            return Ok(vec![Some(vec![0; size]); piece.len / size]);
        };
        if let Ok(data) = read(self.f, from, piece.len) {
            return Ok(data.chunks(size).map(|b| Some(b.to_vec())).collect());
        }
        let mut found = Vec::new();
        for i in 0..piece.len / size {
            found.push(match read(self.f, from + i * size, size) {
                Ok(data) => Some(data),
                Err(e) => {
                    let (why, n) = (reason(&e), at / size + i);
                    writeln!(bu_sys::messages(), "e2image: {why} error reading block {n}")?;
                    self.failed = true;
                    None
                }
            });
        }
        Ok(found)
    }
}

/// The blocks that an image of a volume has.
struct Chosen<'a> {
    disk: &'a Disk,
    source: Source<'a>,
    /// Those of files as well.
    data: bool,
    runs: Vec<Range<usize>>,
    /// The ends of the tables of inodes, which were never used.
    idle: Vec<Range<usize>>,
    /// Blocks that lead to others, and how many steps they are above the data.
    seen: BTreeSet<(usize, usize)>,
}
impl Chosen<'_> {
    fn add(&mut self, first: usize, count: usize) {
        let end = first.saturating_add(count).min(self.disk.blocks);
        if first >= end || first < self.disk.first.min(1) {
            return;
        }
        match self.runs.last_mut() {
            Some(last) if last.end == first => last.end = end,
            _ => self.runs.push(first..end),
        }
    }
    fn block(&mut self, n: usize) -> Result<Option<Vec<u8>>> {
        let size = self.disk.size;
        let piece = Piece {
            at: n * size,
            from: Some(n * size),
            len: size,
        };
        Ok(self.source.blocks(piece.at, &piece)?.pop().flatten())
    }
    /// A block that leads to others, unless it was read before or cannot be one.
    fn leads(&mut self, n: usize, depth: usize) -> Result<Option<Vec<u8>>> {
        if n == 0 || n >= self.disk.blocks || !self.seen.insert((n, depth)) {
            return Ok(None);
        }
        self.add(n, 1);
        self.block(n)
    }
    fn pointers(&mut self, n: usize, depth: usize, data: bool) -> Result<()> {
        if depth == 0 {
            if data && n != 0 {
                self.add(n, 1);
            }
            return Ok(());
        }
        if depth == 1 && !data {
            if n != 0 {
                self.add(n, 1);
            }
            return Ok(());
        }
        let block = self.leads(n, depth)?.unwrap_or_default();
        for next in block.chunks_exact(4) {
            self.pointers(long(next, 0), depth - 1, data)?;
        }
        Ok(())
    }
    /// What a node of a tree of extents leads to. A damaged one leads nowhere.
    fn extents(&mut self, node: &[u8], most: usize, data: bool) -> Result<()> {
        let depth = word(node, 6);
        if word(node, 0) != EXTENT_NODE || depth > most {
            return Ok(());
        }
        for entry in node[12..].chunks_exact(12).take(word(node, 2)) {
            if depth == 0 {
                let len = word(entry, 4);
                let count = if len > 0x8000 { len - 0x8000 } else { len };
                if data {
                    self.add(long(entry, 8) | word(entry, 6) << 32, count);
                }
                continue;
            }
            let next = long(entry, 4) | word(entry, 8) << 32;
            if let Some(child) = self.leads(next, depth)? {
                self.extents(&child, depth - 1, data)?;
            }
        }
        Ok(())
    }
    fn inode(&mut self, n: usize, inode: &[u8]) -> Result<()> {
        let kind = mode(inode) >> 12;
        // The list of bad blocks has neither a mode nor a link, and what it leads to
        // cannot be read.
        let bad = n == 1;
        if !bad && (word(inode, 26) == 0 || mode(inode) == 0) {
            return Ok(());
        }
        let attributes = attribute_block(inode);
        if attributes != 0 {
            self.add(attributes, 1);
        }
        if matches!(kind, 1 | 2 | 6 | 12) || is_inline(inode) {
            return Ok(());
        }
        if self.disk.fast_link(inode).is_some() {
            return Ok(());
        }
        // What the volume keeps in files of its own, among them the list of orphans and
        // the quotas of projects, is metadata, but for the room for more descriptors,
        // and so are directories and the targets of links.
        let sb = &self.disk.sb;
        let first = if long(sb, 76) == 0 { 11 } else { long(sb, 84) };
        let own = n < first || [0x280, 620].iter().any(|&at| long(sb, at) == n);
        let data = !bad && (self.data || (kind != 8 || own) && n != 7);
        if has_extents(inode) {
            return self.extents(&inode[40..100], 5, data);
        }
        for i in 0usize..15 {
            self.pointers(long(inode, 40 + i * 4), i.saturating_sub(11), data)?;
        }
        Ok(())
    }
    /// What a group keeps for itself, and what its inodes lead to.
    fn group(&mut self, g: usize) -> Result<()> {
        let disk = self.disk;
        let group = disk.group(self.source.f, g)?;
        if disk.places(g, group.block_map, 1) {
            self.add(group.block_map, 1);
        }
        if disk.places(g, group.inode_map, 1) && !group.says(INODES_UNUSED) {
            self.add(group.inode_map, 1);
        }
        if !disk.places(g, group.table, disk.table) {
            return Ok(());
        }
        let used = if group.says(INODES_UNUSED) {
            0
        } else if group.expected == Some(group.sum) {
            disk.ipg.saturating_sub(group.unused)
        } else {
            disk.ipg
        };
        let (size, bytes) = (disk.size, disk.inode_bytes());
        let count = (used * bytes).div_ceil(size);
        self.add(group.table, count);
        self.idle
            .push(group.table + count..group.table + disk.table);
        for first in (0..count).step_by(CHUNK / size) {
            let at = (group.table + first) * size;
            let piece = Piece {
                at,
                from: Some(at),
                len: (count - first).min(CHUNK / size) * size,
            };
            let table = self.source.blocks(at, &piece)?;
            for (i, block) in table.iter().enumerate() {
                let n = g * disk.ipg + (first + i) * (size / bytes) + 1;
                for (i, inode) in block.iter().flat_map(|b| b.chunks_exact(bytes)).enumerate() {
                    self.inode(n + i, inode)?;
                }
            }
        }
        Ok(())
    }
    /// Every block that is in use, but for those that the device has lost and the idle
    /// ones. Of a group whose bitmap cannot be read, that is all of them.
    fn in_use(&mut self) -> Result<()> {
        let disk = self.disk;
        let owned = std::mem::take(&mut self.runs);
        for g in 0..disk.count {
            let (group, span) = (disk.group(self.source.f, g)?, disk.span(g));
            let Ok(map) = disk.block_map(self.source.f, g, &group) else {
                self.add(span.start, span.len());
                continue;
            };
            for i in (0..span.len().div_ceil(disk.ratio)).filter(|&i| bit(&map, i)) {
                let first = span.start + i * disk.ratio;
                self.add(first, disk.ratio.min(span.end - first));
            }
        }
        let used = std::mem::replace(&mut self.runs, owned);
        let bad = disk.bad_blocks(self.source.f).unwrap_or_default();
        let bad = bad.iter().map(|run| run.block..run.block + run.count);
        let mut without: Vec<_> = self.idle.drain(..).chain(bad).collect();
        without.sort_unstable_by_key(|run| run.start);
        let mut without = without.into_iter().peekable();
        for run in used {
            let mut start = run.start;
            while start < run.end {
                while without.next_if(|out| out.end <= start).is_some() {}
                let out = without.peek().cloned().unwrap_or(run.end..run.end);
                self.add(start, out.start.min(run.end).saturating_sub(start));
                start = if out.start < run.end {
                    out.end
                } else {
                    run.end
                };
            }
        }
        Ok(())
    }
}
/// The parts of the volume that go into an image, in order.
fn chosen(
    disk: &Disk,
    f: &mut File,
    copy: Option<usize>,
    data: bool,
) -> Result<(Vec<Piece>, bool)> {
    let size = disk.size;
    let mut chosen = Chosen {
        disk,
        source: Source {
            f,
            size,
            failed: false,
        },
        data,
        runs: Vec::new(),
        idle: Vec::new(),
        seen: BTreeSet::new(),
    };
    // The first superblock and its descriptors, and the copy that was asked for.
    chosen.add(disk.start(0), 1);
    for g in (0..disk.count).step_by(size / disk.desc) {
        chosen.add(disk.descriptor_offset(g) / size, 1);
    }
    if let Some(copy) = copy {
        let copies = disk.copies(copy.saturating_sub(disk.first) / disk.per);
        chosen.add(copy, 1);
        let (first, count) = copies.descriptors.unwrap_or_default();
        chosen.add(first, count);
    }
    if let Some(at) = disk.protected() {
        chosen.add(at, 1);
    }
    for g in 0..disk.count {
        chosen.group(g)?;
    }
    if data {
        chosen.in_use()?;
    }
    let mut runs = std::mem::take(&mut chosen.runs);
    runs.sort_unstable_by_key(|run| run.start);
    let mut pieces: Vec<Piece> = Vec::new();
    let mut missing = 0;
    for run in runs {
        let last = run.end.min(disk.held.max(run.start));
        missing += run.end - last;
        if last == run.start {
            continue;
        }
        let (at, end) = (run.start * size, last * size);
        match pieces.last_mut() {
            Some(last) if at <= last.at + last.len => last.len = last.len.max(end - last.at),
            _ => pieces.push(Piece {
                at,
                from: Some(at),
                len: end - at,
            }),
        }
    }
    if missing > 0 {
        writeln!(
            bu_sys::messages(),
            "e2image: {missing} blocks lie past the end of the source"
        )?;
    }
    Ok((pieces, chosen.source.failed || missing > 0))
}

/// The packed form: a header, the superblock, the descriptors, the tables of inodes,
/// and the bitmaps, without the gaps between them. Who made it, and where, stays blank.
fn pack(d: &Disk, f: &mut File, path: &OsStr, dest: &OsStr) -> Result<()> {
    let mut header = vec![0; d.size];
    put32(&mut header, 0, 0x7f2b_b710);
    store(&mut header[4..20], b"Ext2 Image 1.0");
    store(&mut header[124..188], path.as_bytes());
    header[188..204].copy_from_slice(&d.sb[104..120]);
    put32(&mut header, 204, d.size);
    put32(&mut header, 248, now()?);
    let bits = d.per / d.ratio;
    let round = |bytes: usize| bytes.next_multiple_of(d.size);
    let tables = 2 * d.size + round(d.count * d.desc);
    let blocks = tables + d.count * d.table * d.size;
    let inodes = blocks + round((bits * d.count).div_ceil(8));
    let end = inodes + round((d.ipg * d.count).div_ceil(8));
    if inodes > u32::MAX as usize || !d.ipg.is_multiple_of(8) {
        return Err(refused(
            "e2image: the volume is too large for a packed image; use -r or -Q\n",
        ));
    }
    for (i, v) in [d.size, tables, inodes, blocks].into_iter().enumerate() {
        put32(&mut header, 284 + i * 4, v)
    }
    let mut table = Vec::new();
    for g in 0..d.count {
        table.extend(read(f, d.descriptor_offset(g), d.desc)?);
    }
    let mut parts = Vec::new();
    for g in 0..d.count {
        let group = d.described(g, &table[g * d.desc..][..d.desc]);
        let bytes = [bits / 8, d.ipg / 8];
        for (place, count) in [
            (group.table, d.table),
            (group.block_map, 1),
            (group.inode_map, 1),
        ] {
            if !d.places(g, place, count) || place + count > d.held {
                return Err(refused(format!(
                    "e2image: group {g} is damaged; use -r or -Q\n"
                )));
            }
        }
        parts.push((tables + g * d.table * d.size, group.table, d.table * d.size));
        parts.push((blocks + g * bytes[0], group.block_map, bytes[0]));
        parts.push((inodes + g * bytes[1], group.inode_map, bytes[1]));
    }
    let mut to = opened(f, dest)?;
    let beside = Beside::over(dest, &to);
    let mut chunks = parts.iter().flat_map(|&(at, block, len)| {
        let from = block * d.size;
        let firsts = (0..len).step_by(CHUNK);
        firsts.map(move |first| (at + first, from + first, CHUNK.min(len - first)))
    });
    let (mut ready, mut older) = (Vec::new(), None);
    match beside {
        Ok(Some((beside, new))) => (to, older) = (new, Some(beside)),
        Ok(None) => {}
        // The older image has to be written over, and a disk that fails must not cost it.
        Err(_) => {
            for (at, from, len) in chunks.by_ref() {
                ready.push((at, read(f, from, len)?));
            }
        }
    }
    to.set_len(0)?;
    to.set_len(end as u64)?;
    write(&mut to, d.size, &d.sb)?;
    write(&mut to, 2 * d.size, &table)?;
    let mut put = |at: usize, data: Vec<u8>| match data.iter().any(|&b| b != 0) {
        true => write(&mut to, at, &data),
        false => Ok(()),
    };
    for (at, data) in ready {
        put(at, data)?;
    }
    for (at, from, len) in chunks {
        put(at, read(f, from, len)?)?;
    }
    // Until it has its header, it is no image.
    write(&mut to, 0, &header)?;
    to.sync_all()?;
    older.map_or(Ok(()), |older| older.end(true))
}

/// Give a new file the access control list of an older one, or take away what it got
/// from its folder. Such a list can shut out a group that the mode lets in.
fn keep_list(old: &File, name: &Path, new: &File) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let _ = old;
        bu_sys::acl::Held::from(new.try_clone()?).copy_extended(Some(name))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = name;
        let unsupported = |e: &Error| e.kind() == io::ErrorKind::Unsupported;
        match bu_sys::acl::get_open(old, false) {
            Ok(Some(list)) => bu_sys::acl::set_open(new, false, &list),
            Ok(None) => bu_sys::acl::remove_open(new, false),
            Err(e) if unsupported(&e) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// A new image next to an older one, whose place it gets when it is whole. The older
/// one can be all that is left of a volume whose disk fails.
struct Beside {
    guard: bu_sys::ScratchFile,
    /// The older one, not a link to it. Other hard links keep it.
    name: PathBuf,
}
impl Beside {
    /// Nothing, if there is nothing to lose.
    fn over(path: &OsStr, old: &File) -> Result<Option<(Self, File)>> {
        let meta = old.metadata()?;
        if !meta.is_file() || meta.len() == 0 {
            return Ok(None);
        }
        let name = fs::canonicalize(path)?;
        let mut names = (1..).map(|i| {
            let mut new = name.clone().into_os_string();
            new.push(format!(".new-{i}"));
            bu_sys::ScratchFile::create(new.into())
        });
        let taken = |made: &Result<_>| {
            let e = made.as_ref().err();
            e.is_some_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
        };
        let made = names.find(|made| !taken(made));
        let (guard, to) = made.ok_or_else(bad)??;
        let now = to.metadata()?;
        if (meta.uid(), meta.gid()) != (now.uid(), now.gid()) {
            fchown(&to, Some(meta.uid()), Some(meta.gid()))?;
        }
        keep_list(old, &name, &to)?;
        to.set_permissions(meta.permissions())?;
        Ok(Some((Self { guard, name }, to)))
    }
    /// All was written that could be. One that lacks blocks replaces nothing.
    fn end(self, whole: bool) -> Result<()> {
        let new = self.guard.path().as_os_str().as_bytes();
        let why = if whole {
            match fs::rename(self.guard.path(), &self.name) {
                Ok(()) => return self.guard.keep(),
                Err(e) => reason(&e),
            }
        } else {
            "Blocks are missing".into()
        };
        let (new, old) = (spelled(new), spelled(self.name.as_os_str().as_bytes()));
        self.guard.keep()?;
        Err(refused(format!(
            "e2image: {why}: {old} stays as it was, and the new image is {new}\n"
        )))
    }
}

/// Where an image goes.
enum Target {
    Stream(usize),
    File(File),
    Packed(qcow::Writer),
}
/// What is done with the blocks, and what was done.
struct Copy<'a> {
    size: usize,
    to: Target,
    /// Zeros are there already.
    fresh: bool,
    compare: bool,
    dry: bool,
    out: &'a mut dyn Write,
    same: usize,
}
impl Copy<'_> {
    fn blocks(&mut self, at: usize, blocks: &[Option<Vec<u8>>]) -> Result<()> {
        let size = self.size;
        let old = match &mut self.to {
            Target::File(to) if self.compare => read(to, at, blocks.len() * size).ok(),
            _ => None,
        };
        let mut ready = Vec::new();
        for (i, block) in blocks.iter().enumerate() {
            let same = |block: &Vec<u8>| match &old {
                Some(old) => old[i * size..][..size] == **block,
                None => self.fresh && block.iter().all(|&b| b == 0),
            };
            let block = block.as_ref().filter(|block| !same(block));
            self.same += usize::from(old.is_some() && block.is_none());
            match block {
                Some(_) if self.dry => writeln!(self.out, "Writing block {}", at / size + i)?,
                Some(block) => {
                    ready.extend_from_slice(block);
                    continue;
                }
                None => {}
            }
            self.write(at + i * size - ready.len(), &ready)?;
            ready.clear();
        }
        self.write(at + blocks.len() * size - ready.len(), &ready)
    }
    fn write(&mut self, at: usize, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        match &mut self.to {
            Target::Stream(sent) => {
                fill(sent, at)?;
                *sent += data.len();
                bu_sys::DataOutput.write_all(data)
            }
            Target::File(to) => write(to, at, data),
            Target::Packed(to) => to.put(at, data),
        }
    }
}
/// Send zeros up to a place.
fn fill(sent: &mut usize, to: usize) -> Result<()> {
    let zeros = vec![0; CHUNK.min(to - *sent)];
    while *sent < to {
        let n = zeros.len().min(to - *sent);
        bu_sys::DataOutput.write_all(&zeros[..n])?;
        *sent += n;
    }
    Ok(())
}

/// The file or the device for the image, which is not the source.
fn opened(source: &File, path: &OsStr) -> Result<File> {
    let new = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path);
    let to = match new {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            bu_probe::image(Path::new(path), true)?
        }
        other => other?,
    };
    if alias::is_shared(source, &to)? {
        return Err(Error::other("input and output are the same file"));
    }
    Ok(to)
}
/// The same with the length of the volume, and empty if all of it changes.
fn target(
    source: &File,
    path: &OsStr,
    size: usize,
    change: bool,
) -> Result<(File, bool, Option<Beside>)> {
    let mut to = opened(source, path)?;
    let mut older = None;
    if change {
        match Beside::over(path, &to) {
            Ok(None) => {}
            Ok(Some((beside, new))) => (to, older) = (new, Some(beside)),
            Err(e) => {
                return Err(Error::other(format!(
                    "no new file can be made beside {} ({}), which would be lost if the \
                     source fails: empty it, or give another name",
                    spelled(path.as_bytes()),
                    reason(&e)
                )))
            }
        }
    }
    let meta = to.metadata()?;
    let device = !meta.is_file();
    if device {
        if (bu_probe::size(&to)? as usize) < size {
            return Err(Error::other("the device is smaller than the volume"));
        }
    } else if change {
        to.set_len(0)?;
        to.set_len(size as u64)?;
    } else if (meta.len() as usize) < size {
        to.set_len(size as u64)?;
    }
    Ok((to, device, older))
}

/// How far the copy is, once a second where that was asked for.
struct Progress {
    total: usize,
    began: Instant,
    told: u64,
}
impl Progress {
    fn say(&mut self, done: usize) -> Result<()> {
        let seconds = self.began.elapsed().as_secs();
        if done == 0 || seconds > self.told {
            self.told = seconds;
            let (total, turn) = (self.total, if done == 0 { "" } else { "\r" });
            let percent = done * 100 / total.max(1);
            let text = format!("{turn}Copying {done} / {total} blocks ({percent}%)");
            bu_sys::messages().write_all(text.as_bytes())?;
        }
        Ok(())
    }
    fn end(&self, size: usize) -> Result<()> {
        let (total, spent) = (self.total, self.began.elapsed().as_secs());
        let (h, m, s) = (spent / 3600, spent / 60 % 60, spent % 60);
        let mut text = format!("\rCopied {total} / {total} blocks (100%) in {h:02}:{m:02}:{s:02} ");
        if spent > 0 {
            let speed = (total * size) as f64 / (1 << 20) as f64 / spent as f64;
            text += &format!("at {speed:.2} MB/s");
        }
        writeln!(bu_sys::messages(), "{text}       ")
    }
}

/// Whether the volume can change while it is read.
fn is_changing(path: &OsStr) -> bool {
    let Some((name, _)) = bu_probe::mount_point(Path::new(path)) else {
        return false;
    };
    let rows = bu_mount::mounts().unwrap_or_default();
    let mut rows = rows.iter().filter(|row| row.target == name);
    rows.any(|row| bu_mount::options_match(b"rw", row.options.as_bytes()))
}

pub(super) fn run(args: &[OsString], out: &mut impl Write) -> Result<()> {
    if args.first().is_some_and(|a| a == "--help") {
        return out.write_all(USAGE.as_bytes());
    }
    writeln!(bu_sys::messages(), "e2image {VERSION}")?;
    let specs = [
        ("r", Arg::Flag),
        ("Q", Arg::Flag),
        ("a", Arg::Flag),
        ("f", Arg::Flag),
        ("c", Arg::Flag),
        ("n", Arg::Flag),
        ("p", Arg::Flag),
        ("b", Arg::Required),
        ("B", Arg::Required),
        ("I", Arg::Flag),
        ("s", Arg::Flag),
        ("o", Arg::Required),
        ("O", Arg::Required),
    ];
    let specs = specs.map(|(name, arg)| Spec::new(name, name.chars().next(), arg));
    let p = bu_opt::getopt_native(&specs, args)
        .map_err(|e| refused(format!("e2image: {}\n{USAGE}", spelled(e.as_bytes()))))?;
    let lacks = |o: &&bu_opt::OptionValue<'_>| matches!(o.name, "I" | "s" | "o" | "O");
    if let Some(o) = p.options.iter().find(lacks) {
        return Err(Error::other(format!("option -{} is not supported", o.name)));
    }
    let [path, dest] = p.operands[..] else {
        return Err(refused(USAGE));
    };
    let (raw, packed) = (flag(&p, "r"), flag(&p, "Q"));
    if raw && packed {
        return Err(refused(USAGE));
    }
    for name in ["a", "b"] {
        if !raw && !packed && (flag(&p, name) || value(&p, name).is_some()) {
            return Err(refused(format!(
                "e2image: -{name} option can only be used with raw or QCOW2 images.\n"
            )));
        }
    }
    for name in ["p", "c", "n"] {
        if !raw && flag(&p, name) {
            return Err(refused(format!(
                "The -{name} option only supported in raw mode\n"
            )));
        }
    }
    let streams = dest == "-";
    if streams && flag(&p, "c") {
        return Err(refused(
            "The -c option not supported when writing to stdout\n",
        ));
    }
    let device = std::fs::metadata(dest).is_ok_and(|m| m.file_type().is_block_device());
    if !raw && (streams || device) {
        let kind = if packed { "QCOW2" } else { "packed" };
        let to = if streams { "the stdout!" } else { "a device" };
        return Err(refused(format!(
            "e2image: {kind} image can not be written to {to}\n"
        )));
    }
    let choice = Choice {
        superblock: value(&p, "b").map(number).transpose()?,
        size: value(&p, "B").map(number).transpose()?,
    };
    if (raw || packed) && !flag(&p, "f") && is_changing(path) {
        return Err(refused(IN_USE));
    }
    let mut f = File::open(path).map_err(|e| open_failure("e2image", (path, None), e, out))?;
    let (dry, compare, shown) = (flag(&p, "n"), flag(&p, "c"), flag(&p, "p"));
    let told = |on: bool| {
        if on {
            writeln!(bu_sys::messages(), "Scanning inodes...")?;
        }
        Ok::<(), Error>(())
    };
    // An image in the QCOW2 format is made a raw one again.
    let used = device || compare && std::fs::metadata(dest).is_ok();
    let (size, len, pieces, mut failed) = if raw && qcow::is_one(&mut f)? {
        if choice.superblock.is_some() || choice.size.is_some() {
            return Err(refused("e2image: a QCOW2 image takes no -b or -B\n"));
        }
        let image = qcow::read_map(&mut f)?;
        if used && !image.complete {
            // What DEST has there would pass for what the image has.
            return Err(refused(
                "e2image: this QCOW2 image can lack blocks, for which DEST would keep what it \
                 has: see NOTES in e2image(8)\n",
            ));
        }
        (image.cluster, image.size, image.pieces, false)
    } else {
        let disk = choice
            .open(&mut f, How::default())
            .map_err(|e| open_failure("e2image", (path, Some(&mut f)), e, out))?;
        if !raw && !packed {
            return pack(&disk, &mut f, path, dest)
                .map_err(|e| open_failure("e2image", (dest, None), e, &mut io::sink()));
        }
        told(shown)?;
        let copy = choice.superblock.filter(|_| disk.given.is_some());
        let (pieces, failed) = chosen(&disk, &mut f, copy, flag(&p, "a"))?;
        (disk.size, disk.blocks * disk.size, pieces, failed)
    };
    let (to, device, older) = if streams {
        (Target::Stream(0), false, None)
    } else {
        let opened = target(&f, dest, if packed { 0 } else { len }, !dry && !compare);
        let (to, device, older) =
            opened.map_err(|e| open_failure("e2image", (dest, None), e, &mut io::sink()))?;
        if packed {
            let to = qcow::Writer::new(to, size, len)?;
            (Target::Packed(to), false, older)
        } else {
            (Target::File(to), device, older)
        }
    };
    let mut progress = shown.then(|| Progress {
        total: pieces.iter().map(|piece| piece.len.div_ceil(size)).sum(),
        began: Instant::now(),
        told: 0,
    });
    let mut copy = Copy {
        size,
        to,
        fresh: !device && !compare && !packed,
        compare,
        dry,
        out,
        same: 0,
    };
    let mut source = Source {
        f: &mut f,
        size,
        failed: false,
    };
    let mut done = 0;
    if let Some(progress) = &mut progress {
        progress.say(0)?;
    }
    // A cluster can be larger than what is read at once.
    let chunk = CHUNK.max(size);
    for piece in &pieces {
        for first in (0..piece.len).step_by(chunk) {
            let part = Piece {
                at: piece.at + first,
                from: piece.from.map(|from| from + first),
                len: chunk.min(piece.len - first),
            };
            copy.blocks(part.at, &source.blocks(part.at, &part)?)?;
            done += part.len / size;
            if let Some(progress) = &mut progress {
                progress.say(done)?;
            }
        }
    }
    failed |= source.failed;
    let (to, same) = (copy.to, copy.same);
    match to {
        Target::Stream(_) if dry => {}
        Target::Stream(mut sent) => fill(&mut sent, len)?,
        Target::File(to) => to.sync_all()?,
        Target::Packed(to) => to.finish(!failed)?,
    }
    if let Some(progress) = &progress {
        progress.end(size)?;
    }
    if compare {
        writeln!(out, "{same} blocks already contained the data to be copied")?;
    }
    if let Some(older) = older {
        older.end(!failed)?;
    }
    if failed {
        // Each block that is missing was told.
        return Err(refused(""));
    }
    Ok(())
}
