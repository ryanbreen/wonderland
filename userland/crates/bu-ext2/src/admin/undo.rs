//! Undo files in the E2UNDO02 format: what blocks held before a tool wrote over them.
//! The format is as the files of Debian 13's tools have it, which e2undo reads as well.
//! A header names the size of the records' blocks and that of the volume's, and a copy
//! of the superblock follows. Then come blocks of keys, each before the data that it
//! is about.
use super::layout::{superblock_sum, METADATA_SUMS};
use super::repair::flag;
use super::*;
use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::ops::Range;
use std::os::unix::fs::OpenOptionsExt;

const MAGIC: &[u8] = b"E2UNDO02";
const KEY_MAGIC: usize = 0xcade_cade;
/// The feature that the header has when the volume does not start with the disk.
const OFFSET: usize = 1;
/// How much is read at once.
const CHUNK: usize = 1 << 20;
/// The most blocks that one key is about. Debian's e2undo refuses more.
const MOST: usize = 512;

fn crc(data: &[u8]) -> usize {
    crate::crc::crc32c(u32::MAX, data) as usize
}
fn wide(b: &[u8], i: usize) -> usize {
    long(b, i) | (long(b, i + 4) << 32)
}
fn invert(sb: &mut [u8]) {
    sb[56] ^= 255;
    sb[57] ^= 255;
}

/// A superblock with a mark that has the next check look at everything. What is no
/// superblock, or a damaged one, does not get to look like a good one.
fn marked(mut sb: Vec<u8>) -> Vec<u8> {
    if word(&sb, 56) != 0xef53 {
        return sb;
    }
    let sums = long(&sb, 100) & METADATA_SUMS != 0 && superblock_sum(&sb) == long(&sb, 1020);
    let state = word(&sb, 58) & !1 | 2;
    put(&mut sb, 58, state);
    if sums {
        let sum = superblock_sum(&sb);
        put32(&mut sb, 1020, sum);
    }
    sb
}

/// The file for a log that has no name of its own is in a folder that the environment
/// names, or else the settings.
fn place(tool: &str, log: &OsStr, disk: &OsStr, folder: Option<&OsStr>) -> OsString {
    if !log.is_empty() {
        return log.into();
    }
    let named = env::var_os("E2FSPROGS_UNDO_DIR").filter(|folder| !folder.is_empty());
    let folder = named.or_else(|| folder.map(Into::into));
    let folder = folder.unwrap_or_else(|| "/var/lib/e2fsprogs".into());
    let mut name = OsString::from(format!("{tool}-"));
    name.push(Path::new(disk).file_name().unwrap_or(disk));
    name.push(".e2undo");
    PathBuf::from(folder).join(name).into()
}
/// The command that brings the blocks in a log back to a disk.
fn command(log: &OsStr, disk: &OsStr) -> Vec<u8> {
    // A name must not pass for an option.
    let dashed = [log, disk].iter().any(|w| w.as_bytes().starts_with(b"-"));
    let end: &[u8] = if dashed { b"-- " } else { b"" };
    let words = [b"    e2undo ", end, &quoted(log), b" ", &quoted(disk)];
    words.concat()
}
/// A word as a shell takes it.
fn quoted(word: &OsStr) -> Vec<u8> {
    let word = word.as_bytes();
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b"%+,-./:=@_".contains(b) || *b >= 128;
    if !word.is_empty() && word.iter().all(plain) {
        return word.to_vec();
    }
    let parts: Vec<_> = word.split(|&b| b == b'\'').collect();
    [b"'", &parts.join(&b"'\\''"[..])[..], b"'"].concat()
}

