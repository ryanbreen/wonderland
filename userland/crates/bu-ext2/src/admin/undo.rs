//! Undo files in the E2UNDO02 format: what blocks held before a tool wrote over them.
//! The format is as the files of Debian 13's tools have it, which e2undo reads as well.
//! A header names the size of the records' blocks and that of the volume's, and a copy
//! of the superblock follows. Then come blocks of keys, each before the data that it
//! is about.
use super::layout::superblock_sum;
use super::repair::flag;
use super::*;
use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::ops::Range;
use std::os::unix::fs::OpenOptionsExt;

const MAGIC: &[u8] = b"E2UNDO02";
const KEY_MAGIC: usize = 0xcade_cade;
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

fn place(tool: &str, log: &OsStr, disk: &OsStr) -> OsString {
    if !log.is_empty() {
        return log.into();
    }
    let folder = env::var_os("E2FSPROGS_UNDO_DIR").filter(|folder| !folder.is_empty());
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
    size: usize,
    kept: BTreeSet<usize>,
    /// The keys that have a block to themselves, where that lies, and how many keys
    /// there are in all.
    keys: Vec<u8>,
    at: usize,
    count: usize,
    /// The next free block.
    next: usize,
}
impl Undo {
    /// Begin a file for what a tool overwrites, and tell how to use it. Without a name it
    /// gets the one of the tool and the disk, in the folder that the environment names.
    pub fn begin(tool: &str, log: &OsStr, disk: &OsStr, out: &mut impl Write) -> Result<Self> {
        let log = place(tool, log, disk);
        let undo = Self::new(&log)
            .map_err(|e| during(&e, &format!("opening {}", spelled(log.as_bytes()))))?;
        out.write_all(b"Overwriting existing filesystem; this can be undone using the command:\n")?;
        out.write_all(&command(&log, disk))?;
        out.write_all(b"\n\n")?;
        Ok(undo)
    }
    fn new(path: &OsStr) -> Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        Ok(Self {
            to: options.open(path)?,
            size: 0,
            kept: BTreeSet::new(),
            keys: Vec::new(),
            at: 2,
            count: 0,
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
        let held = bu_probe::size(f)? as usize / size;
        let before = self.count;
        for run in runs {
            let (mut at, end) = (run.start, run.end.min(held));
            while at < end {
                let most = end.min(at + MOST.min(CHUNK / size));
                let len = (at..most).take_while(|n| !self.kept.contains(n)).count();
                if len > 0 {
                    self.add(at, &read(f, at * size, len * size)?)?;
                }
                at += len.max(1);
            }
        }
        if self.count > before {
            self.write_keys()?;
            self.to.sync_data()?;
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
        let mut key = [0; 16];
        put32(&mut key, 0, at);
        put32(&mut key, 4, at >> 32);
        put32(&mut key, 8, crc(data));
        put32(&mut key, 12, data.len());
        self.keys.extend(key);
        write(&mut self.to, self.next * self.size, data)?;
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
        let mut sb = read(f, 1024, 1024)?;
        let mut head = vec![0; size];
        head[..8].copy_from_slice(MAGIC);
        for (at, value) in [
            (8, self.count),
            (16, 1),
            (24, 2),
            (32, size),
            (36, size),
            (40, crc(&sb)),
            (44, usize::from(whole)),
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
    let mut image = bu_probe::image(Path::new(path), !flag(p, "n"))?;
    let offset = value(p, "o").map(number).transpose()?.unwrap_or(0);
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
        || head[48..60] != [0; 12]
    {
        return Err(bad());
    }
    let whole = long(&head, 44) == 1;
    let mut expected = read(&mut log, size, 1024)?;
    invert(&mut expected);
    let limit = (bu_probe::size(&image)? as usize)
        .checked_sub(offset)
        .ok_or_else(bad)?;
    if limit < 2048 || crc(&expected) != long(&head, 40) || word(&expected, 56) != 0xef53 {
        return Err(bad());
    }
    if !flag(p, "f") && read(&mut image, offset + 1024, 1024)? != expected {
        return Err(Error::other("filesystem does not match the undo log"));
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
        Some(_) if offset != 0 => return Err(bad()),
        Some(to) => Some(Undo::new(&place("e2undo", to, path))?),
        None => None,
    };
    if let Some(again) = &mut again {
        let runs = records.iter();
        let runs = runs.map(|(&block, &(_, len))| block..block + len / unit);
        again.keep(&mut image, unit, runs)?;
    }
    for (block, (from, len)) in records {
        for at in (0..len).step_by(CHUNK) {
            let data = read(&mut log, from * size + at, CHUNK.min(len - at))?;
            write(&mut image, offset + block * unit + at, &data)?
        }
    }
    if !whole {
        // The tool was cut short, and the next check looks at all.
        let mut sb = read(&mut image, offset + 1024, 1024)?;
        let state = word(&sb, 58) & !1 | 2;
        put(&mut sb, 58, state);
        if long(&sb, 100) & layout::METADATA_SUMS != 0 {
            let sum = superblock_sum(&sb);
            put32(&mut sb, 1020, sum);
        }
        write(&mut image, offset + 1024, &sb)?;
    }
    image.sync_all()?;
    again.map_or(Ok(()), |again| again.finish(&mut image))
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
    fs::remove_file(&log).unwrap();
    write(&mut f, 0, &before).unwrap();
    repair(&mut f, false);
    assert!(undo("", &log).is_err());
    let mut found = undo("-f", &log).unwrap();
    assert_eq!(word(&found, 1024 + 58) & 3, 2);
    found[1024..2048].copy_from_slice(&before[1024..2048]);
    assert!(found == before);
    fs::remove_dir_all(top).unwrap();
}
