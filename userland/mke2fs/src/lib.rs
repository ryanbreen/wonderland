#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::OsString,
    io::{self, Error, Result, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};
const HELP: &str = "Usage: mke2fs [OPTIONS] IMAGE [SIZE]
Create an ext2 filesystem on a block device or in an image file. An image that
does not exist is made when SIZE is given.
  -t ext2     Select the filesystem type
  -b BYTES    Use blocks of 1024, 2048, or 4096 bytes
  -c          Read every block first, and stop when one is bad
  -e ACTION   On an error, continue, remount-ro, or panic
  -F          Do not ask before replacing what is there
  -I 128      Set the inode size, which can only be 128
  -i BYTES    Make one inode for this many bytes
  -L LABEL    Store up to 16 bytes of the volume name
  -M DIR      Record DIR as the last mount point
  -m PERCENT  Reserve this share of blocks (default 5)
  -N COUNT    Request this many inodes, rounded up by group
  -n          Show the layout without writing
  -o SYSTEM   Record linux, hurd, masix, freebsd, or lites as the creator
  -q          Suppress progress output
  -T LIST     Usage: default, small, floppy, news, largefile, or largefile4
  -U UUID     Use this UUID, or random, time, or clear
  -v          Show more of the layout
  --help      Show this guide
  -V, --version  Show the package version