/// An undo file that is being written.
pub struct Undo {
    to: File,
    /// The byte of the disk that the volume starts at.
    start: usize,
    size: usize,
    kept: BTreeSet<usize>,
    /// The keys that have a block to themselves, where that lies, and how many keys
    /// there are in all.
    keys: Vec<u8>,
    at: usize,
    count: usize,
    /// How many of them the file has for certain. A disk can get full before all of
    /// them are written, and what they are about is not written over then.
    sure: usize,
    /// The next free block.
    next: usize,
}
impl Undo {
    /// Begin a file for what a tool overwrites, and tell how to use it. Without a name it
    /// gets the one of the tool and the disk, in the folder that the environment names.
    pub fn begin(tool: &str, log: &OsStr, disk: &OsStr, out: &mut impl Write) -> Result<Self> {
        Self::open(&place(tool, log, disk, None), disk, out)
    }
    fn open(log: &OsStr, disk: &OsStr, out: &mut impl Write) -> Result<Self> {
        let undo = Self::new(log)
            .map_err(|e| during(&e, &format!("opening {}", spelled(log.as_bytes()))))?;
        out.write_all(b"Overwriting existing filesystem; this can be undone using the command:\n")?;
        out.write_all(&command(log, disk))?;
        out.write_all(b"\n\n")?;
        Ok(undo)
    }
    /// The same for what a new filesystem overwrites, from a byte of the disk on. A file
    /// without a name of its own replaces that of an earlier one there.
    pub fn begin_new(
        log: &OsStr,
        folder: Option<&OsStr>,
        (disk, start): (&OsStr, usize),
        out: &mut impl Write,
    ) -> Result<Self> {
        let path = place("mke2fs", log, disk, folder);
        if log.is_empty() {
            match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    let what = format!("removing {}", spelled(path.as_bytes()));
                    return Err(during(&e, &what));
                }
                _ => {}
            }
        }
        let undo = Self::open(&path, disk, out)?;
        Ok(Self { start, ..undo })
    }
    fn new(path: &OsStr) -> Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        Ok(Self {
            to: options.open(path)?,
            start: 0,
            size: 0,
            kept: BTreeSet::new(),
            keys: Vec::new(),
            at: 2,
            count: 0,
            sure: 0,
            next: 2,
        })
    }
    /// Keep what blocks hold, before they are written. Then all that was kept so far is
    /// on the disk, and can be brought back also if the tool does not come to its end.
    pub fn keep(
        &mut self,
        f: &mut File,
        size: usize,
        runs: impl IntoIterator<Item = Range<usize>>,
    ) -> Result<()> {
        self.size = size;
        let held = (bu_probe::size(f)? as usize).saturating_sub(self.start) / size;
        for run in runs {
            let (mut at, end) = (run.start, run.end.min(held));
            while at < end {
                let most = end.min(at + MOST.min(CHUNK / size));
                let len = (at..most).take_while(|n| !self.kept.contains(n)).count();
                if len > 0 {
                    self.add(at, &read(f, self.start + at * size, len * size)?)?;
                }
                at += len.max(1);
            }
        }
        if self.count > self.sure {
            self.write_keys()?;
            self.to.sync_data()?;
            self.sure = self.count;
            self.head(f, false)?;
        }
        Ok(())
    }
    fn add(&mut self, at: usize, data: &[u8]) -> Result<()> {
        if self.keys.len() == self.size {
            self.write_keys()?;
            self.keys.clear();
        }
        if self.keys.is_empty() {
            self.keys.resize(16, 0);
            put32(&mut self.keys, 0, KEY_MAGIC);
            self.at = self.next;
            self.next += 1;
        }
        write(&mut self.to, self.next * self.size, data)?;
        let mut key = [0; 16];
        put32(&mut key, 0, at);
        put32(&mut key, 4, at >> 32);
        put32(&mut key, 8, crc(data));
        put32(&mut key, 12, data.len());
        self.keys.extend(key);
        let len = data.len() / self.size;
        self.next += len;
        self.count += 1;
        self.kept.extend(at..at + len);
        Ok(())
    }
    fn write_keys(&mut self) -> Result<()> {
        let mut keys = self.keys.clone();
        keys.resize(self.size, 0);
        put32(&mut keys, 4, 0);
        let checksum = crc(&keys);
        put32(&mut keys, 4, checksum);
        write(&mut self.to, self.at * self.size, &keys)
    }
    /// Write the header, and the superblock that the volume has now.
    fn head(&mut self, f: &mut File, whole: bool) -> Result<()> {
        let size = self.size;
        let mut sb = read(f, self.start + 1024, 1024)?;
        let mut head = vec![0; size];
        head[..8].copy_from_slice(MAGIC);
        for (at, value) in [
            (8, self.sure),
            (16, 1),
            (24, 2),
            (32, size),
            (36, size),
            (40, crc(&sb)),
            (44, usize::from(whole)),
            (48, usize::from(self.start > 0) * OFFSET),
            (64, self.start),
            (68, self.start >> 32),
        ] {
            put32(&mut head, at, value)
        }
        let checksum = crc(&head[..508]);
        put32(&mut head, 508, checksum);
        invert(&mut sb);
        write(&mut self.to, size, &sb)?;
        write(&mut self.to, 0, &head)?;
        self.to.sync_all()
    }
    /// All was written that is going to be.
    pub fn finish(mut self, f: &mut File) -> Result<()> {
        self.size = self.size.max(1024);
        self.head(f, true)
    }
}

