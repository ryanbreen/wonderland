//! blockdev(8): ask the kernel about block devices, and change their settings. The
//! commands work in order, and each counts for all devices that follow them.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_sys::disk::Block;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::FileTypeExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "Usage: blockdev [-v|-q] COMMAND ... DEVICE ...
       blockdev --report [DEVICE ...]
       blockdev -h|-V
Ask the kernel about block devices, or change their settings.
  -q               Print only values, as without -v
  -v               Say what each value is, and what each change came to
  --report         Show the settings of the devices in a table
  -h, --help       Show this guide
  -V, --version    Show the version

Commands:
  --getsz          Size in units of 512 bytes, also of a plain file
  --getsize64      Size in bytes
  --getsize        Size in units of 512 bytes, in an older way
  --getss          Bytes in a logical sector
  --getpbsz        Bytes in a physical sector
  --getbsz         Bytes in a block of the kernel's cache
  --setbsz BYTES   Set that for as long as this command has the device open
  --getra          Sectors that are read ahead
  --setra SECTORS  Set that
  --getfra         The same for a file system
  --setfra SECTORS Set that
  --getro          1 when the device is read-only, and otherwise 0
  --setro          Make the device read-only
  --setrw          Make it writable again
  --getiomin       Bytes of the smallest good request
  --getioopt       Bytes of the best request, or 0
  --getalignoff    Bytes that the alignment is off by
  --getmaxsect     Sectors in the largest request
  --getdiscardzeroes  1 when discarded blocks read as zeros
  --getdiskseq     Number of this disk among all since the start
  --getzonesz      Sectors in a zone, or 0
  --flushbufs      Write out and drop what is cached
  --rereadpt       Read the partition table again
";

/// What a command does with its request.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Read,
    /// Send this.
    Set(i32),
    /// Send the number that follows the command.
    Take,
    /// The size over 512, which a plain file has too.
    Sectors,
}
use Act::{Read, Sectors, Set, Take};

struct Command {
    name: &'static str,
    /// What -v calls it.
    title: &'static str,
    label: &'static str,
    request: Block,
    act: Act,
}

const fn command(
    name: &'static str,
    label: &'static str,
    request: Block,
    act: Act,
    title: &'static str,
) -> Command {
    Command {
        name,
        title,
        label,
        request,
        act,
    }
}

#[rustfmt::skip]
const COMMANDS: &[Command] = &[
    command("--setro", "BLKROSET", Block::SetReadOnly, Set(1), "set read-only"),
    command("--setrw", "BLKROSET", Block::SetReadOnly, Set(0), "set read-write"),
    command("--getro", "BLKROGET", Block::ReadOnly, Read, "get read-only"),
    command("--getdiscardzeroes", "BLKDISCARDZEROES", Block::DiscardZeroes, Read, "get discard zeroes support status"),
    command("--getdiskseq", "BLKGETDISKSEQ", Block::Sequence, Read, "get disk sequence number"),
    command("--getss", "BLKSSZGET", Block::Sector, Read, "get logical block (sector) size"),
    command("--getpbsz", "BLKPBSZGET", Block::PhysicalSector, Read, "get physical block (sector) size"),
    command("--getiomin", "BLKIOMIN", Block::LeastRequest, Read, "get minimum I/O size"),
    command("--getioopt", "BLKIOOPT", Block::BestRequest, Read, "get optimal I/O size"),
    command("--getalignoff", "BLKALIGNOFF", Block::Misalignment, Read, "get alignment offset in bytes"),
    command("--getmaxsect", "BLKSECTGET", Block::MostSectors, Read, "get max sectors per request"),
    command("--getbsz", "BLKBSZGET", Block::BlockSize, Read, "get blocksize"),
    command("--setbsz", "BLKBSZSET", Block::SetBlockSize, Take, "set blocksize on file descriptor opening the block device"),
    command("--getsize", "BLKGETSIZE", Block::Sectors, Read, "get 32-bit sector count (deprecated, use --getsz)"),
    command("--getsize64", "BLKGETSIZE64", Block::Size, Read, "get size in bytes"),
    command("--getsz", "BLKGETSIZE64", Block::Size, Sectors, "get size in 512-byte sectors"),
    command("--setra", "BLKRASET", Block::SetReadAhead, Take, "set readahead"),
    command("--getra", "BLKRAGET", Block::ReadAhead, Read, "get readahead"),
    command("--setfra", "BLKFRASET", Block::SetFileReadAhead, Take, "set filesystem readahead"),
    command("--getfra", "BLKFRAGET", Block::FileReadAhead, Read, "get filesystem readahead"),
    command("--flushbufs", "BLKFLSBUF", Block::Flush, Set(0), "flush buffers"),
    command("--rereadpt", "BLKRRPART", Block::Reread, Set(0), "reread partition table"),
    command("--getzonesz", "BLKGETZONESZ", Block::Zone, Read, "get zone size"),
];

