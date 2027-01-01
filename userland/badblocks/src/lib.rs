//! badblocks(8): find the blocks of a disk or an image that do not keep their data.
#![forbid(unsafe_code)]
mod disk;
mod scan;

use bu_opt::Spec;
use disk::Disk;
use scan::{Pattern, Scan, Step};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fmt::Display,
    fs::{self, File, OpenOptions},
    io::{self, Error, Read, Result, Seek, SeekFrom, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

const HELP: &str = "Usage: badblocks [OPTIONS] DEVICE [LAST [FIRST]]
Test the blocks of a device or an image, and print the numbers of those that fail.
Blocks count from zero, and the test includes both FIRST and LAST.
  -n          write to each block, compare, and put back what was there
  -w          ERASE the blocks: write patterns to all of them, then compare
  -t VALUE    the pattern to look for or to write, or random
  -b BYTES    size of a block (1024)
  -c COUNT    how many blocks to test at once (64)
  -i LIST     leave out the blocks that this file lists
  -o LIST     write the numbers to this file
  -e COUNT    end a pass after this many bad blocks
  -p COUNT    test until this many passes in a row find nothing new
  -d PERCENT  after each read, wait for this share of the time that it took
  -S SEED     where random data begins
  -s          show the progress
  -v          say what is tested, and count the errors
  -B          read and write through the page cache
  -f          write to a device although it is mounted or in use
  -X          for a program that holds the device as standard input";

const USAGE: &str = "\
Usage: badblocks [-b block_size] [-i input_file] [-o output_file] [-svwnfBX]
       [-c blocks_at_once] [-d delay_factor_between_reads] [-e max_bad_blocks]
       [-p num_passes] [-t test_pattern [-t test_pattern [...]]]
       device [last_block [first_block]]";

const OPTIONS: &[Spec] = &[
    Spec::short_only("s", 's'),
    Spec::short_only("v", 'v'),
    Spec::short_only("n", 'n'),
    Spec::short_only("w", 'w'),
    Spec::short_only("f", 'f'),
    Spec::short_only("B", 'B'),
    Spec::short_only("X", 'X'),
    Spec::short_value("b", 'b'),
    Spec::short_value("c", 'c'),
    Spec::short_value("d", 'd'),
    Spec::short_value("e", 'e'),
    Spec::short_value("i", 'i'),
    Spec::short_value("o", 'o'),
    Spec::short_value("p", 'p'),
    Spec::short_value("S", 'S'),
    Spec::short_value("t", 't'),
];

/// The largest block that Debian's takes as well.
const LARGEST: u32 = 16 << 20;
const MOST_BAD: u32 = (1 << 30) - 1;

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    match run(&argv.skip(1).collect::<Vec<_>>(), &mut bu_sys::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if !e.get_ref().is_some_and(|r| r.is::<Reported>()) {
                let _ = writeln!(io::stderr(), "badblocks: {}", bu_diag::file_error(&e));
            }
            ExitCode::FAILURE
        }
    }
}

/// The disk is in use, or the arguments are wrong, and the user has been told.
#[derive(Debug)]
struct Reported;
impl Display for Reported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the reason has been given")
    }
}
impl std::error::Error for Reported {}

/// A number of 32 bits in the notation of C: decimal, octal after 0, and hexadecimal
/// after 0x.
fn number(what: &str, arg: &OsStr) -> Result<u32> {
    let text = arg.to_string_lossy();
    let invalid = || Error::other(format!("invalid {what} - {text}"));
    let digits = text.trim_start();
    let digits = digits.strip_prefix('+').unwrap_or(digits);
    let hex = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"));
    let (digits, radix) = match hex {
        Some(hex) => (hex, 16),
        None if digits.len() > 1 && digits.starts_with('0') => (&digits[1..], 8),
        None => (digits, 10),
    };
    // A sign has no place here, although from_str_radix would take one.
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return Err(invalid());
    }
    u32::from_str_radix(digits, radix)
        .map_err(|_| Error::other(format!("{what} too large - {text}")))
}