pub(super) fn replay(p: &Parsed<'_>, out: &mut impl Write) -> Result<()> {
    let [log, path] = p.operands.as_slice() else {
        return Err(Error::other("expected undo log and image"));
    };
    let mut log = File::open(log)?;
    let show = flag(p, "h");
    let mut image = bu_probe::image(Path::new(path), !flag(p, "n") && !show)?;
    let head = read(&mut log, 0, 512)?;
    // The blocks of the file can be larger than those that the keys count.
    let (size, unit) = (long(&head, 32), long(&head, 36));
    let sound = |size: usize| size.is_power_of_two() && (1024..=65536).contains(&size);
    if &head[..8] != MAGIC
        || crc(&head[..508]) != long(&head, 508)
        || !sound(size)
        || !sound(unit)
        || wide(&head, 16) != 1
        || wide(&head, 24) != 2
        || long(&head, 44) > 1
        || long(&head, 48) & !OFFSET != 0
        || head[52..60] != [0; 8]
    {
        return Err(bad());
    }
    let within = (long(&head, 48) & OFFSET != 0).then(|| wide(&head, 64));
    if show {
        writeln!(
            out,
            "nr keys:\t{}\nsuper block:\t{}\nkey block:\t{}\nblock size:\t{size}\nfs block size:\t{unit}",
            wide(&head, 8),
            wide(&head, 16),
            wide(&head, 24),
        )?;
        writeln!(
            out,
            "super crc:\t{:#x}\nstate:\t\t{:#x}\ncompat:\t\t{:#x}\nincompat:\t0x0\nrocompat:\t0x0",
            long(&head, 40),
            long(&head, 44),
            long(&head, 48),
        )?;
        if let Some(start) = within {
            writeln!(out, "fs offset:\t{start}")?;
        }
        writeln!(out, "header crc:\t{:#x}", long(&head, 508))?;
        // The original ends like this as well.
        return Err(reported(Vec::new(), 1));
    }
    let offset = match value(p, "o") {
        Some(text) => number(text)?,
        None => within.unwrap_or(0),
    };
    let whole = long(&head, 44) == 1;
    let mut expected = read(&mut log, size, 1024)?;
    invert(&mut expected);
    let known = crc(&expected) == long(&head, 40);
    let limit = (bu_probe::size(&image)? as usize)
        .checked_sub(offset)
        .ok_or_else(bad)?;
    if limit < 2048 {
        return Err(bad());
    }
    // It can be damaged, as it was before a repair that is to come back.
    let now = read(&mut image, offset + 1024, 1024)?;
    // A replay that was cut short left its mark, which goes when this one ends.
    let half = known && now == marked(expected.clone());
    let fits = known && now == expected || half;
    if !flag(p, "f") {
        if !known {
            return Err(bad());
        }
        if !fits {
            return Err(Error::other("filesystem does not match the undo log"));
        }
    }
    // All of it is read before anything is written.
    let mut records = BTreeMap::new();
    let mut pos = 2;
    let mut left = wide(&head, 8);
    while left > 0 {
        let mut keys = read(&mut log, pos * size, size)?;
        pos += 1;
        let checksum = long(&keys, 4);
        put32(&mut keys, 4, 0);
        if crc(&keys) != checksum || long(&keys, 0) != KEY_MAGIC {
            return Err(bad());
        }
        for key in keys[16..].chunks_exact(16).take(left) {
            let (block, len) = (wide(key, 0), long(key, 12));
            if block >= limit / unit || len == 0 || len % unit != 0 || len > limit - block * unit {
                return Err(bad());
            }
            let mut sum = u32::MAX;
            for at in (0..len).step_by(CHUNK) {
                let data = read(&mut log, pos * size + at, CHUNK.min(len - at))?;
                sum = crate::crc::crc32c(sum, &data);
            }
            if sum as usize != long(key, 8) || records.insert(block, (pos, len)).is_some() {
                return Err(bad());
            }
            pos += len.div_ceil(size);
            left -= 1;
        }
    }
    let mut end = 0;
    for (&block, &(from, len)) in &records {
        if block < end {
            return Err(bad());
        }
        end = block + len / unit;
        if flag(p, "v") {
            writeln!(out, "Replayed block of size {len} from {from} to {block}")?;
        }
    }
    if !whole {
        writeln!(bu_sys::messages(), "Incomplete undo record; run e2fsck.")?;
    }
    if flag(p, "n") {
        return Ok(());
    }
    let mut again = match value(p, "z") {
        Some(to) => Some(Undo::new(&place("e2undo", to, path, None))?),
        None => None,
    };
    if let Some(again) = &mut again {
        again.start = offset;
        let runs = records.iter();
        let runs = runs.map(|(&block, &(_, len))| block..block + len / unit);
        // The superblock gets a mark, whether the log is about it or not.
        let first = 1024 / unit;
        again.keep(&mut image, unit, runs.chain([first..first + 1]))?;
    }
    let from = Kept {
        log,
        size,
        unit,
        records,
        sound: whole && fits,
    };
    from.restore(&mut image, offset, if half { expected } else { now })?;
    again.map_or(Ok(()), |again| again.finish(&mut image))
}

