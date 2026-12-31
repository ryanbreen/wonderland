#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_part::{
    reader::{Damage, Reading},
    Part, Scheme,
};
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Seek, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("summary", Some('s'), Arg::Flag),
    Spec::new("dry-run", Some('d'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: partprobe [-ds] [DEVICE ...]
Tell the kernel to refresh partition tables. Image files are read only.
  -s, --summary    Print the table type and partition numbers
  -d, --dry-run    Leave the kernel table unchanged
  -h, --help       Show this guide
  -V, --version    Show the version
";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("partprobe");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &p.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut out = io::stdout().lock();
    match run(&p, &mut out).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 1),
    }
}

use bu_sys::disk::Block;
use std::{
    fs::File,
    os::{fd::AsFd, unix::fs::FileTypeExt},
};
/// Whether the kernel took the table.
fn inspect(path: &OsStr, summary: bool, dry: bool, out: &mut impl Write) -> io::Result<bool> {
    let mut f = File::open(path)?;
    let ty = f.metadata()?.file_type();
    if !ty.is_file() && !ty.is_block_device() {
        return Err(io::Error::other("expected an image or block device"));
    }
    if !ty.is_file() {
        bu_probe::need_devices()?;
    }
    if ty.is_block_device() {
        // What the kernel kept of the disk may be older than the disk, as where the file of
        // a loop device has changed. Without the right to drop it, it still serves.
        let _ = Block::Flush.apply(f.as_fd());
    }
    // Where the partitions of a PC-98 are depends on the drive.
    let kinds: Vec<_> = Scheme::ALL.into_iter().filter(|kind| *kind != Scheme::Pc98 || dry).collect();
    let reading = Reading::read(&mut f, &kinds)?;
    if let (None, Some(damage)) = (&reading.table, &reading.damage) {
        return Err(io::Error::other(match damage {
            Damage::Because(why) => why,
            _ => "invalid or unsupported partition table",
        }));
    }
    let other = reading.other;
    let bad = |kind, why| io::Error::other(format!("the disk has a partition table of the kind {kind}, which {why}"));
    let unread = |kind| {
        let why = if matches!(kind, "aix" | "pc98") { "is not supported" } else { "does not hold together" };
        bad(kind, why)
    };
    // The kernel keeps what it has, as nothing better is known.
    match (&reading.table, other) {
        (Some(table), None) if table.is_damaged() => return Err(bad(table.scheme.parted_name(), "does not hold together")),
        (None, Some(kind)) if !matches!(kind, "aix" | "pc98") => return Err(unread(kind)),
        _ => {}
    }
    // A file system over the whole disk is one partition, whatever its kind.
    let is_loop = reading.is_marked || reading.found.iter().any(|s| !s.partition);
    let table = reading.table.filter(|_| other.is_none());
    if let Some(table) = &table {
        table.readable()?;
    }
    let problems = table.iter().flat_map(|t| match t.is_dos() {
        true => t.problems(),
        false => Vec::new(),
    });
    if let Some(problem) = problems.into_iter().next() {
        return Err(io::Error::other(problem));
    }
    if let Some(t) = table.as_ref().filter(|t| t.is_gpt()) {
        for note in t.notes.iter().filter(|note| note.contains("corrupt")) {
            writeln!(bu_sys::messages(), "Error: {note}")?;
        }
        if t.displaced {
            let more = f.seek(io::SeekFrom::End(0))? / t.sector as u64 - t.sectors as u64;
            let start = b"Warning: Not all of the space available to ";
            let line = [&start[..], std::fs::canonicalize(path)?.as_os_str().as_bytes()].concat();
            bu_sys::messages().write_all(&line)?;
            writeln!(
                bu_sys::messages(),
                " appears to be used, you can fix the GPT to use all of the space (an extra {more} blocks) or continue with the current setting? "
            )?;
        }
    }
    if ty.is_block_device() && !dry {
        // A disk with a partition in use is not read again, nor is a loop device without a
        // scan. There the partitions go to the kernel one by one.
        let one_by_one = [io::ErrorKind::ResourceBusy, io::ErrorKind::InvalidInput];
        let mut refused = match Block::Reread.apply(f.as_fd()) {
            Err(e) if one_by_one.contains(&e.kind()) => match &table {
                Some(table) if !table.is_whole() => {
                    return Err(bad(table.scheme.parted_name(), "has partitions that cannot all be read here"));
                }
                Some(table) => table.inform(&f)?,
                // Its partitions are not known, and those that the kernel has can be good.
                None => match other {
                    Some(kind) => return Err(unread(kind)),
                    None => bu_probe::update(&f, &[])?,
                },
            },
            done => done.map(|_| Vec::new())?,
        };
        refused.sort_by_key(|r| r.1);
        if !refused.is_empty() {
            let numbers: Vec<_> = refused.iter().map(|r| r.1.to_string()).collect();
            let start = format!("Error: Partition(s) {} on ", numbers.join(", "));
            let path = std::fs::canonicalize(path)?;
            bu_sys::messages().write_all(&[start.as_bytes(), path.as_os_str().as_bytes()].concat())?;
            writeln!(
                bu_sys::messages(),
                " have been written, but we have been unable to inform the kernel of the change, probably because it/they are in use.  As a result, the old partition(s) will remain in use.  You should reboot now before making further changes."
            )?;
            return Ok(false);
        }
    }
    if let Some(kind) = other.filter(|_| summary) {
        return Err(unread(kind));
    }
    if summary {
        out.write_all(std::fs::canonicalize(path)?.as_os_str().as_bytes())?;
        let kind = match &table {
            Some(table) => table.scheme.parted_name(),
            // Without a table, a file system is one partition over the whole disk.
            None if is_loop => "loop",
            None => "msdos",
        };
        write!(out, ": {kind} partitions")?;
        let Some(mut table) = table else {
            writeln!(out, "{}", if kind == "loop" { " 1" } else { "" })?;
            return Ok(true);
        };
        table.show_files();
        // The partitions in another one, in brackets behind it.
        let inner = || {
            let all = table.parts().filter(|(i, _)| table.part(i - 1) == Part::Logical);
            let all: Vec<_> = all.map(|(i, _)| i.to_string()).collect();
            format!(" <{}>", all.join(" "))
        };

        // A protective entry covers the disk, and one of type 0 is empty.
        let is_empty = |p: &bu_part::Partition| table.is_dos() && matches!(p.kind.as_str(), "0" | "ee");
        let mut all: Vec<_> = table.parts().filter(|(i, p)| !is_empty(p) && table.part(i - 1) != Part::Logical).collect();
        // They are shown in the order of the disk. The extended one of an Atari has no slot.
        let outer = table.xgm().map(|p| (0, p));
        all.extend(outer);
        all.sort_by_key(|(_, p)| p.start);
        for (i, p) in all {
            if i == 0 {
                write!(out, " 0{}", inner())?;
                continue;
            }
            // The one that stands for the whole disk has no number of its own.
            if table.scheme != Scheme::Bsd && table.stands_for_all(i - 1, p) {
                continue;
            }
            write!(out, " {i}")?;
            if table.part(i - 1) == Part::Extended && !(table.is_dos() && table.records.is_empty()) {
                write!(out, "{}", inner())?;
            }
        }
        writeln!(out)?;
    }
    Ok(true)
}
fn run(p: &Parsed<'_>, out: &mut impl Write) -> io::Result<u8> {
    let summary = p.options.iter().any(|o| o.name == "summary");
    let dry = p.options.iter().any(|o| o.name == "dry-run");
    let root = Path::new("/");
    let mut paths: Vec<_> = p.operands.iter().map(std::path::PathBuf::from).collect();
    if paths.is_empty() {
        bu_probe::need_devices()?;
        for dev in bu_probe::devices::list(root)? {
            if root
                .join("sys/class/block")
                .join(&dev.name)
                .join("partition")
                .exists()
            {
                continue;
            }
            // One without a node, as in a container, cannot be asked for.
            let path = dev.path(root);
            if path.exists() {
                paths.push(path);
            }
        }
    }
    let mut failed = false;
    for path in paths {
        // The reference reports a device it cannot stat in its own form.
        if let Err(e) = std::fs::metadata(&path) {
            failed = true;
            io::stderr().write_all(
                &[
                    b"Error: Could not stat device " as &[u8],
                    path.as_os_str().as_bytes(),
                    b" - ",
                    bu_diag::file_error(&e).as_bytes(),
                    b".\n",
                ]
                .concat(),
            )?;
            continue;
        }
        match inspect(path.as_os_str(), summary, dry, out) {
            Ok(fine) => failed |= !fine,
            Err(e) => {
                failed = true;
                Diagnostics("partprobe").operand(path, bu_diag::file_error(&e));
            }
        }
    }
    Ok(u8::from(failed))
}