/// Name the file that a failure is about.
fn opening(path: &OsStr) -> impl Fn(Error) -> Error + '_ {
    let doing = "while trying to open";
    move |e| {
        let text = bu_diag::file_error(&e);
        Error::other(format!("{text} {doing} {}", path.to_string_lossy()))
    }
}

/// Open the file for the list of bad blocks. It may be a terminal or another character
/// device, but not a disk, and never what is tested, nor another image behind a loop device.
fn output(path: &OsStr, disk: &File) -> Result<File> {
    // A new file holds nothing that could be lost.
    if let Ok(file) = File::create_new(path) {
        return Ok(file);
    }
    let refuse = |meta: &fs::Metadata| match meta.file_type().is_block_device() {
        true => Err(Error::other("the list of bad blocks cannot go to a disk")),
        false => Ok(()),
    };
    if let Ok(meta) = fs::metadata(path) {
        refuse(&meta)?;
    }
    // It keeps what it holds until it is known not to be the image.
    let mut options = OpenOptions::new();
    let file = options
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(opening(path))?;
    let (list, tested) = (file.metadata()?, disk.metadata()?);
    refuse(&list)?;
    if (list.dev(), list.ino()) == (tested.dev(), tested.ino()) {
        return Err(Error::other(
            "the list of bad blocks cannot go to the image that is tested",
        ));
    }
    if list.is_file() && list.len() > 0 {
        let why = match bu_probe::is_behind_loop(&file, disk)? {
            Some(false) => return file.set_len(0).map(|()| file),
            Some(true) => "the list of bad blocks cannot go to the image behind a loop device",
            None => {
                "the system does not tell whether the file for the list of bad blocks is the image \
                 behind a loop device, so name a new file"
            }
        };
        return Err(Error::other(why));
    }
    Ok(file)
}

/// The blocks that a list names, as an earlier run or dumpe2fs wrote them.
fn listed(path: &OsStr) -> Result<BTreeSet<u64>> {
    let mut text = Vec::new();
    if path == "-" {
        io::stdin().lock().read_to_end(&mut text)?;
    } else {
        File::open(path)
            .and_then(|mut f| f.read_to_end(&mut text))
            .map_err(opening(path))?;
    }
    let words = text
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    let number = |word: &[u8]| {
        let digits = word.iter().all(u8::is_ascii_digit);
        let word = std::str::from_utf8(word).ok().filter(|_| digits)?;
        word.parse::<u64>().ok()
    };
    words
        .map(|word| number(word).ok_or_else(|| Error::other("input file - bad format")))
        .collect()
}

/// The device that the program which runs this one keeps for itself, as e2fsck does.
/// It is open as standard input, so that no other one passes for it.
fn held(path: &OsStr) -> Result<Option<File>> {
    let file = bu_sys::stdin_file()?;
    let (own, named) = (file.metadata()?, fs::metadata(path)?);
    let device = own.file_type().is_block_device() && own.rdev() == named.rdev();
    Ok((device && named.file_type().is_block_device()).then_some(file))
}

/// Open the disk to write to it, together with the claim of another program on it.
fn writable(path: &OsStr, internal: bool, force: bool) -> Result<(File, Option<File>)> {
    let name = Path::new(path);
    if internal {
        if let Some(claim) = held(path)? {
            // The other program shares its own open file, whose flags must not change.
            let disk = bu_probe::image_shared(name)?;
            if disk.metadata()?.rdev() != claim.metadata()?.rdev() {
                return Err(Error::other("the device changed"));
            }
            return Ok((disk, Some(claim)));
        }
    }
    if force {
        if let Ok(Some(how)) = bu_probe::in_use(name) {
            let mut line = path.as_bytes().to_vec();
            line.extend(format!(" {}; badblocks forced anyway.\n", how.text()).into_bytes());
            bu_sys::messages().write_all(&line)?;
            return Ok((bu_probe::image_shared(name)?, None));
        }
    }
    if bu_probe::refuse_in_use(None, name, "it's not safe to run badblocks!")? {
        return Err(Error::other(Reported));
    }
    Ok((bu_probe::image(name, true)?, None))
}