/// Lines on standard error after this command's name, in bytes for the names of files.
fn complain(parts: &[&[u8]]) {
    let _ = io::stderr().write_all(&[b"blockdev: ", &parts.concat()[..], b"\n"].concat());
}

fn cannot_open(path: &OsStr, error: &io::Error) {
    let reason = bu_diag::file_error(error);
    complain(&[b"cannot open ", path.as_bytes(), b": ", reason.as_bytes()]);
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("blockdev");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let Some(first) = args.first() else {
        return diag.usage("not enough arguments", 1);
    };
    let mut out = bu_sys::stdout();
    let done = match first.as_bytes() {
        b"-h" | b"--help" => return diag.help(HELP, 0),
        b"-V" | b"--version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
        b"--report" => report(&args[1..], &mut out),
        _ => {
            let mut start = 0;
            while let Some(arg) = args.get(start).filter(|a| a.as_bytes().starts_with(b"-")) {
                let takes = |c: &Command| c.act == Take && *arg == c.name;
                start += 1 + usize::from(COMMANDS.iter().any(takes));
                if arg == "--" {
                    break;
                }
            }
            if start >= args.len() {
                return diag.usage("no device specified", 1);
            }
            let (commands, devices) = args.split_at(start);
            let plan = plan(commands);
            devices.iter().try_fold(0, |status, device| {
                if status != 0 {
                    return Ok(status);
                }
                match File::open(device) {
                    Ok(file) => run(&plan, &file, &mut out),
                    Err(e) => {
                        cannot_open(device, &e);
                        Ok(1)
                    }
                }
            })
        }
    };
    let status = done.as_ref().copied().unwrap_or(1);
    let written = done.and_then(|_| out.flush());
    let failed = |e: io::Error| io::Error::new(e.kind(), bu_diag::write_error(&e));
    diag.finish(written.map_err(failed), status)
}

/// Whether a request that a kernel or a file does not know was the matter.
fn reason(error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::Unsupported {
        return "Inappropriate ioctl for device".into();
    }
    bu_diag::file_error(error)
}

struct Step {
    command: &'static Command,
    number: i32,
    verbose: bool,
}

/// What is wrong with the commands.
enum Wrong {
    Unknown(OsString),
    Number(OsString, &'static str),
}

/// Read all the commands, so that a wrong one is found before the device changes.
fn plan(commands: &[OsString]) -> Result<Vec<Step>, Wrong> {
    let mut steps = Vec::new();
    let mut verbose = false;
    let mut args = commands.iter();
    while let Some(arg) = args.next() {
        match arg.as_bytes() {
            b"-v" => verbose = true,
            b"-q" => verbose = false,
            b"--" => {}
            name => {
                let Some(command) = COMMANDS.iter().find(|c| c.name.as_bytes() == name) else {
                    return Err(Wrong::Unknown(arg.clone()));
                };
                let number = match command.act {
                    Set(n) => n,
                    Take => number(args.next().map_or(OsStr::new(""), OsString::as_os_str))?,
                    Read | Sectors => 0,
                };
                steps.push(Step {
                    command,
                    number,
                    verbose,
                });
            }
        }
    }
    Ok(steps)
}

/// The commands for one device. The first that fails ends it.
fn run(plan: &Result<Vec<Step>, Wrong>, file: &File, out: &mut impl Write) -> io::Result<u8> {
    match plan {
        Ok(steps) => {
            for step in steps {
                if !one(step.command, step.number, step.verbose, file, out)? {
                    return Ok(1);
                }
            }
            return Ok(0);
        }
        Err(Wrong::Unknown(name)) => {
            let name = name.to_string_lossy();
            Diagnostics("blockdev").usage(format!("Unknown command: {name}"), 1);
        }
        Err(Wrong::Number(text, why)) => {
            let what = b"failed to parse command argument: '";
            complain(&[what, text.as_bytes(), b"'", why.as_bytes()]);
        }
    }
    Ok(1)
}

fn number(text: &OsStr) -> Result<i32, Wrong> {
    let bytes = text.as_bytes();
    let wrong = |why| Err(Wrong::Number(text.into(), why));
    let digits = bytes.trim_ascii_start();
    let digits = match digits {
        [b'+' | b'-', rest @ ..] => rest,
        rest => rest,
    };
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return wrong("");
    }
    let text = String::from_utf8_lossy(bytes.trim_ascii_start());
    match text.parse() {
        Ok(n) => Ok(n),
        Err(_) => wrong(": Numerical result out of range"),
    }
}

