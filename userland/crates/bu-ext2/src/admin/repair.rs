//! Offline classic ext2 operations. Keep image writes separate from inspection.
use super::*;
use std::fs::OpenOptions;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
mod alias;
mod debug;
mod image;
mod resize;

pub(super) fn flag(p: &Parsed<'_>, name: &str) -> bool {
    p.options.iter().any(|o| o.name == name)
}
pub(super) fn run(
    name: &str,
    version_line: &str,
    args: &[OsString],
    out: &mut impl Write,
) -> Result<()> {
    match name {
        "resize2fs" => return resize::run(args, out),
        "e2image" => return image::run(args, out),
        _ => {}
    }
    let (usage,flags,values)=match name {
        "debugfs"=>("[-cnw] [-b BYTES] [-R REQUEST | -f SCRIPT] [-z LOG] IMAGE\nInspect inodes and directories, or edit image metadata with -w.","Vwcn","bRfz"),
        "e2undo"=>("[-fhnv] [-o OFFSET] [-z LOG] UNDO IMAGE\nCheck and replay a saved set of blocks. Use -n to check only, and -h to show the header.","fhnv","oz"),
        _=>return Err(bad())
    };
    if args
        .first()
        .is_some_and(|a| a == "--help" || name == "e2undo" && a == "-h" && args.len() == 1)
    {
        return writeln!(out, "Usage: {name} {usage}");
    }
    let short = |keys: &'static str, arg: Arg| {
        keys.char_indices()
            .map(move |(i, c)| Spec::new(&keys[i..i + 1], Some(c), arg))
    };
    let specs: Vec<_> = short(flags, Arg::Flag)
        .chain(short(values, Arg::Required))
        .collect();
    let p = bu_opt::getopt_native(&specs, args)
        .map_err(|_| Error::other("invalid or unsupported option"))?;
    if name == "debugfs" {
        if flag(&p, "V") {
            return writeln!(
                bu_sys::messages(),
                "{version_line}\nUsing EXT2FS Library version 1.47.2"
            );
        }
        writeln!(bu_sys::messages(), "{name} {VERSION}")?;
    }
    if name == "e2undo" {
        return undo::replay(&p, out);
    }
    let path = *p
        .operands
        .first()
        .ok_or_else(|| Error::other("expected an image"))?;
    let modify = flag(&p, "w") && !flag(&p, "c");
    let opened = if modify {
        bu_probe::image(Path::new(path), true).and_then(crate::writable)
    } else {
        File::open(path)
    };
    let mut f = opened.map_err(|e| open_failure(name, (path, None), e, out))?;
    let disk = debug::open(&mut f, &p, path, out)?;
    if value(&p, "b")
        .map(number)
        .transpose()?
        .is_some_and(|n| n != disk.size)
    {
        return Err(bad());
    }
    if p.operands.len() != 1 {
        return Err(Error::other("wrong number of operands"));
    }
    let held = modify
        && sign::take(&mut f, &disk, path).map_err(|e| open_failure(name, (path, None), e, out))?;
    let mut disk = disk;
    if held {
        // Another host can have changed it until now.
        disk = match debug::open(&mut f, &p, path, out) {
            Ok(disk) => disk,
            Err(e) => return sign::release(&mut f, path).and(Err(e)),
        };
    }
    let mut done = debug::run(disk, &mut f, &p, out);
    if held {
        let released = sign::release(&mut f, path);
        done = done.and_then(|status| released.map(|()| status));
    }
    match done? {
        0 => Ok(()),
        status => Err(reported(Vec::new(), status)),
    }
}

// Open without truncation until the actual descriptor has been checked for aliases.
fn destination(sources: &[&File], path: &OsStr, mode: u32) -> Result<File> {
    let dest = match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            bu_probe::image_file(Path::new(path), true)?
        }
        other => other?,
    };
    for source in sources {
        if alias::is_shared(source, &dest)? {
            return Err(Error::other("input and output are the same file"));
        }
    }
    Ok(dest)
}