";
const OPTIONS: &[Spec] = &[
    Spec::new("t", Some('t'), Arg::Required),
    Spec::new("L", Some('L'), Arg::Required),
    Spec::new("m", Some('m'), Arg::Required),
    Spec::new("b", Some('b'), Arg::Required),
    Spec::new("N", Some('N'), Arg::Required),
    Spec::new("c", Some('c'), Arg::Flag),
    Spec::new("e", Some('e'), Arg::Required),
    Spec::new("F", Some('F'), Arg::Flag),
    Spec::new("I", Some('I'), Arg::Required),
    Spec::new("i", Some('i'), Arg::Required),
    Spec::new("M", Some('M'), Arg::Required),
    Spec::new("n", Some('n'), Arg::Flag),
    Spec::new("o", Some('o'), Arg::Required),
    Spec::new("q", Some('q'), Arg::Flag),
    Spec::new("T", Some('T'), Arg::Required),
    Spec::new("U", Some('U'), Arg::Required),
    Spec::new("v", Some('v'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
/// The systems that a superblock names as its creator, by number.
const CREATORS: [&str; 5] = ["linux", "hurd", "masix", "freebsd", "lites"];
/// Usage types: the block size, or 0 for the default, and bytes per inode.
const USAGES: [(&str, usize, usize); 8] = [
    ("default", 0, 16384),
    ("small", 1024, 4096),
    ("floppy", 1024, 8192),
    ("big", 0, 32768),
    ("huge", 0, 65536),
    ("news", 0, 4096),
    ("largefile", 0, 1 << 20),
    ("largefile4", 0, 1 << 22),
];
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_with_args(env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(version: &str, mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let prog = argv.next().unwrap_or_default();
    let name = Path::new(&prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("mke2fs");
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    if parsed.options.iter().any(|o| o.name == "version") {
        return diag.version(version, 0);
    }
    if parsed.options.iter().any(|o| o.name == "help") {
        return diag.help(HELP, 0);
    }
    let mut out = io::stdout().lock();
    match run(&parsed, &mut out, name).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(bu_diag::file_error(&e), 1),
    }
}

/// A number of blocks, or of bytes when a unit follows it.
fn length(s: &str, block: usize) -> Option<usize> {
    let (digits, unit) = match s.as_bytes().last()?.to_ascii_lowercase() {
        b'k' => (&s[..s.len() - 1], 1 << 10),
        b'm' => (&s[..s.len() - 1], 1 << 20),
        b'g' => (&s[..s.len() - 1], 1 << 30),
        b's' => (&s[..s.len() - 1], 512),
        _ => (s, block),
    };
    digits.parse::<usize>().ok()?.checked_mul(unit)
}

/// Read every block, as -c asks. The bad block list of the reference is not
/// made: a device with a bad block is refused.
fn scan(file: &mut std::fs::File, bytes: usize) -> Result<()> {
    use std::os::unix::fs::FileExt;
    let mut buffer = vec![0; 1 << 20];
    let mut at = 0;
    while at < bytes {
        let n = buffer.len().min(bytes - at);
        file.read_exact_at(&mut buffer[..n], at as u64)
            .map_err(|e| {
                let reason = bu_diag::file_error(&e);
                Error::other(format!(
                    "bad block between bytes {at} and {}: {reason}",
                    at + n
                ))
            })?;
        at += n;
    }
    Ok(())
}

fn random_uuid() -> Result<bu_uuid::Uuid> {
    let mut random = [0; 16];
    if bu_sys::random_bytes(&mut random)? != 16 {
        return Err(Error::other("short random read"));
    }
    Ok(bu_uuid::Uuid::v4(random))
}

fn run(p: &Parsed<'_>, out: &mut impl Write, name: &str) -> Result<u8> {
    let has = |key: &str| p.options.iter().any(|o| o.name == key);
    let (quiet, dry, verbose) = (has("q"), has("n"), has("v"));
    let (mut size, mut count, mut percent, mut label) = (None, None, 5.0, &[][..]);
    let (mut ratio, mut errors, mut mounted) = (None, 1, &[][..]);
    let (mut uuid, mut creator, mut usage) = (None, None, None);
    for o in &p.options {
        let Some(value) = o.value else { continue };
        let s = value.to_str().unwrap_or_default();
        let complain = |parts: [&[u8]; 3]| -> Result<u8> {
            io::stderr().write_all(&[name.as_bytes(), b": ", &parts.concat(), b"\n"].concat())?;
            Ok(1)
        };
        let invalid = |what: &str| complain([what.as_bytes(), b" - ", value.as_bytes()]);
        match o.name {
            "t" => {
                if s != "ext2" {
                    return Err(Error::other("only ext2 images are supported"));
                }
            }
            "L" => {
                label = value.as_bytes();
                if label.len() > 16 {
                    label = &label[..16];
                    let start = b"Warning: label too long; will be truncated to '";
                    io::stderr().write_all(&[start, label, b"'\n\n"].concat())?;
                }
            }
            "M" => mounted = value.as_bytes(),
            "m" => {
                percent = s.parse().unwrap_or(f64::NAN);
                if !(0.0..=50.0).contains(&percent) {
                    return invalid("invalid reserved blocks percent");
                }
            }
            "b" => {
                size = s.parse().ok();
                if !matches!(size, Some(1024 | 2048 | 4096)) {
                    return invalid("invalid block size");
                }
            }
            "N" => {
                count = s.parse().ok();
                if matches!(count, None | Some(0)) {
                    return invalid("bad num inodes");
                }
            }
            "i" => {
                ratio = s.parse().ok().filter(|n| (1024..=1 << 26).contains(n));
                if ratio.is_none() {
                    let most = b" (min 1024/max 67108864)";
                    return complain([b"invalid inode ratio ", value.as_bytes(), most]);
                }
            }
            "I" => match s.parse::<usize>() {
                Ok(128) => {}
                Ok(n @ (256 | 512 | 1024)) => {
                    let text = format!("inodes of {n} bytes are not supported, only of 128");
                    return Err(Error::other(text));
                }
                _ => {
                    let most = b" (min 128/max 1024)";
                    return complain([b"invalid inode size ", value.as_bytes(), most]);
                }
            },
            "e" => {
                let known = ["continue", "remount-ro", "panic"];
                match known.iter().position(|&k| k == s) {
                    Some(i) => errors = i + 1,
                    None => return invalid("bad error behavior"),
                }
            }
            "o" => {
                let known = CREATORS.iter().position(|k| k.eq_ignore_ascii_case(s));
                creator = known.or_else(|| s.parse().ok());
                if creator.is_none() {
                    return invalid("unknown os");
                }
            }
            "T" => {
                // The last type that sets a value counts.
                let (mut block, mut bytes) = (0, 16384);
                for word in s.split(',') {
                    match USAGES.iter().find(|u| u.0 == word) {
                        Some(&(_, b, r)) => {
                            block = if b > 0 || word == "default" { b } else { 0 };
                            bytes = r;
                        }
                        None => writeln!(
                            io::stderr(),
                            "\nWarning: the fs_type {word} is not defined in mke2fs.conf\n"
                        )?,
                    }
                }
                usage = Some((if block > 0 { block } else { 4096 }, bytes));
            }
            "U" => {
                uuid = match s {
                    "random" => None,
                    "clear" | "null" => Some(bu_uuid::Uuid([0; 16])),
                    // A random one is unique too, and does not reveal the
                    // hardware address that a time-based one holds.
                    "time" => None,
                    _ => match bu_uuid::Uuid::parse(value.as_bytes()) {
                        Some(id) => Some(id),
                        None => {
                            return complain([b"could not parse UUID: ", value.as_bytes(), b""])
                        }
                    },
                }
            }
            _ => unreachable!(),
        }
    }
    let (path, blocks) = match p.operands.as_slice() {
        [path] => (*path, None),
        [path, blocks] => (*path, Some(*blocks)),
        [] => return Err(Error::other("missing image")),
        _ => return Err(Error::other("extra operand")),
    };
    if !quiet {
        writeln!(io::stderr(), "mke2fs 1.47.2 (1-Jan-2025)")?;
    }
    let image = Path::new(path);
    let asked = match blocks {
        None => None,
        Some(text) => match length(text.to_str().unwrap_or_default(), size.unwrap_or(1024)) {
            Some(n) => Some(n),
            None => {
                let line = [
                    name.as_bytes(),
                    b": invalid blocks '",
                    text.as_bytes(),
                    b"' on device '",
                    path.as_bytes(),
                    b"'\n",
                ];
                io::stderr().write_all(&line.concat())?;
                return Ok(1);
            }
        },
    };
    let absent = matches!(std::fs::symlink_metadata(image),
        Err(e) if e.kind() == io::ErrorKind::NotFound);
    if absent {
        if asked.is_none() {
            let line = [
                b"The file ".as_slice(),
                path.as_bytes(),
                b" does not exist and no size was specified.\n",
            ];
            io::stderr().write_all(&line.concat())?;
            return Ok(1);
        }
        if dry {
            // The reference makes no file for a trial either, and then has
            // nothing to look at (case dry-absent).
            writeln!(
                io::stderr(),
                "{name}: No such file or directory while trying to determine hardware sector size"
            )?;
            return Ok(1);
        }
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(image)?;
        if !quiet {
            out.write_all(&[b"Creating regular file ", path.as_bytes(), b"\n"].concat())?;
        }
    }
    if !dry && bu_probe::refuse_in_use(None, image, "will not make a filesystem here!")? {
        return Ok(1);
    }
    let mut file = bu_probe::image(image, !dry)?;
    let there = bu_probe::size(&file)? as usize;
    let bytes = asked.unwrap_or(there);
    let (block, each) = usage.unwrap_or(match bytes {
        n if n < 3 << 20 => (1024, 8192),
        n if n < 512 << 20 => (1024, 4096),
        _ => (4096, 16384),
    });
    let size = size.unwrap_or(block);
    use std::io::IsTerminal;
    let ask = !has("F") && !dry && io::stdin().is_terminal();
    if ask && describe_contents(out, &mut file, path)? {
        write!(out, "Proceed anyway? (y,N) ")?;
        out.flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
            writeln!(out)?;
            return Ok(1);
        }
    }
    let uuid = match uuid {
        Some(id) => id,
        None => random_uuid()?,
    };
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(Error::other)?
        .as_secs() as usize;
    let layout = |dry| bu_ext2::Format {
        size,
        blocks: bytes / size,
        count,
        ratio: ratio.unwrap_or(each),
        errors,
        creator: creator.unwrap_or(0),
        mounted,
        dry,
        percent,
        label,
        uuid,
        time,
    };
    // Work the layout out first, so that a bad one changes nothing.
    let stats = bu_ext2::format(&mut file, layout(true))?;
    if bytes > there && !dry {
        if !file.metadata()?.is_file() {
            return Err(Error::other("the size is larger than the device"));
        }
        file.set_len(bytes as u64)?;
    }
    if !quiet || dry {
        describe(out, &stats, &layout(true), verbose)?;
        out.flush()?;
    }
    if dry {
        return Ok(0);
    }
    if has("c") {
        scan(&mut file, bytes)?;
    }
    // The question and the scan take time, in which the image can be mounted.
    if let Some(how) = bu_probe::image_in_use(&file)? {
        let how = how.text().as_bytes();
        let line = [
            path.as_bytes(),
            b" ",
            how,
            b"; will not make a filesystem here!\n",
        ];
        io::stderr().write_all(&line.concat())?;
        return Ok(1);
    }
    bu_ext2::format(&mut file, layout(false))?;
    if !quiet {
        writeln!(
            out,
            "Allocating group tables: done\nWriting inode tables: done\nWriting superblocks and filesystem accounting information: done\n"
        )?;
    }
    Ok(0)
}

/// Say what the device holds, and tell whether it holds anything known.
fn describe_contents(
    out: &mut impl Write,
    file: &mut std::fs::File,
    path: &std::ffi::OsStr,
) -> Result<bool> {
    let found = bu_probe::probe(file)?;
    let volume = match found.iter().find(|s| !s.partition) {
        Some(s) => Some((s.kind, s.label.as_slice())),
        None => unread(file)?.map(|kind| (kind, &b""[..])),
    };
    let path = path.as_bytes();
    if let Some((kind, label)) = volume {
        let kind = kind.as_bytes();
        out.write_all(&[path, b" contains a ", kind, b" file system"].concat())?;
        if !label.is_empty() {
            out.write_all(&[b" labelled '", label, b"'"].concat())?;
        }
        writeln!(out)?;
    } else if let Some(s) = found.first() {
        let kind = if s.kind == "dos" { "dos" } else { "gpt" };
        let what = format!("Found a {kind} partition table in ");
        io::stderr().write_all(&[what.as_bytes(), path, b"\n"].concat())?;
    }
    Ok(volume.is_some() || !found.is_empty())
}

/// The kinds that `bu_probe` does not read, by their magic numbers alone, which is
/// enough to ask before they are lost.
fn unread(file: &std::fs::File) -> Result<Option<&'static str>> {
    use std::os::unix::fs::FileExt;
    // ZFS keeps its uberblocks from 128 KiB up to 256 KiB.
    let mut start = vec![0; 256 << 10];
    let mut length = 0;
    while length < start.len() {
        match file.read_at(&mut start[length..], length as u64) {
            Ok(0) => break,
            Ok(n) => length += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let magic = |at: usize, bytes: &[u8]| start[at..].starts_with(bytes);
    let known: [(&str, usize, &[u8]); 9] = [
        // Apple's Technical Note TN1150, "HFS Plus Volume Format", and its "Apple
        // File System Reference".
        ("hfsplus", 1024, b"H+\0\x04"),
        ("hfsplus", 1024, b"HX\0\x05"),
        ("hfs", 1024, b"BD"),
        ("apfs", 32, b"NXSB"),
        // "JFS Layout", IBM.
        ("jfs", 0x8000, b"JFS1"),
        // Volumes that Debian 13's mkreiserfs, mkfs.nilfs2, and make-bcache wrote.
        ("reiserfs", 0x10034, b"ReIsEr"),
        ("nilfs2", 1030, b"44"),
        (
            "bcache",
            0x1018,
            b"\xc6\x85\x73\xf6\x4e\x1a\x45\xca\x82\x65\xf5\x7f\x48\xba\x6d\x81",
        ),
        // "BitLocker Drive Encryption (BDE) format": the boot sector's name.
        ("BitLocker", 3, b"-FVE-FS-"),
    ];
    if let Some(&(kind, ..)) = known.iter().find(|&&(_, at, bytes)| magic(at, bytes)) {
        return Ok(Some(kind));
    }
    // ECMA-167, 2/9: the volume recognition sequence is of 2048-byte descriptors, and
    // their names are one byte in.
    let udf = |i: usize| {
        [b"NSR02", b"NSR03"]
            .iter()
            .any(|name| magic(0x8001 + 2048 * i, *name))
    };
    if (0..16).any(udf) {
        return Ok(Some("udf"));
    }
    // "ZFS On-Disk Specification", Sun, 1.3: an uberblock's magic number, in the byte
    // order of the system that wrote it.
    let magic = |at: &[u8]| {
        matches!(
            at,
            [0x0c, 0xb1, 0xba, 0, 0, 0, 0, 0] | [0, 0, 0, 0, 0, 0xba, 0xb1, 0x0c]
        )
    };
    let zfs = (0x20000..start.len())
        .step_by(1024)
        .any(|at| magic(&start[at..at + 8]));
    Ok(zfs.then_some("zfs_member"))
}

fn describe(
    out: &mut impl Write,
    stats: &bu_ext2::Stats,
    f: &bu_ext2::Format<'_>,
    verbose: bool,
) -> Result<()> {
    let (first, per) = (usize::from(f.size == 1024), f.size * 8);
    if verbose {
        out.write_all(&[b"Filesystem label=", f.label, b"\n"].concat())?;
        let log = f.size.trailing_zeros() - 10;
        let system = match f.creator {
            0 => "Linux",
            1 => "Hurd",
            2 => "Masix",
            3 => "FreeBSD",
            4 => "Lites",
            _ => "(unknown os)",
        };
        writeln!(
            out,
            "OS type: {system}\nBlock size={0} (log={log})\nFragment size={0} (log={log})\n{1} inodes, {2} blocks\n{3} blocks ({4:.2}%) reserved for the super user\nFirst data block={first}\n{5} block group{6}\n{per} blocks per group, {per} fragments per group\n{7} inodes per group",
            f.size,
            stats.inodes,
            stats.blocks,
            stats.reserved,
            f.percent,
            stats.groups,
            if stats.groups == 1 { "" } else { "s" },
            stats.inodes / stats.groups,
        )?;
    } else {
        writeln!(
            out,
            "Creating filesystem with {} {}k blocks and {} inodes",
            stats.blocks,
            f.size / 1024,
            stats.inodes
        )?;
    }
    if stats.groups > 1 {
        if f.uuid.0 != [0; 16] {
            writeln!(out, "Filesystem UUID: {}", f.uuid)?;
        }
        // Every group has a copy of the superblock here.
        write!(out, "Superblock backups stored on blocks: ")?;
        let mut column = usize::MAX;
        for g in 1..stats.groups {
            let text = (first + g * per).to_string();
            if g > 1 {
                write!(out, ", ")?;
            }
            if column > 72 - text.len() {
                write!(out, "\n\t")?;
                column = 8;
            }
            write!(out, "{text}")?;
            column += text.len() + 2;
        }
        writeln!(out)?;
    }
    writeln!(out)
}

#[test]
fn what_is_not_read_is_known_by_its_magic_number() {
    let path = std::env::temp_dir().join(format!("mke2fs-unread-{}", std::process::id()));
    for (kind, at, bytes) in [
        ("udf", 0x8801, &b"NSR03"[..]),
        ("zfs_member", 0x20c00, b"\x0c\xb1\xba\0\0\0\0\0"),
        ("zfs_member", 0x3fc00, b"\0\0\0\0\0\xba\xb1\x0c"),
        ("reiserfs", 0x10034, b"ReIsEr2Fs"),
        ("BitLocker", 3, b"-FVE-FS-"),
    ] {
        let mut image = vec![0; at + bytes.len() + 100];
        std::fs::write(&path, &image).unwrap();
        assert_eq!(unread(&std::fs::File::open(&path).unwrap()).unwrap(), None);
        image[at..at + bytes.len()].copy_from_slice(bytes);
        std::fs::write(&path, &image).unwrap();
        let found = unread(&std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(found, Some(kind));
    }
    std::fs::remove_file(path).unwrap();
}