/// What a log brings back, once all of it was read.
struct Kept {
    log: File,
    /// The size of its blocks, and of those that it counts.
    size: usize,
    unit: usize,
    /// Where blocks go, with their place in the log and their length in bytes.
    records: BTreeMap<usize, (usize, usize)>,
    /// Whether the volume is the one that the tool left, after it did all it wanted.
    sound: bool,
}
impl Kept {
    /// Write it to a volume, whose superblock has a mark until all the rest is there, so
    /// that a check looks at everything if this is cut short. `last` is the superblock
    /// for a log that has none.
    fn restore(mut self, image: &mut File, offset: usize, mut last: Vec<u8>) -> Result<()> {
        write(image, offset + 1024, &marked(last.clone()))?;
        image.sync_all()?;
        let unit = self.unit;
        let mut place = 1024;
        for (block, (from, len)) in self.records {
            for at in (0..len).step_by(CHUNK) {
                let data = read(&mut self.log, from * self.size + at, CHUNK.min(len - at))?;
                let start = block * unit + at;
                if !(start..start + data.len()).contains(&1024) {
                    write(image, offset + start, &data)?;
                    continue;
                }
                // The block with the superblock waits.
                let own = (1024 - start) / unit * unit;
                write(image, offset + start, &data[..own])?;
                write(image, offset + start + own + unit, &data[own + unit..])?;
                (place, last) = (start + own, data[own..own + unit].to_vec());
            }
        }
        image.sync_all()?;
        if !self.sound {
            // What was written since, or was never written, does not go with what is
            // here now, and the next check looks at all.
            let sb = 1024 - place..2048 - place;
            let changed = marked(last[sb.clone()].to_vec());
            last[sb].copy_from_slice(&changed);
        }
        write(image, offset + place, &last)?;
        image.sync_all()
    }
}

