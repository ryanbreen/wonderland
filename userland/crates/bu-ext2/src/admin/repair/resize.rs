//! What resize2fs(8) says and refuses. `check::resize` changes the size of a volume,
//! or the kernel does where it is mounted.
use super::check::{resize, smallest, unmoved, usable, Order, Shape, DAMAGED, NO_ROOM, TOO_MANY};
use super::layout::*;
use super::*;
use std::os::fd::AsFd;

const USAGE: &str = "Usage: resize2fs [-d debug_flags] [-f] [-F] [-M] [-P] [-p] device [-b|-s|new_size] [-S RAID-stride] [-z undo_file]\n\n";

/// A number as strtoull(3) reads it with base 0, and what follows.
fn whole(text: &[u8]) -> (usize, &[u8]) {
    let text = text.trim_ascii_start();
    let (base, digits) = match text {
        [b'0', b'x' | b'X', rest @ ..] if rest.first().is_some_and(u8::is_ascii_hexdigit) => {
            (16, rest)
        }
        [b'0', ..] => (8, text),
        _ => (10, text),
    };
    let value = |b: &u8| char::from(*b).to_digit(base);
    let end = digits.iter().take_while(|b| value(b).is_some()).count();
    let number = digits[..end].iter().filter_map(value).fold(0, |n, digit| {
        usize::saturating_add(usize::saturating_mul(n, base as usize), digit as usize)
    });
    (number, &digits[end..])
}
/// The size that an argument asks for, in blocks.
fn blocks(arg: &OsStr, size: usize) -> Option<usize> {
    let (n, unit) = whole(arg.as_bytes());
    let blocks = match unit {
        [] => n,
        [b's'] => n / (size / 512),
        [b'K' | b'k'] => n / (size / 1024),
        [unit] => {
            let log = match unit {
                b'M' | b'm' => 20,
                b'G' | b'g' => 30,
                b'T' | b't' => 40,
                _ => return None,
            };
            n.saturating_mul((1 << log) / size)
        }
        _ => return None,
    };
    (blocks > 0).then_some(blocks)
}

/// The text with the name of the volume in its place, whatever bytes it has.
fn about(before: &str, path: &OsStr, after: &str) -> Vec<u8> {
    [before.as_bytes(), path.as_bytes(), after.as_bytes()].concat()
}
fn refused(text: impl Into<Vec<u8>>) -> Error {
    reported(text.into(), 1)
}
fn unchecked(path: &OsStr) -> Error {
    refused(about("Please run 'e2fsck -f ", path, "' first.\n\n"))
}

