//! Offline classic ext2 operations. Keep image writes separate from inspection.
use super::*;
use std::fs::OpenOptions;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
mod debug;
mod image;
mod resize;
mod undo;

fn flag(p: &Parsed<'_>, name: &str) -> bool {
    p.options.iter().any(|o| o.name == name)
}
pub(super) fn run(
    name: &str,
    version_line: &str,
    args: &[OsString],
    out: &mut impl Write,
) -> Result<()> {
    let (usage,flags,values)=match name {
        "debugfs"=>("[-cnw] [-b BYTES] [-R REQUEST | -f SCRIPT] [-z LOG] IMAGE\nInspect inodes and directories, or edit image metadata with -w.","Vwcn","bRfz"),
        "resize2fs"=>("[-fFpMP] [-S STRIDE] [-z LOG] IMAGE [BLOCKS]\nResize an offline filesystem or estimate its minimum with -P.","fFpMP","Sz"),
        "e2image"=>("[-r [-a] [-cnp]] IMAGE DEST\nSave compact metadata, a sparse raw image (-r), or allocated blocks (-ra).","rafcnp","B"),
        "e2undo"=>("[-fnv] [-o OFFSET] [-z LOG] UNDO IMAGE\nCheck and replay a saved set of blocks. Use -n to check only.","fnv","oz"),
        _=>return Err(bad())
    };
    if args
        .first()
        .is_some_and(|a| a == "--help" || name == "e2undo" && a == "-h")
    {
        return writeln!(out, "Usage: {name} {usage}");
    }
    if !matches!(name, "e2undo" | "debugfs") {
        writeln!(bu_sys::messages(), "{name} {VERSION}")?;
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
    let modify = flag(&p, "w") && !flag(&p, "c") || name == "resize2fs" && !flag(&p, "P");
    let opened = if modify {
        bu_probe::image(Path::new(path), true)
    } else {
        File::open(path)
    };
    let mut f = match opened {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::ResourceBusy || name == "debugfs" => {
            return Err(open_failure(name, path, e, out))
        }
        Err(e) => return Err(e),
    };
    let mut disk = if name == "debugfs" {
        debug::open(&mut f, &p, path, out)?
    } else {
        Disk::load(&mut f)?
    };
    if value(&p, "b")
        .or_else(|| value(&p, "B"))
        .map(number)
        .transpose()?
        .is_some_and(|n| n != disk.size)
    {
        return Err(bad());
    }
    match name {
        "debugfs" if p.operands.len() == 1 => match debug::run(&mut disk, &mut f, &p, out)? {
            0 => Ok(()),
            status => Err(reported(Vec::new(), status)),
        },
        "resize2fs" if p.operands.len() <= 2 => resize::run(&mut disk, &mut f, &p, out),
        "e2image" if p.operands.len() == 2 => image::run(&disk, &mut f, &p, out),
        _ => Err(Error::other("wrong number of operands")),
    }
}

// Open without truncation until the actual descriptor has been checked for aliases.
fn destination(src: &File, path: &OsStr, mode: u32) -> Result<File> {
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
    let a = src.metadata()?;
    let b = dest.metadata()?;
    if (a.dev(), a.ino()) == (b.dev(), b.ino()) {
        return Err(Error::other("input and output are the same file"));
    }
    Ok(dest)
}