#[test]
fn a_shell_takes_the_command_as_it_was_meant() {
    let shown = |log: &str, disk: &str| {
        let line = command(OsStr::new(log), OsStr::new(disk));
        String::from_utf8(line).unwrap().trim_start().to_owned()
    };
    let plain = shown("/tmp/undo-1.e2undo", "disk");
    assert_eq!(plain, "e2undo /tmp/undo-1.e2undo disk");
    let odd = shown("it's;", "my disk");
    assert_eq!(odd, r"e2undo 'it'\''s;' 'my disk'");
    assert_eq!(shown("-log", "disk"), "e2undo -- -log disk");
}

#[test]
fn an_undo_file_brings_back_what_was_there() {
    use super::check::tests::volume;
    let (mut f, node, _) = volume("undone");
    let top = env::temp_dir().join(format!("bu-ext2-undone-{}", std::process::id()));
    fs::create_dir(&top).unwrap();
    let [log, again, disk] = ["log", "again", "disk"].map(|name| top.join(name));
    // The file loses its data blocks, and the check gives them back to nobody.
    write(&mut f, node + 40, &999_999u32.to_le_bytes()).unwrap();
    let before = read(&mut f, 0, 4 << 20).unwrap();
    let repair = |f: &mut File, end: bool| {
        let mut undo = Undo::new(log.as_os_str()).unwrap();
        let request = Request {
            force: true,
            log: Some(&mut undo),
            ..Request::new(Mode::Yes, 1_700_000_000)
        };
        assert!(check(f, request, |_, _| Ok(true)).unwrap().repaired);
        if end {
            undo.finish(f).unwrap();
        }
        let after = read(f, 0, 4 << 20).unwrap();
        fs::write(&disk, &after).unwrap();
        after
    };
    let undo = |options: &str, from: &Path| {
        let mut args: Vec<OsString> = options.split(' ').map(Into::into).collect();
        args.retain(|arg| !arg.is_empty());
        if options.ends_with('z') {
            args.push(again.clone().into());
        }
        args.extend([from.into(), disk.clone().into()]);
        repair::run("e2undo", "", &args, &mut io::sink()).map(|()| fs::read(&disk).unwrap())
    };
    let after = repair(&mut f, true);
    assert!(after != before);
    assert!(undo("-z", &log).unwrap() == before);
    assert!(undo("", &again).unwrap() == after);
    // One that was cut short does not match, and what it brings back is checked again.
    for name in [&log, &again] {
        fs::remove_file(name).unwrap();
    }
    write(&mut f, 0, &before).unwrap();
    repair(&mut f, false);
    assert!(undo("", &log).is_err());
    let mut found = undo("-f -z", &log).unwrap();
    assert_eq!(word(&found, 1024 + 58) & 3, 2);
    found[1024..2048].copy_from_slice(&before[1024..2048]);
    assert!(found == before);
    assert!(undo("", &again).unwrap() == after);
    fs::remove_dir_all(top).unwrap();
}