/// How many bytes there are to test: none of what is neither a disk nor a file.
fn length(path: &OsStr) -> Result<u64> {
    let meta = fs::metadata(path)?;
    if meta.file_type().is_block_device() {
        return File::open(path)?.seek(SeekFrom::End(0));
    }
    Ok(if meta.is_file() { meta.len() } else { 0 })
}

/// The options and operands.
struct Asked<'a> {
    step: Step,
    size: u32,
    batch: u32,
    limit: u32,
    passes: u32,
    delay: u32,
    seed: Option<u32>,
    patterns: Vec<Pattern>,
    skip: Option<&'a OsStr>,
    list: Option<&'a OsStr>,
    verbose: bool,
    progress: bool,
    buffered: bool,
    internal: bool,
    force: bool,
    operands: Vec<&'a OsStr>,
}

fn parse(args: &[OsString]) -> Result<Asked<'_>> {
    let (parsed, end) = bu_opt::getopt_partial(OPTIONS, args);
    let mut asked = Asked {
        step: Step::Read,
        size: 1024,
        batch: 64,
        limit: 0,
        passes: 0,
        delay: 0,
        seed: None,
        patterns: Vec::new(),
        skip: None,
        list: None,
        verbose: false,
        progress: false,
        buffered: false,
        internal: false,
        force: false,
        operands: parsed.operands,
    };
    for option in &parsed.options {
        let arg = option.value.unwrap_or_default();
        match option.name {
            "n" | "w" => {
                let step = if option.name == "n" {
                    Step::Restore
                } else {
                    Step::Write
                };
                if asked.step != Step::Read && asked.step != step {
                    return Err(Error::other(
                        "The -n and -w options are mutually exclusive.\n",
                    ));
                }
                asked.step = step;
            }
            "s" => asked.progress = true,
            "v" => {
                asked.progress |= asked.verbose;
                asked.verbose = true;
            }
            "f" => asked.force = true,
            "B" => asked.buffered = true,
            "X" => asked.internal = true,
            "b" => {
                asked.size = number("block size", arg)?;
                if !asked.size.is_power_of_two() || !(512..=LARGEST).contains(&asked.size) {
                    return Err(Error::other(format!(
                        "Invalid block size: {}\n",
                        asked.size
                    )));
                }
            }
            "c" => {
                asked.batch = number("blocks at once", arg)?;
                if asked.batch == 0 {
                    return Err(Error::other("Invalid number of blocks: 0\n"));
                }
            }
            "d" => asked.delay = number("read delay factor", arg)?,
            "e" => {
                asked.limit = number("max bad block count", arg)?;
                if asked.limit > MOST_BAD {
                    let text = "Too big max bad blocks count";
                    let text = format!("{text} {} - maximum is {MOST_BAD}", asked.limit);
                    return Err(Error::other(text));
                }
            }
            "p" => asked.passes = number("number of clean passes", arg)?,
            "S" => asked.seed = Some(number("seed", arg)?),
            "i" => asked.skip = option.value,
            "o" => asked.list = option.value,
            _ => asked.patterns.push(match arg.as_bytes() {
                b"random" => Pattern::Random,
                _ => Pattern::Number(number("test pattern", arg)?),
            }),
        }
    }
    let usage = || {
        let _ = writeln!(io::stderr(), "{USAGE}");
        Error::other(Reported)
    };
    if let Err(reason) = end {
        writeln!(io::stderr(), "badblocks: {}", reason.to_string_lossy())?;
        return Err(usage());
    }
    if asked.step == Step::Read {
        if asked.patterns.len() > 1 {
            let text = "Maximum of one test_pattern may be specified in read-only mode";
            return Err(Error::other(text));
        }
        if let Some(Pattern::Random) = asked.patterns.first() {
            return Err(Error::other(
                "Random test_pattern is not allowed in read-only mode",
            ));
        }
    }
    if !(1..=3).contains(&asked.operands.len()) {
        return Err(usage());
    }
    Ok(asked)
}