pub(super) fn run(args: &[OsString], out: &mut impl Write) -> Result<()> {
    if args.first().is_some_and(|a| a == "--help") {
        return out.write_all(USAGE.trim_end().as_bytes()).and_then(|()| {
            writeln!(
                out,
                "\nChange the size of an ext2, ext3, or ext4 filesystem, or estimate the smallest (-P)."
            )
        });
    }
    writeln!(bu_sys::messages(), "resize2fs {VERSION}")?;
    let short = |keys: &'static str, arg: Arg| {
        keys.char_indices()
            .map(move |(i, c)| Spec::new(&keys[i..i + 1], Some(c), arg))
    };
    let specs: Vec<_> = short("fFpMPbsh", Arg::Flag)
        .chain(short("dSz", Arg::Required))
        .collect();
    let p = bu_opt::getopt_native(&specs, args)
        .map_err(|e| refused(format!("resize2fs: {}\n{USAGE}", spelled(e.as_bytes()))))?;
    let path = match p.operands.as_slice() {
        [path] | [path, _] if !flag(&p, "h") => *path,
        _ => return Err(refused(USAGE)),
    };
    if let Some(o) = p.options.iter().find(|o| o.name == "d") {
        return Err(Error::other(format!("option -{} is not supported", o.name)));
    }
    let looks = flag(&p, "P");
    let mounted = bu_probe::mount_point(Path::new(path));
    let opened = match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => Err(io::ErrorKind::IsADirectory.into()),
        _ if looks || mounted.is_some() => File::open(path),
        _ => bu_probe::image(Path::new(path), true).and_then(crate::writable),
    };
    let mut f = opened.map_err(|e| {
        let why = bu_diag::file_error(&e);
        refused(about(&format!("open: {why} while opening "), path, "\n"))
    })?;
    if flag(&p, "F") {
        let flushed = bu_sys::disk::Block::Flush.apply(f.as_fd());
        flushed.map_err(|e| {
            let why = bu_diag::file_error(&e);
            refused(about(
                &format!("resize2fs: {why} while trying to flush "),
                path,
                "\n",
            ))
        })?;
    }
    let whole = |f: &mut File| {
        let disk = Disk::open(f, How::default())?;
        disk.writable().and_then(|()| disk.complete(f))?;
        Ok(disk)
    };
    let whole = |f: &mut File, out: &mut _| {
        whole(f).map_err(|e| open_failure("resize2fs", (path, None), e, out))
    };
    let disk = whole(&mut f, out)?;
    if looks || mounted.is_some() {
        return resized(&mut f, disk, (path, mounted), &p, out);
    }
    let held = sign::take(&mut f, &disk, path)
        .map_err(|e| open_failure("resize2fs", (path, None), e, out))?;
    if !held {
        return resized(&mut f, disk, (path, mounted), &p, out);
    }
    // Another host can have changed it until now.
    let done = whole(&mut f, out).and_then(|disk| resized(&mut f, disk, (path, mounted), &p, out));
    let released = sign::release(&mut f, path);
    done.and(released)
}
fn resized(
    f: &mut File,
    disk: Disk,
    (path, mounted): (&OsStr, Option<(OsString, Result<File>)>),
    p: &Parsed<'_>,
    out: &mut impl Write,
) -> Result<()> {
    let looks = flag(p, "P");
    let sb = &disk.sb;
    let checked = word(sb, 58) & 3 == 1
        && long(sb, 64) >= long(sb, 44)
        && disk.incompat() & NEEDS_RECOVERY == 0;
    if mounted.is_none() {
        // The journal can hold anything, so that not even -f passes over it.
        let must = disk.incompat() & NEEDS_RECOVERY != 0 && !looks;
        if !checked && (must || !flag(p, "f")) {
            return Err(unchecked(path));
        }
    }
    let least = smallest(f, &disk)?;
    if looks {
        return writeln!(out, "Estimated minimum size of the filesystem: {least}");
    }
    let wide = p.options.iter().rev().find_map(|o| match o.name {
        "b" => Some(true),
        "s" => Some(false),
        _ => None,
    });
    let size = disk.size;
    let held = bu_probe::size(f)? as usize;
    // Without a size the original leaves out what is less than a page at the end, also
    // of an image file.
    let (held, whole_pages) = (held / size, held / 4096 * 4096 / size);
    let mut asked = match p.operands.get(1) {
        _ if wide.is_some() => disk.blocks,
        _ if flag(p, "M") => least,
        Some(arg) => blocks(arg, size)
            .ok_or_else(|| refused(about("resize2fs: Invalid new size: ", arg, "\n\n")))?,
        None => whole_pages,
    };
    let no = |text: String| Err(refused(format!("resize2fs: {text}\n\n")));
    if asked > 1 << 32 && disk.incompat() & WIDE == 0 {
        return no("New size too large to be expressed in 32 bits".into());
    }
    asked = match usable(&disk, asked) {
        _ if wide.is_some() => asked,
        Err(e) if Fault::of(&e) == Some(TOO_MANY) => return no(TOO_MANY.to_string()),
        Err(_) | Ok(0) => 0,
        Ok(blocks) => blocks,
    };
    if wide.is_none() && asked < least && !flag(p, "f") || asked <= disk.first {
        return no(format!("New size smaller than minimum ({least})"));
    }
    let k = size / 1024;
    let device = !f.metadata()?.is_file();
    // What follows the first number does not count, as in the original.
    let stride = value(p, "S").map(|arg| {
        let digits = arg.as_bytes().trim_ascii_start();
        let end = digits.iter().take_while(|b| b.is_ascii_digit()).count();
        let digits = digits[..end].iter().map(|b| usize::from(b - b'0'));
        digits.fold(0, |n, digit| (n * 10 + digit) & 0xffff)
    });
    let time = now()?;
    let free = mounted.is_none();
    let already = |f: &mut File| {
        let blocks = disk.blocks;
        let text =
            format!("The filesystem is already {blocks} ({k}k) blocks long.  Nothing to do!");
        writeln!(bu_sys::messages(), "{text}\n")?;
        if !free {
            return Ok(());
        }
        let mut sb = disk.sb.clone();
        put32(&mut sb, 48, time);
        if let Some(stride) = stride {
            put(&mut sb, 0x164, stride);
        }
        if disk.has_sums() {
            let sum = superblock_sum(&sb);
            put32(&mut sb, 1020, sum);
        }
        write(f, 1024, &sb)?;
        settle(f)
    };
    if let Some(wide) = wide {
        let no = |text: &str| Err(refused(format!("{text}\n")));
        let digits = if wide { "64" } else { "32" };
        if mounted.is_some() {
            return no(
                "resize2fs: Cannot change the 64bit feature while the filesystem is mounted.\n",
            );
        } else if wide == (disk.incompat() & WIDE != 0) {
            return no(&format!("The filesystem is already {digits}-bit.\n"));
        } else if disk.blocks > u32::MAX as usize {
            return no("resize2fs: The filesystem has too many blocks for 32 bits.\n");
        } else if wide && disk.incompat() & EXTENTS == 0 {
            return no(
                "Please enable the extents feature with tune2fs before enabling the 64bit feature.",
            );
        }
    } else if asked == disk.blocks {
        return already(f);
    }
    if asked > held && (device || mounted.is_some()) {
        return Err(refused(format!(
            "The containing partition (or device) is only {held} ({k}k) blocks.\nYou requested a new size of {asked} blocks.\n\n"
        )));
    }
    let done = |blocks: usize| {
        let after = format!(" is now {blocks} ({k}k) blocks long.\n\n");
        about("The filesystem on ", path, &after)
    };
    if let Some((at, dir)) = mounted {
        if flag(p, "z") {
            return no("An undo file cannot hold what the kernel changes".into());
        }
        grow_mounted(&disk, asked, (path, &at, dir), out)?;
        return out.write_all(&done(asked));
    }
    let mut log = match value(p, "z") {
        Some(log) => Some(Undo::begin("resize2fs", log, path, out)?),
        None => None,
    };
    let trusted = checked && long(&disk.sb, 232) == 0 && disk.restrict() & ORPHANS == 0;
    let mut size_to = |f: &mut File, blocks: usize, shown: usize, out: &mut dyn Write| {
        let after = format!(" to {shown} ({k}k) blocks.\n");
        let title = match wide {
            Some(true) => b"Converting the filesystem to 64-bit.\n".to_vec(),
            Some(false) => b"Converting the filesystem to 32-bit.\n".to_vec(),
            None => about("Resizing the filesystem on ", path, &after),
        };
        let shape = Shape {
            blocks,
            wide: wide.unwrap_or(disk.incompat() & WIDE != 0),
            ..Shape::of(&disk)
        };
        let order = Order {
            shape,
            trusted,
            any: flag(p, "M"),
            stride,
            time,
            bars: flag(p, "p"),
            title: if shown > 0 { &title } else { b"" },
            log: log.as_mut(),
        };
        resize(f, order, out)
    };
    let full = |e: &Error| Fault::of(e) == Some(NO_ROOM);
    let mut result = size_to(f, asked, asked, out);
    let mut step = ((disk.blocks.saturating_sub(asked)) / 64).max(50);
    while flag(p, "M") && result.as_ref().is_err_and(full) && asked + step < disk.blocks {
        // The estimate does not know where everything lies.
        asked = usable(&disk, asked + step)?;
        step *= 2;
        result = size_to(f, asked, asked, out);
    }
    if let Some(first) = unmoved(&disk).filter(|&first| first < asked) {
        if result.as_ref().is_err_and(full) {
            // A full volume gets room for what must move first.
            result = size_to(f, first, asked, out).and_then(|()| size_to(f, asked, 0, out));
        }
    }
    if let Some(log) = log {
        let kept = log.finish(f);
        result = result.and(kept);
    }
    match result {
        Err(e) if flag(p, "M") && full(&e) => already(f),
        Ok(()) => out.write_all(&done(asked)),
        Err(e) if Fault::of(&e) == Some(DAMAGED) => Err(unchecked(path)),
        Err(e) if e.kind() == io::ErrorKind::Unsupported => {
            Err(refused(format!("resize2fs: {e}\n")))
        }
        Err(e) => {
            let before = format!("resize2fs: {} while trying to resize ", reason(&e));
            Err(refused(about(&before, path, "\n")))
        }
    }
}
/// Have the kernel give more blocks to a volume that it has mounted.
fn grow_mounted(
    disk: &Disk,
    blocks: usize,
    (path, at, dir): (&OsStr, &OsStr, Result<File>),
    out: &mut impl Write,
) -> Result<()> {
    let place = [
        b" is mounted on ",
        at.as_bytes(),
        b"; on-line resizing required\n",
    ]
    .concat();
    let place = [b"Filesystem at ", path.as_bytes(), &place].concat();
    if blocks < disk.blocks {
        out.write_all(&place)?;
        return Err(refused("resize2fs: On-line shrinking not supported\n"));
    }
    out.write_all(&place)?;
    let table = |count: usize| (count * disk.desc).div_ceil(disk.size);
    let count = (blocks - disk.first).div_ceil(disk.per);
    let (old, new) = (table(disk.count), table(count));
    writeln!(out, "old_desc_blocks = {old}, new_desc_blocks = {new}")?;
    let grown = dir.and_then(|dir| bu_sys::disk::grow_ext4(dir.as_fd(), blocks as u64));
    grown.map_err(|e| {
        let why = bu_diag::file_error(&e);
        refused(format!(
            "resize2fs: {why} While checking for on-line resizing support\n"
        ))
    })
}
