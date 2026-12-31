//! What dumpe2fs shows of a volume, or of an image of its metadata that e2image
//! wrote, and which copy of the superblock it goes by.
use super::check::{load, Source};
use super::header::date;
use super::layout::*;
use super::tune::integer;
use super::*;
use std::rc::Rc;

pub(super) const USAGE: &str =
    "Usage: dumpe2fs [-bfghimxV] [-o superblock=<num>] [-o blocksize=<num>] device\n";
pub(super) const UNPROTECTED: &str = "dumpe2fs: MMP feature not enabled.\n";
const EXTENDED: &str = "
Extended options are separated by commas, and may take an argument which
	is set off by an equals ('=') sign.

Valid extended options are:
	superblock=<superblock number>
	blocksize=<blocksize>
";

/// The superblock that was asked for, and the size of its blocks.
#[derive(Clone, Copy, Default)]
pub(super) struct Choice {
    pub superblock: Option<usize>,
    pub size: Option<usize>,
}
impl Choice {
    pub(super) fn parse(p: &Parsed<'_>) -> Result<Self> {
        let mut choice = Self::default();
        for value in p.options.iter().filter_map(|o| o.value) {
            choice.read(&value.to_string_lossy())?;
        }
        Ok(choice)
    }
    fn read(&mut self, list: &str) -> Result<()> {
        let (mut text, mut unknown) = (String::new(), None);
        for option in list.split(',').filter(|_| !list.is_empty()) {
            let (name, value) = option.split_once('=').unwrap_or((option, ""));
            let place = match name {
                "superblock" if option != name => &mut self.superblock,
                "blocksize" if option != name => &mut self.size,
                _ => {
                    unknown = Some(name);
                    continue;
                }
            };
            let number = if value.is_empty() {
                Some(0)
            } else {
                integer(value).and_then(|n| usize::try_from(n).ok())
            };
            match number {
                Some(n) => *place = Some(n).filter(|&n| n != 0),
                None => {
                    text += &format!("Invalid {name} parameter: {}\n", spelled(value.as_bytes()))
                }
            }
        }
        if text.is_empty() && unknown.is_none() {
            return Ok(());
        }
        let unknown = spelled(unknown.unwrap_or_default().as_bytes());
        text += &format!("\nBad extended option(s) specified: {unknown}\n{EXTENDED}");
        Err(reported(text.into_bytes(), 1))
    }
    /// Open the volume by the superblock that was asked for, if any was.
    pub(super) fn open(self, f: &mut File, how: How) -> Result<Disk> {
        let first = |block: &usize| self.size.is_some_and(|size| size * block == 1024);
        let Some(block) = self.superblock.filter(|block| !first(block)) else {
            let disk = Disk::open(f, how)?;
            if self.size.is_some_and(|size| size != disk.size) {
                return Err(UNEXPECTED.into());
            }
            return Ok(disk);
        };
        let source = Source {
            asked: Some(block),
            size: self.size,
            seek: false,
            switched: false,
        };
        let loaded = load(f, source, &mut |_| Ok(true))?;
        let mut disk = loaded.disk;
        disk.known(how)?;
        if loaded.copy.is_some() {
            disk.given = Some(loaded.table);
        }
        Ok(disk)
    }
}