/// Do one command, and say whether it went well.
fn one(
    command: &Command,
    number: i32,
    verbose: bool,
    file: &File,
    out: &mut impl Write,
) -> io::Result<bool> {
    let known = file.metadata()?;
    let block = known.file_type().is_block_device();
    let result = if block {
        command.request.send(file.as_fd(), number)
    } else if command.act == Sectors && known.is_file() {
        Ok(known.len() as i64)
    } else {
        Err(io::ErrorKind::Unsupported.into())
    };
    let title = command.title;
    match (result, command.act) {
        (Ok(value), Read | Sectors) => {
            if verbose {
                write!(out, "{title}: ")?;
            }
            let unit = if command.act == Sectors { 512 } else { 1 };
            writeln!(out, "{}", value / unit)?;
        }
        (Ok(_), Set(_) | Take) => {
            if verbose {
                writeln!(out, "{title} succeeded.")?;
            }
        }
        (Err(_), Sectors) => {
            complain(&[b"could not get device size"]);
            return Ok(false);
        }
        (Err(e), _) => {
            let label = command.label.as_bytes();
            complain(&[b"ioctl error on ", label, b": ", reason(&e).as_bytes()]);
            if verbose {
                writeln!(out, "{title} failed.")?;
            }
            return Ok(false);
        }
    }
    Ok(true)
}

/// The table of the devices given, or of all in /proc/partitions.
fn report(devices: &[OsString], out: &mut impl Write) -> io::Result<u8> {
    writeln!(
        out,
        "RO    RA   SSZ   BSZ        StartSec            Size   Device"
    )?;
    let all = devices.is_empty();
    let mut status = 0;
    let mut paths: Vec<_> = devices.iter().map(PathBuf::from).collect();
    if all {
        let root = Path::new("/");
        match bu_probe::devices::list(root) {
            Ok(known) => paths = known.iter().map(|d| d.path(root)).collect(),
            Err(e) => {
                cannot_open(OsStr::new("/proc/partitions"), &e);
                status = 1;
            }
        }
    }
    for path in paths {
        let name = path.as_os_str();
        match File::open(&path) {
            Ok(file) => {
                let block = file.metadata()?.file_type().is_block_device();
                if !block || row(&path, &file, out).is_err() {
                    complain(&[b"ioctl error on ", name.as_bytes()]);
                    status = 1;
                }
            }
            // The kernel lists devices, such as drives without a disk, that cannot be opened.
            Err(_) if all => status = 1,
            Err(e) => {
                cannot_open(name, &e);
                status = 1;
            }
        }
    }
    Ok(status)
}

/// The first sector of a partition. A whole disk has a directory in sysfs without one.
fn start(name: &OsStr) -> String {
    let dir = Path::new("/sys/class/block").join(name);
    let text = bu_probe::devices::read(&dir.join("start"), 64).ok();
    match text.and_then(|text| bu_probe::devices::number(&text).ok()) {
        Some(start) => start.to_string(),
        None if dir.exists() => "0".into(),
        None => "-".into(),
    }
}

fn row(path: &Path, file: &File, out: &mut impl Write) -> io::Result<()> {
    let ask = |request: Block| request.send(file.as_fd(), 0);
    let size = ask(Block::Size)?;
    let sector = ask(Block::Sector)?;
    let shown = |request| ask(request).map_or_else(|_| "-".into(), |v| v.to_string());
    let access = match ask(Block::ReadOnly) {
        Ok(0) => "rw",
        Ok(_) => "ro",
        Err(_) => "--",
    };
    let start = path
        .file_name()
        .map_or_else(|| "-".into(), |name| start(name));
    write!(
        out,
        "{access} {:>5} {sector:>5} {:>5} {start:>15} {size:>15}   ",
        shown(Block::ReadAhead),
        shown(Block::BlockSize),
    )?;
    out.write_all(path.as_os_str().as_bytes())?;
    writeln!(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device must not turn read-only when a later command is wrong.
    #[test]
    fn a_wrong_command_is_found_before_the_first_runs() {
        let plan = |line: &str| plan(&line.split(' ').map(OsString::from).collect::<Vec<_>>());
        assert!(matches!(plan("--setro --getr0"), Err(Wrong::Unknown(name)) if name == "--getr0"));
        assert!(matches!(plan("--setro --setra 8k"), Err(Wrong::Number(..))));
        assert!(plan("--setro -v --setra 8")
            .is_ok_and(|steps| steps.len() == 2 && steps[1].number == 8));
    }
}