/// A log of a volume with a superblock and other blocks that were written over.
#[cfg(test)]
fn written_over(name: &str) -> (File, Vec<u8>, PathBuf) {
    let (mut f, _, _) = super::check::tests::volume(name);
    let before = read(&mut f, 0, 4 << 20).unwrap();
    let log = env::temp_dir().join(format!("bu-ext2-{name}-{}", std::process::id()));
    let mut undo = Undo::new(log.as_os_str()).unwrap();
    undo.keep(&mut f, 1024, [1..2, 3000..3002]).unwrap();
    write(&mut f, 1024 + 120, b"new").unwrap();
    write(&mut f, 3000 << 10, &[b'n'; 2048]).unwrap();
    // The disk with the log is full now, so that nothing else is written over.
    let to = std::mem::replace(&mut undo.to, File::open(&log).unwrap());
    assert!(undo.keep(&mut f, 1024, [3500..3501, 3600..3601]).is_err());
    undo.to = to;
    undo.finish(&mut f).unwrap();
    (f, before, log)
}
#[test]
fn a_log_on_a_full_disk_keeps_what_it_has() {
    let (mut f, before, log) = written_over("full");
    let disk = log.with_extension("disk");
    fs::write(&disk, read(&mut f, 0, 4 << 20).unwrap()).unwrap();
    let args = [log.clone().into(), disk.clone().into()];
    let done = repair::run("e2undo", "", &args, &mut io::sink());
    let after = fs::read(&disk).unwrap();
    for name in [log, disk] {
        fs::remove_file(name).unwrap();
    }
    done.unwrap();
    assert!(after == before);
}
#[test]
fn a_volume_that_is_half_restored_is_checked() {
    let (mut f, before, log) = written_over("half");
    let now = read(&mut f, 1024, 1024).unwrap();
    assert_eq!(word(&now, 58) & 3, 1);
    let kept = |last: usize| Kept {
        log: File::open(&log).unwrap(),
        size: 1024,
        unit: 1024,
        // The log has two blocks for the header, and one with keys.
        records: [(1, (3, 1024)), (3000, (4, 1024)), (3001, (last, 1024))].into(),
        sound: true,
    };
    // Reading stops after the end of the log.
    assert!(kept(99).restore(&mut f, 0, now.clone()).is_err());
    let half = read(&mut f, 1024, 1024).unwrap();
    assert_eq!(word(&half, 58) & 3, 2);
    assert_eq!(half[120..], now[120..]);
    assert!(read(&mut f, 3000 << 10, 1024).unwrap() == before[3000 << 10..3001 << 10]);
    kept(5).restore(&mut f, 0, half).unwrap();
    fs::remove_file(log).unwrap();
    assert!(read(&mut f, 0, 4 << 20).unwrap() == before);
}
#[test]
fn a_second_replay_takes_the_mark_away() {
    let (mut f, _, _) = super::check::tests::volume("again");
    let before = read(&mut f, 0, 4 << 20).unwrap();
    let log = env::temp_dir().join(format!("bu-ext2-again-{}", std::process::id()));
    let disk = log.with_extension("disk");
    // The tool came to its end, and did not write the superblock.
    let mut undo = Undo::new(log.as_os_str()).unwrap();
    undo.keep(&mut f, 1024, [3000..3002; 1]).unwrap();
    write(&mut f, 3000 << 10, &[b'n'; 2048]).unwrap();
    undo.finish(&mut f).unwrap();
    // A first replay was cut short after its mark.
    let now = read(&mut f, 1024, 1024).unwrap();
    write(&mut f, 1024, &marked(now)).unwrap();
    fs::write(&disk, read(&mut f, 0, 4 << 20).unwrap()).unwrap();
    let args = [log.clone().into(), disk.clone().into()];
    let done = repair::run("e2undo", "", &args, &mut io::sink());
    let after = fs::read(&disk).unwrap();
    for name in [log, disk] {
        fs::remove_file(name).unwrap();
    }
    done.unwrap();
    assert!(after == before);
}
#[test]
fn a_forced_replay_leaves_the_mark() {
    let (mut f, _, _) = super::check::tests::volume("forced");
    let before = read(&mut f, 0, 4 << 20).unwrap();
    let log = env::temp_dir().join(format!("bu-ext2-forced-{}", std::process::id()));
    let disk = log.with_extension("disk");
    // One tool wrote the superblock, and one did not. Then the volume changed again.
    for first in [1, 3000] {
        let mut undo = Undo::new(log.as_os_str()).unwrap();
        undo.keep(&mut f, 1024, [first..first + 1; 1]).unwrap();
        undo.finish(&mut f).unwrap();
        let mut changed = before.clone();
        changed[1024 + 120] ^= 1;
        fs::write(&disk, &changed).unwrap();
        let undo = |args: &[&str]| {
            let args = args.iter().map(OsString::from);
            let args: Vec<_> = args
                .chain([log.clone().into(), disk.clone().into()])
                .collect();
            repair::run("e2undo", "", &args, &mut io::sink()).map(|()| fs::read(&disk).unwrap())
        };
        assert!(undo(&[]).is_err());
        let after = undo(&["-f"]).unwrap();
        assert_eq!(word(&after, 1024 + 58) & 3, 2, "{first}");
        fs::remove_file(&log).unwrap();
    }
    fs::remove_file(disk).unwrap();
}
#[test]
fn a_new_volume_in_a_partition_is_undone() {
    const START: usize = 1 << 20;
    let top = env::temp_dir().join(format!("bu-ext2-partition-{}", std::process::id()));
    fs::create_dir(&top).unwrap();
    let [log, disk] = ["log", "disk"].map(|name| top.join(name));
    let before: Vec<u8> = (0..5usize << 20).map(|i| (i / 1000 + i) as u8).collect();
    fs::write(&disk, &before).unwrap();
    let mut file = bu_probe::image(&disk, true).unwrap();
    let place = (disk.as_os_str(), START);
    let mut undo = Undo::begin_new(log.as_os_str(), None, place, &mut io::sink()).unwrap();
    let format = crate::Format {
        blocks: 4096,
        ..Default::default()
    };
    let ground = crate::Ground {
        file: &mut file,
        start: START,
        medium: crate::Medium::Used,
        log: Some(&mut undo),
    };
    format.plan().unwrap().write(ground).unwrap();
    undo.finish(&mut file).unwrap();
    let made = fs::read(&disk).unwrap();
    assert!(made[..START] == before[..START]);
    assert_eq!(word(&made, START + 1024 + 56), 0xef53);
    // The log knows where the volume starts.
    let args = [log.into(), disk.clone().into()];
    repair::run("e2undo", "", &args, &mut io::sink()).unwrap();
    assert!(fs::read(&disk).unwrap() == before);
    fs::remove_dir_all(top).unwrap();
}
#[test]
fn a_damaged_superblock_comes_back() {
    let (mut f, _, _) = super::check::tests::volume("magic");
    let top = env::temp_dir().join(format!("bu-ext2-magic-{}", std::process::id()));
    fs::create_dir(&top).unwrap();
    let [log, again, disk] = ["log", "again", "disk"].map(|name| top.join(name));
    let good = read(&mut f, 0, 4 << 20).unwrap();
    // A repair of a volume whose superblock was destroyed.
    write(&mut f, 1024, &[7; 1024]).unwrap();
    let bad = read(&mut f, 0, 4 << 20).unwrap();
    let mut undo = Undo::new(log.as_os_str()).unwrap();
    undo.keep(&mut f, 1024, [1..2; 1]).unwrap();
    write(&mut f, 0, &good).unwrap();
    undo.finish(&mut f).unwrap();
    fs::write(&disk, &good).unwrap();
    let undo = |args: &[&Path]| {
        let args: Vec<OsString> = args.iter().map(Into::into).collect();
        repair::run("e2undo", "", &args, &mut io::sink()).unwrap();
        fs::read(&disk).unwrap()
    };
    assert!(undo(&[Path::new("-z"), &again, &log, &disk]) == bad);
    assert!(undo(&[&again, &disk]) == good);
    fs::remove_dir_all(top).unwrap();
}