fn run(args: &[OsString], stdout: &mut impl Write) -> Result<()> {
    if args.first().is_some_and(|arg| arg == "--help") {
        return writeln!(stdout, "{HELP}");
    }
    if args.first().is_some_and(|arg| arg == "--version") {
        let line = bu_diag::version_line("badblocks", env!("CARGO_PKG_VERSION"));
        return writeln!(stdout, "{line}");
    }
    let asked = parse(args)?;
    let path = asked.operands[0];
    let size = u64::from(asked.size);
    let bytes = length(path).map_err(|e| {
        let text = bu_diag::file_error(&e);
        Error::other(format!("{text} while trying to determine device size"))
    })?;
    let end = match asked.operands.get(1) {
        Some(last) => u64::from(number("last block", last)?) + 1,
        None => bytes / size,
    };
    let first = match asked.operands.get(2) {
        Some(first) => u64::from(number("first block", first)?),
        None => 0,
    };
    if first >= end {
        let text = format!("invalid starting block ({first}): must be less than {end}");
        return Err(Error::other(text));
    }
    // The claim lasts as long as the test.
    let (disk, claim) = match asked.step {
        Step::Read => (File::open(path).map_err(opening(path))?, None),
        _ => writable(path, asked.internal, asked.force).map_err(|e| match e.raw_os_error() {
            Some(_) => opening(path)(e),
            None => e,
        })?,
    };
    let known = asked.skip.map(listed).transpose()?.unwrap_or_default();
    let mut list = asked.list.map(|name| output(name, &disk)).transpose()?;
    // The list can come slowly through a pipe, and the image can be mounted meanwhile.
    if asked.step != Step::Read && !asked.force && claim.is_none() {
        if let Some(how) = bu_probe::image_in_use(&disk)? {
            return Err(Error::other(format!(
                "it {}, and is not tested",
                how.text()
            )));
        }
    }
    let clock = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let mut scan = Scan {
        disk: Disk::new(disk, bytes, asked.buffered, asked.delay),
        size: asked.size as usize,
        first,
        last: end - 1,
        batch: asked.batch as usize,
        seed: asked.seed.map_or(clock.as_nanos() as u64, u64::from),
        known,
        limit: asked.limit as usize,
        found: 0,
        faults: [0; 3],
        progress: asked.progress,
        aloud: asked.verbose || asked.progress,
        shrinks: asked.step == Step::Read && asked.limit != 0,
        unwritten: None,
    };
    let out: &mut dyn Write = match &mut list {
        Some(file) => file,
        None => stdout,
    };
    let mut clean = 0;
    loop {
        pass(&mut scan, &asked, out)?;
        clean = if scan.found == 0 { clean + 1 } else { 0 };
        if clean >= asked.passes {
            break;
        }
    }
    out.flush()
}

