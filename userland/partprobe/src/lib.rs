#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Seek, Write},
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
/// The kind of a table that is neither DOS nor GPT, by the bytes that mark it. All but those of
/// atari, which parted writes itself, are the numbers that the formats have for that.
fn other_kind(f: &mut File) -> io::Result<Option<&'static str>> {
    let mut start = Vec::new();
    f.rewind()?;
    f.take(16 * 512).read_to_end(&mut start)?;
    let has = |at: usize, bytes: &[u8]| start.get(at..at + bytes.len()) == Some(bytes);
    let amiga = (0..16).any(|n| has(n * 512, b"RDSK"));
    let marks = [
        ("bsd", has(64, &[0x57, 0x45, 0x56, 0x82])),
        ("mac", has(0, b"ER") && has(512, b"PM")),
        ("amiga", amiga),
        ("sun", has(508, &[0xda, 0xbe])),
        ("dvh", has(0, &[0x0b, 0xe5, 0xa9, 0x41])),
        ("atari", has(455, b"PARTEDATARI")),
        ("pc98", has(4, b"IPL1") && has(510, &[85, 170])),
    ];
    Ok(marks.iter().find(|mark| mark.1).map(|mark| mark.0))
}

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
    // The kernel can read a table that counts in larger sectors, but we cannot.
    let small = bu_probe::sector(&f)? == 512;
    let table = match small {
        true => bu_part::Table::load(&mut f)?,
        false => None,
    };
    // That of a PC-98 ends as a DOS table does.
    let other = other_kind(&mut f)?.filter(|kind| table.is_none() || *kind == "pc98");
    let unread = |kind| {
        let text = format!("the disk has a partition table of the kind {kind}, which is not supported");
        io::Error::other(text)
    };
    let table = table.filter(|_| other.is_none());
    if let Some(table) = &table {
        table.readable()?;
    }
    let problems = table.iter().flat_map(|t| match t.gpt {
        true => Vec::new(),
        false => t.problems(),
    });
    if let Some(problem) = problems.into_iter().next() {
        return Err(io::Error::other(problem));
    }
    if let Some(t) = table.as_ref().filter(|t| t.gpt) {
        for note in t.notes.iter().filter(|note| note.contains("corrupt")) {
            writeln!(bu_sys::messages(), "Error: {note}")?;
        }
        if t.displaced {
            let more = f.seek(io::SeekFrom::End(0))? / 512 - t.sectors as u64;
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
                Some(table) => table.inform(&f)?,
                None if !small => {
                    return Err(io::Error::other(
                        "a disk in use can only be refreshed with sectors of 512 bytes",
                    ))
                }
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
    if summary && !small {
        return Err(io::Error::other("the summary needs sectors of 512 bytes"));
    }
    if let Some(kind) = other.filter(|_| summary) {
        return Err(unread(kind));
    }
    if summary {
        out.write_all(std::fs::canonicalize(path)?.as_os_str().as_bytes())?;
        let kind = match &table {
            Some(table) if table.gpt => "gpt",
            // Without a table, a file system is one partition over the whole disk.
            None if is_loop(&mut f)? => "loop",
            _ => "msdos",
        };
        write!(out, ": {kind} partitions")?;
        let Some(table) = table else {
            writeln!(out, "{}", if kind == "loop" { " 1" } else { "" })?;
            return Ok(true);
        };
        // A protective entry covers the disk, and one of type 0 is empty.
        let shown = |&(i, p): &(usize, &bu_part::Partition)| {
            table.gpt || i <= 4 && !matches!(p.kind.as_str(), "0" | "ee")
        };
        for (i, p) in table.parts().filter(shown) {
            write!(out, " {i}")?;
            if table.gpt || !p.extended() || table.records.is_empty() {
                continue;
            }
            let logical: Vec<_> = (5..=table.slots.len()).map(|i| i.to_string()).collect();
            write!(out, " <{}>", logical.join(" "))?;
        }
        writeln!(out)?;
    }
    Ok(true)
}
/// Whether this disk is one partition as a whole, by the file system on it, or by the text that
/// parted leaves there.
fn is_loop(f: &mut File) -> io::Result<bool> {
    let mut start = Vec::new();
    f.rewind()?;
    f.take(22).read_to_end(&mut start)?;
    Ok(start == b"GNU Parted Loopback 0\0" || bu_probe::identify(f)?.iter().any(|s| !s.partition))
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

/// The marks in tables that parted 3.6 made.
#[test]
fn tables_of_other_kinds_have_their_names() {
    let path = std::env::temp_dir().join(format!("partprobe-kinds-{}", std::process::id()));
    let with = |marks: &[(usize, &[u8])]| {
        let mut disk = vec![0; 16384];
        for (at, bytes) in marks {
            disk[*at..*at + bytes.len()].copy_from_slice(bytes);
        }
        std::fs::write(&path, disk).unwrap();
        let mut f = File::open(&path).unwrap();
        (other_kind(&mut f).unwrap(), is_loop(&mut f).unwrap())
    };
    let end: (usize, &[u8]) = (510, &[85, 170]);
    let bsd: (usize, &[u8]) = (64, &[0x57, 0x45, 0x56, 0x82]);
    assert_eq!(with(&[]), (None, false));
    assert_eq!(with(&[end]), (None, false));
    assert_eq!(with(&[(0, b"GNU Parted Loopback 0")]), (None, true));
    assert_eq!(with(&[bsd]).0, Some("bsd"));
    assert_eq!(with(&[(0, b"ER"), (512, b"PM")]).0, Some("mac"));
    assert_eq!(with(&[(0, b"ER")]).0, None);
    assert_eq!(with(&[(1024, b"RDSK")]).0, Some("amiga"));
    assert_eq!(with(&[(16 * 512, b"RDSK")]).0, None);
    assert_eq!(with(&[(508, &[0xda, 0xbe])]).0, Some("sun"));
    assert_eq!(with(&[(0, &[0x0b, 0xe5, 0xa9, 0x41])]).0, Some("dvh"));
    assert_eq!(with(&[(455, b"PARTEDATARI")]).0, Some("atari"));
    assert_eq!(with(&[(4, b"IPL1"), end]).0, Some("pc98"));
    std::fs::remove_file(&path).unwrap();
}