/// Where an image of the metadata alone keeps the bitmaps, one after the other.
#[derive(Clone)]
pub(super) struct Saved {
    pub block_maps: usize,
    pub inode_maps: usize,
    /// The device that the image is of, which has all other blocks.
    pub data: Option<Rc<File>>,
}
impl Disk {
    /// Read what e2image wrote without -r. The header is as in the images that
    /// Debian 13's e2image makes: a magic number, at 204 the size of a block, and
    /// at 284 where the superblock and the descriptors, the tables of inodes, the
    /// bitmaps of inodes, and those of blocks begin.
    pub(super) fn saved(f: &mut File, how: How) -> Result<Self> {
        let header = read(f, 0, 300)?;
        if long(&header, 0) != 0x7f2b_b710 {
            return Err(NO_IMAGE.into());
        }
        let place = |i: usize| long(&header, 284 + 4 * i);
        let mut disk = Self::of(read(f, place(0), 1024)?, how)?;
        let size = disk.size;
        let tables = place(1);
        if disk.incompat() & JOURNAL_DEVICE != 0
            || long(&header, 204) != size
            || !tables.is_multiple_of(size)
        {
            return Err(CORRUPT.into());
        }
        disk.held = disk.blocks;
        let (from, len) = (place(0) + size, disk.count * disk.desc);
        if f.metadata()?.is_file() && from + len > bu_probe::size(f)? as usize {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let given = read(f, from, len)?;
        for (g, bytes) in given.chunks_exact(disk.desc).enumerate() {
            let table = disk.described(g, bytes).table;
            let from = tables / size + g * disk.table;
            disk.copied.insert(table, (from, disk.table));
        }
        disk.given = Some(given);
        disk.saved = Some(Saved {
            inode_maps: place(2),
            block_maps: place(3),
            data: None,
        });
        Ok(disk)
    }
    /// Tell whether another host has the volume mounted. A number in the block of
    /// the protection goes up while one has.
    pub(super) fn in_use(&self, f: &mut File, out: &mut impl Write, path: &OsStr) -> Result<()> {
        let quoted = |before: &str, after: &str| {
            let name = path.as_bytes();
            [before.as_bytes(), name, after.as_bytes()].concat()
        };
        let failed = |why: &str, status| {
            let text = format!("dumpe2fs: {why} while trying to open ");
            reported(quoted(&text, "\n"), status)
        };
        let Some(at) = self.protected() else {
            return Err(reported(UNPROTECTED.into(), 2));
        };
        let block = self.protector(f, at).map_err(|why| failed(&why, 2))?;
        let first = long(&block, 4);
        // The kernel.org documentation gives the numbers of a volume that is not
        // mounted, and of one that e2fsck has.
        let why = match first {
            0xff4d_4d50 => None,
            0xe24d_4d50 => Some("MMP: e2fsck being run"),
            0xe24d_4d50.. => Some("MMP: undergoing an unknown operation"),
            _ => {
                // The original waits as long, at least 11 seconds. The manual pages
                // allow intervals up to 300, and more is not believed.
                let pause = word(&self.sb, 0x166).max(word(&block, 112));
                let pause = pause.clamp(5, 300);
                let pause = (2 * pause + 1).min(pause + 60);
                std::thread::sleep(std::time::Duration::from_secs(pause as u64));
                let next = self.protector(f, at).map_err(|why| failed(&why, 2))?;
                (long(&next, 4) != first).then_some("MMP: device currently active")
            }
        };
        let Some(why) = why else {
            let line = quoted("dumpe2fs: it is safe to mount '", "', MMP is clean\n");
            return out.write_all(&line);
        };
        let host = spelled(&[field(&block[16..80]), field(&block[80..112])].concat());
        let time = date(&zone(), long(&block, 8) | long(&block, 12) << 32)?;
        let last = format!("\ndumpe2fs: MMP update by '{host}' at {time}\n");
        let text = quoted(&format!("dumpe2fs: {why} while trying to open "), &last);
        Err(reported(text, 1))
    }
}

/// What to show: the bad blocks alone, the header alone, a table of the groups, and
/// numbers of blocks in hexadecimal.
pub(super) struct Shape {
    pub blocks: bool,
    pub short: bool,
    pub compact: bool,
    pub hex: bool,
}
/// What dumpe2fs shows: the header without -g, and the groups without -h, or
/// the bad blocks alone.
pub(super) fn describe(
    disk: &Disk,
    f: &mut File,
    out: &mut impl Write,
    path: &OsStr,
    shape: &Shape,
) -> Result<()> {
    let listed = |out: &mut dyn Write, runs: &[files::Run], between: &str| {
        let blocks = runs.iter().flat_map(|run| run.block..run.block + run.count);
        for (i, block) in blocks.enumerate() {
            write!(out, "{}{block}", if i == 0 { "" } else { between })?;
        }
        writeln!(out)
    };
    let failed = |out: &mut dyn Write, e| {
        out.flush()?;
        writeln!(bu_sys::messages(), "ext2fs_read_bb_inode: {} ", reason(&e))
    };
    if shape.blocks {
        return match disk.bad_blocks(f) {
            Ok(runs) if runs.is_empty() => Ok(()),
            Ok(runs) => listed(out, &runs, "\n"),
            Err(e) => {
                failed(out, e)?;
                // That a journal has no bad blocks to show is no damage.
                if disk.incompat() & JOURNAL_DEVICE != 0 {
                    return Ok(());
                }
                Err(reported(Vec::new(), 1))
            }
        };
    }
    if shape.compact {
        writeln!(out)?;
    } else {
        disk.header(out)?;
        if disk.saved.is_none() {
            disk.journal(f, out)?;
        }
        disk.protection(f, out, path)?;
        if disk.incompat() & JOURNAL_DEVICE != 0 {
            return Ok(());
        }
        match disk.bad_blocks(f) {
            Ok(runs) if runs.is_empty() => writeln!(out)?,
            Ok(runs) => {
                write!(out, "Bad blocks: ")?;
                listed(out, &runs, ", ")?;
            }
            Err(e) => failed(out, e)?,
        }
        if shape.short {
            return Ok(());
        }
    }
    let Some(e) = disk.groups(f, out, shape.compact, shape.hex)? else {
        return Ok(());
    };
    writeln!(out, "*** Run e2fsck now!\n")?;
    let mut text = format!("dumpe2fs: {} while trying to read '", reason(&e)).into_bytes();
    text.extend_from_slice(path.as_bytes());
    text.extend_from_slice(b"' bitmaps\n\n");
    Err(reported(text, Fault::of(&e).map_or(1, |fault| fault.1)))
}