/// Test every block once with each pattern.
fn pass(scan: &mut Scan, asked: &Asked<'_>, out: &mut dyn Write) -> Result<()> {
    let mut err = bu_sys::messages();
    let shown = asked.verbose || asked.progress;
    let range = format!("{} to {}", scan.first, scan.last);
    let done = format!("{:<53}", "done");
    scan.found = 0;
    match asked.step {
        Step::Read => {
            if asked.verbose {
                writeln!(err, "Checking blocks {range}")?;
            }
            let pattern = asked.patterns.first().copied();
            if pattern.is_some() {
                writeln!(err, "Checking for bad blocks in read-only mode")?;
            }
            match pattern {
                _ if !shown => {}
                Some(pattern) => write!(err, "Testing with {}: ", pattern.text())?,
                None => write!(err, "Checking for bad blocks (read-only test): ")?,
            }
            scan.walk(Step::Read, pattern, out)?;
            if shown {
                writeln!(err, "{done}")?;
            }
        }
        Step::Write => {
            if asked.verbose {
                writeln!(err, "Checking for bad blocks in read-write mode")?;
                writeln!(err, "From block {range}")?;
            }
            let usual = [0xaa, 0x55, 0xff, 0].map(Pattern::Number);
            let patterns = if asked.patterns.is_empty() {
                &usual[..]
            } else {
                &asked.patterns
            };
            // Everything is written before anything is read: a disk that is smaller than it
            // says keeps the last data that it got, and a cache does not hold a whole disk.
            'patterns: for &pattern in patterns {
                for step in [Step::Write, Step::Read] {
                    if shown && step == Step::Write {
                        write!(err, "Testing with {}: ", pattern.text())?;
                    } else if shown {
                        write!(err, "Reading and comparing: ")?;
                    }
                    let whole = scan.walk(step, Some(pattern), out)?;
                    if step == Step::Write {
                        // The comparison shows most of what did not get there, but the
                        // cache can still have the rest.
                        let settled = scan.disk.settle();
                        scan.unwritten = scan.unwritten.take().or(settled.err());
                    }
                    if shown {
                        writeln!(err, "{done}")?;
                    }
                    if !whole {
                        break 'patterns;
                    }
                }
            }
        }
        Step::Restore => {
            if asked.verbose {
                writeln!(
                    err,
                    "Checking for bad blocks in non-destructive read-write mode"
                )?;
                writeln!(err, "From block {range}")?;
            }
            if asked.progress {
                writeln!(
                    err,
                    "Checking for bad blocks (non-destructive read-write test)"
                )?;
            }
            let usual = [Pattern::Random];
            let patterns = if asked.patterns.is_empty() {
                &usual[..]
            } else {
                &asked.patterns
            };
            for &pattern in patterns {
                if shown {
                    write!(err, "Testing with {}: ", pattern.text())?;
                }
                let whole = scan.walk(Step::Restore, Some(pattern), out)?;
                scan.disk.settle().map_err(|e| {
                    let text = bu_diag::file_error(&e);
                    Error::other(format!("putting back the data failed: {text}"))
                })?;
                if asked.progress {
                    writeln!(err, "{done}")?;
                }
                if !whole {
                    break;
                }
            }
        }
    }
    if asked.verbose {
        let ([r, w, c], found) = (scan.faults, scan.found);
        writeln!(
            err,
            "Pass completed, {found} bad blocks found. ({r}/{w}/{c} errors)"
        )?;
    }
    match scan.unwritten.take() {
        None => Ok(()),
        Some(e) => {
            out.flush()?;
            let text = bu_diag::file_error(&e);
            Err(Error::other(format!(
                "the system could not write all of the pattern, so more blocks may be bad: {text}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn image_restoration_and_inclusive_range() -> io::Result<()> {
        let name = format!("scan-{}.img", std::process::id());
        let mut file = fs::File::create_new(&name)?;
        let bytes = (0..4096).map(|n| (n % 251) as u8).collect::<Vec<_>>();
        file.write_all(&bytes)?;
        let scan = |args: &[&str]| {
            let mut out = Vec::new();
            run(
                &args.iter().map(OsString::from).collect::<Vec<_>>(),
                &mut out,
            )?;
            Ok::<_, io::Error>(out)
        };
        let result = (|| {
            scan(&["-n", "-t", "0xff", "-t", "0x33", &name])?;
            assert!(scan(&["--w", &name]).is_err());
            assert_eq!(fs::read(&name)?, bytes);
            scan(&["-w", "-t", "0xaa", &name, "2", "1"])?;
            let mut expected = bytes;
            expected[1024..3072].fill(0xaa);
            assert_eq!(fs::read(&name)?, expected);
            assert_eq!(scan(&["-t", "0xaa", &name])?, b"0\n3\n");
            assert!(scan(&["-o", &name, &name]).is_err());
            // Blocks past the end are bad, and the image does not grow to hold them.
            assert_eq!(scan(&["-w", "-t", "1", &name, "5", "4"])?, b"4\n5\n");
            assert_eq!(fs::read(&name)?, expected);
            Ok(())
        })();
        fs::remove_file(name)?;
        result
    }
}
