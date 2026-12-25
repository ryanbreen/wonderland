#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_fat::{
    make::{self, Contents, Layout, Settings},
    names::{self, CodePage, Refusal},
    stamp::{self, Stamp},
};
use bu_opt::{Arg, Parsed, Spec};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};
mod device;

const HELP: &str = "Usage: mkfs.fat [OPTIONS] TARGET [BLOCKS]
Make a FAT12, FAT16, or FAT32 file system in a block device or an image file.
BLOCKS is its size in units of 1024 bytes. Without it, it fills TARGET.

  -a              Do not align the tables and the clusters
  -A              Make the Atari variant, or the standard one if it was chosen
  -b SECTOR       Put the copy of the FAT32 boot sector here (0 for none)
  -c              Look for bad blocks first, and leave them out
  -C              Create the file TARGET, of BLOCKS
  -D NUMBER       Number of the BIOS drive
  -f COUNT        Number of file allocation tables, 1 through 4
  -F SIZE         Bits of an entry: 12, 16, or 32
  -g HEADS/TRACK  Heads, and sectors in a track
  -h NUMBER       Number of hidden sectors in front of the file system
  -i VOLID        Volume ID, a hexadecimal number of 32 bits
  -I              Use a whole disk although it has partitions
  -l FILE         Read the numbers of bad blocks from FILE
  -m FILE         Text for a computer that starts from the volume (- for input)
  -M TYPE         Type of the medium: 0xf0, or 0xf8 through 0xff
  --mbr[=y|n|a]   Describe the disk as one partition: yes, no, or as needed
  -n LABEL        Label of the volume, up to 11 characters
  --codepage=N    DOS code page of the label (850)
  -r COUNT        Entries in the root directory, at least
  -R COUNT        Reserved sectors, at least
  -s COUNT        Sectors in a cluster: a power of two, up to 128
  -S SIZE         Bytes in a logical sector: a power of two from 512 to 32768
  -v              Say what is made
  --variant=TYPE  Variant of the file system: standard or atari
  --invariant     Use a fixed volume ID and time
  --offset=SECTOR Leave this many logical sectors in front
  --help          Show this help
  --version       Show the version
";
const OPTIONS: &[Spec] = &[
    Spec::short_only("a", 'a'),
    Spec::short_only("A", 'A'),
    Spec::new("b", Some('b'), Arg::Required),
    Spec::short_only("c", 'c'),
    Spec::short_only("C", 'C'),
    Spec::new("D", Some('D'), Arg::Required),
    Spec::new("f", Some('f'), Arg::Required),
    Spec::new("F", Some('F'), Arg::Required),
    Spec::new("g", Some('g'), Arg::Required),
    Spec::new("h", Some('h'), Arg::Required),
    Spec::new("i", Some('i'), Arg::Required),
    Spec::short_only("I", 'I'),
    Spec::new("l", Some('l'), Arg::Required),
    Spec::new("m", Some('m'), Arg::Required),
    Spec::new("M", Some('M'), Arg::Required),
    Spec::new("n", Some('n'), Arg::Required),
    Spec::new("r", Some('r'), Arg::Required),
    Spec::new("R", Some('R'), Arg::Required),
    Spec::new("s", Some('s'), Arg::Required),
    Spec::new("S", Some('S'), Arg::Required),
    Spec::short_only("v", 'v'),
    Spec::new("mbr", None, Arg::Optional),
    Spec::new("codepage", None, Arg::Required),
    Spec::new("variant", None, Arg::Required),
    Spec::new("invariant", None, Arg::Flag),
    Spec::new("offset", None, Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
/// The ID and the time of `--invariant`: what the reference writes.
const FIXED_ID: u32 = 0x1234_abcd;
const FIXED_TIME: u64 = 1_426_325_213;

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_with_args(env!("CARGO_PKG_VERSION"), argv)
}

/// How a run ends before its end.
enum Stop {
    /// Said on standard output, with the usage on standard error.
    Usage(String),
    /// Said on standard error, after the name of the command.
    Error(String),
    /// Said already.
    Said,
    Help,
}
impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Self::Error(bu_diag::file_error(&e))
    }
}
fn stop<T>(why: impl Into<String>) -> std::result::Result<T, Stop> {
    Err(Stop::Error(why.into()))
}
type Outcome<T> = std::result::Result<T, Stop>;

pub fn run_with_args(version: &str, mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let prog = argv.next().unwrap_or_default();
    let name = Path::new(&prog)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("mkfs.fat");
    let diag = Diagnostics(name);
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.collect();
    let (parsed, ended) = bu_opt::getopt_partial(OPTIONS, &args);
    if parsed.options.iter().any(|o| o.name == "version") {
        return diag.version(version, 0);
    }
    let mut out = bu_sys::stdout();
    // The version of the interface, as the reference shows it first.
    let result = writeln!(out, "mkfs.fat 4.2 (2021-01-31)")
        .map_err(Stop::from)
        .and_then(|()| run(&parsed, ended, name, &mut out));
    let (said, code) = match result {
        Ok(()) => (Ok(()), ExitCode::SUCCESS),
        Err(Stop::Help) => (out.write_all(HELP.as_bytes()), ExitCode::SUCCESS),
        Err(Stop::Usage(line)) => (
            writeln!(out, "{line}").and_then(|()| bu_sys::messages().write_all(HELP.as_bytes())),
            ExitCode::FAILURE,
        ),
        Err(Stop::Error(line)) => (
            writeln!(bu_sys::messages(), "{name}: {line}"),
            ExitCode::FAILURE,
        ),
        Err(Stop::Said) => (Ok(()), ExitCode::FAILURE),
    };
    match said.and_then(|()| out.flush()) {
        Ok(()) => code,
        Err(e) => diag.error(e, 1),
    }
}

/// A number as strtoul(3) reads it with base 0, but without blanks in front.
fn number(arg: &OsStr) -> Option<u64> {
    let text = arg.to_str()?;
    let text = text.strip_prefix('+').unwrap_or(text);
    let (digits, base) = match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        Some(hex) => (hex, 16),
        None if text.len() > 1 && text.starts_with('0') => (&text[1..], 8),
        None => (text, 10),
    };
    if digits.starts_with(['+', '-']) {
        return None;
    }
    u64::from_str_radix(digits, base).ok()
}

/// Whether the disk gets a table of partitions.
#[derive(Clone, Copy, PartialEq)]
enum Table {
    Yes,
    No,
    /// For a disk that is built in, where some systems need one.
    Auto,
}

struct Job<'a> {
    set: Settings,
    create: bool,
    whole: bool,
    verbose: bool,
    look: bool,
    list: Option<&'a OsStr>,
    label: Option<&'a OsStr>,
    page: CodePage,
    id: Option<u32>,
    fixed_time: bool,
    hidden: Option<u32>,
    message: Vec<u8>,
    table: Table,
    offset: u64,
}

impl<'a> Job<'a> {
    fn new() -> Self {
        Self {
            set: Settings::default(),
            create: false,
            whole: false,
            verbose: false,
            look: false,
            list: None,
            label: None,
            page: CodePage::default(),
            id: None,
            fixed_time: false,
            hidden: None,
            message: make::MESSAGE.to_vec(),
            table: Table::Auto,
            offset: 0,
        }
    }

    fn option(&mut self, name: &str, arg: &'a OsStr, out: &mut impl Write) -> Outcome<()> {
        let bad = |what: &str| Err(Stop::Usage(format!("{what} : {}", arg.to_string_lossy())));
        let value = number(arg);
        let size = value.and_then(|v| usize::try_from(v).ok());
        match name {
            "a" => self.set.align = false,
            "A" => self.set.atari = !self.set.atari,
            "c" => self.look = true,
            "C" => self.create = true,
            "I" => self.whole = true,
            "v" => self.verbose = true,
            "l" => self.list = Some(arg),
            "n" => self.label = Some(arg),
            "b" => match size {
                Some(at) if at < 65536 => self.set.backup = Some(at),
                _ => return bad("Bad location for backup boot sector"),
            },
            "D" => match value {
                Some(drive @ 0..=255) => self.set.drive = Some(drive as u8),
                _ => {
                    let given = arg.to_string_lossy();
                    return Err(Stop::Usage(format!("Bad drive number: {given}")));
                }
            },
            "f" => match size {
                Some(count @ 1..=4) => self.set.fats = count,
                _ => return bad("Bad number of FATs"),
            },
            "F" => match size {
                Some(width @ (12 | 16 | 32)) => self.set.width = Some(width),
                _ => return bad("Bad FAT type"),
            },
            "g" => {
                let half = |s: &str| number(s.as_ref()).and_then(|v| u16::try_from(v).ok());
                let parts = arg.to_str().and_then(|s| s.split_once('/'));
                match parts.and_then(|(h, t)| Some((half(h)?, half(t)?))) {
                    Some((heads @ 1.., track @ 1..)) => self.set.geometry = Some((heads, track)),
                    _ => return bad("Bad format of geometry"),
                }
            }
            "h" => match value.and_then(|v| u32::try_from(v).ok()) {
                Some(count) => self.hidden = Some(count),
                None => return bad("Bad number of hidden sectors"),
            },
            "i" => {
                let text = arg.to_str().unwrap_or_default();
                let text = text.strip_prefix('+').unwrap_or(text);
                let hex = text.strip_prefix("0x").or(text.strip_prefix("0X"));
                let digits = hex.unwrap_or(text);
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                    let line = "Volume ID must be a hexadecimal number";
                    return Err(Stop::Usage(line.into()));
                }
                let Ok(id) = u32::from_str_radix(digits, 16) else {
                    return Err(Stop::Usage("Volume ID does not fit in 32 bit".into()));
                };
                self.id = Some(id);
            }
            "m" => match message(arg) {
                Ok((text, cut)) => {
                    self.message = text;
                    if cut {
                        writeln!(out, "Warning: message too long; truncated")?;
                    }
                }
                Err(e) => {
                    let mut line = arg.as_bytes().to_vec();
                    line.extend(format!(": {}\n", bu_diag::file_error(&e)).bytes());
                    bu_sys::messages().write_all(&line)?;
                }
            },
            "M" => match value {
                Some(media @ (0xf0 | 0xf8..=0xff)) => self.set.media = Some(media as u8),
                Some(_) => {
                    return bad("FAT Media byte must either be between 0xF8 and 0xFF or be 0xF0")
                }
                None => return bad("Bad number for media descriptor"),
            },
            "mbr" => {
                let lower = arg.to_ascii_lowercase();
                self.table = match lower.as_bytes() {
                    b"y" | b"yes" => Table::Yes,
                    b"n" | b"no" => Table::No,
                    b"a" | b"auto" => Table::Auto,
                    _ => {
                        let given = arg.to_string_lossy();
                        let line = format!("Unknown option for --mbr: '{given}'");
                        return Err(Stop::Usage(line));
                    }
                }
            }
            "codepage" => {
                self.page = CodePage::parse(arg).map_err(|line| {
                    let _ = write!(io::stderr(), "{line}\n{HELP}");
                    Stop::Said
                })?
            }
            "r" => match size {
                Some(entries @ 16..=32768) => self.set.root_entries = Some(entries),
                _ => return bad("Bad number of root directory entries"),
            },
            "R" => match size {
                Some(count @ 1..=65535) => self.set.reserved = Some(count),
                _ => return bad("Bad number of reserved sectors"),
            },
            "s" => match size {
                Some(count) if count.is_power_of_two() && count <= 128 => {
                    self.set.sectors_per_cluster = Some(count)
                }
                _ => return bad("Bad number of sectors per cluster"),
            },
            "S" => match size {
                Some(bytes) if bytes.is_power_of_two() && (512..=32768).contains(&bytes) => {
                    self.set.sector = Some(bytes)
                }
                _ => return bad("Bad logical sector size"),
            },
            "variant" => match arg.to_ascii_lowercase().as_bytes() {
                b"standard" => self.set.atari = false,
                b"atari" => self.set.atari = true,
                _ => {
                    let given = arg.to_string_lossy();
                    return Err(Stop::Usage(format!("Unknown variant: {given}")));
                }
            },
            "invariant" => {
                self.id = Some(FIXED_ID);
                self.fixed_time = true;
            }
            "offset" => match value.filter(|&v| v <= i64::MAX as u64) {
                Some(sectors) => self.offset = sectors,
                None => {
                    let negative = arg.as_bytes().strip_prefix(b"-").map(OsStr::from_bytes);
                    let line = if negative.and_then(number).is_some() {
                        "FAT offset must be between 0 and 9223372036854775807:"
                    } else {
                        "Bad number for offset :"
                    };
                    let given = arg.to_string_lossy();
                    return Err(Stop::Usage(format!("{line} {given}")));
                }
            },
            _ => unreachable!(),
        }
        Ok(())
    }
}

/// The text of a file as a boot sector has it: lines end with a carriage
/// return, unless they are empty, and tabs become blanks. True if it was cut.
fn message(name: &OsStr) -> io::Result<(Vec<u8>, bool)> {
    let room = make::text_room(false, false);
    let mut input: Box<dyn Read> = if name == "-" {
        Box::new(io::stdin().lock())
    } else {
        Box::new(File::open(name)?)
    };
    let mut text = Vec::new();
    // No byte takes less than nothing, so a longer file than this is not a text.
    input.by_ref().take(1 << 20).read_to_end(&mut text)?;
    let mut out = Vec::with_capacity(room);
    let mut column = 0;
    for byte in text {
        if out.len() >= room {
            break;
        }
        match byte {
            0 | b'\r' => {}
            b'\n' => {
                if column > 0 {
                    out.push(b'\r');
                }
                out.push(b'\n');
                column = 0;
            }
            b'\t' => {
                let next = (column / 8 + 1) * 8;
                out.extend(std::iter::repeat_n(b' ', next - column));
                column = next;
            }
            _ => {
                out.push(byte);
                column += 1;
            }
        }
    }
    let cut = out.len() >= room;
    out.truncate(room);
    Ok((out, cut))
}

fn plural(n: u64) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

fn describe(
    out: &mut impl Write,
    path: &OsStr,
    layout: &Layout,
    contents: &Contents,
    label: Option<&str>,
) -> io::Result<()> {
    out.write_all(path.as_bytes())?;
    let l = layout;
    writeln!(
        out,
        " has {} head{} and {} sector{} per track,",
        l.heads,
        plural(l.heads.into()),
        l.track,
        plural(l.track.into())
    )?;
    writeln!(out, "hidden sectors 0x{:04x};", contents.hidden)?;
    writeln!(out, "logical sector size is {},", l.sector)?;
    writeln!(
        out,
        "using 0x{:02x} media descriptor, with {} sectors;",
        l.media, l.total
    )?;
    writeln!(out, "drive number 0x{:02x};", l.drive)?;
    writeln!(
        out,
        "filesystem has {} {}-bit FAT{} and {} sector{} per cluster.",
        l.fats,
        l.width,
        plural(l.fats as u64),
        l.sectors_per_cluster,
        plural(l.sectors_per_cluster as u64)
    )?;
    writeln!(
        out,
        "FAT size is {} sector{}, and provides {} cluster{}.",
        l.fat_length,
        plural(l.fat_length),
        l.clusters,
        plural(l.clusters)
    )?;
    writeln!(
        out,
        "There {} {} reserved sector{}.",
        if l.reserved == 1 { "is" } else { "are" },
        l.reserved,
        plural(l.reserved as u64)
    )?;
    if l.width != 32 {
        writeln!(
            out,
            "Root directory contains {} slots and uses {} sectors.",
            l.root_entries,
            l.root_sectors()
        )?;
    }
    let id = contents.id & if l.atari { 0x00ff_ffff } else { u32::MAX };
    match label {
        Some(text) => writeln!(out, "Volume ID is {id:08x}, volume label {text}."),
        None => writeln!(out, "Volume ID is {id:08x}, no volume label."),
    }
}

/// A line with the bytes of a name in it, after the name of the command.
fn say(name: &str, before: &str, path: &OsStr, after: &str) -> Stop {
    let mut line = format!("{name}: {before}").into_bytes();
    line.extend_from_slice(path.as_bytes());
    line.extend_from_slice(after.as_bytes());
    line.push(b'\n');
    let _ = io::stderr().write_all(&line);
    Stop::Said
}

/// The bad blocks that a file lists, one in a line.
fn listed(name: &OsStr) -> Outcome<Vec<u64>> {
    let Ok(text) = fs::read(name) else {
        return stop("Can't open file of bad blocks");
    };
    let mut blocks = Vec::new();
    for (i, line) in text.split(|&b| b == b'\n').enumerate() {
        let word = line.trim_ascii();
        if word.is_empty() {
            continue;
        }
        let word = std::str::from_utf8(word).unwrap_or("?");
        let digits = word.strip_prefix(['+', '-']).unwrap_or(word);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            let line = format!("Badly formed number in bad blocks file line {}", i + 1);
            writeln!(bu_sys::messages(), "{line}")?;
            return stop("Error in bad blocks file");
        }
        match word.parse::<u64>() {
            Ok(block) if block <= u64::MAX / 1024 => blocks.push(block),
            _ => {
                let line = format!(
                    "While converting bad block number in line {}: Numerical result out of range",
                    i + 1
                );
                writeln!(bu_sys::messages(), "{line}")?;
                return stop("Error in bad blocks file");
            }
        }
    }
    Ok(blocks)
}

/// The blocks of the clusters that cannot be read.
fn unreadable(file: &mut (impl Read + Seek), offset: u64, layout: &Layout) -> io::Result<Vec<u64>> {
    const BLOCK: u64 = 1024;
    let mut buffer = vec![0; 64 << 10];
    let mut blocks = Vec::new();
    let (first, last) = layout.data_bytes();
    // The first and the last block may have only a part in the clusters.
    let mut read = |from: u64, count: u64| -> io::Result<()> {
        let (start, stop) = (
            (from * BLOCK).max(first),
            ((from + count) * BLOCK).min(last),
        );
        file.seek(SeekFrom::Start(offset + start))?;
        file.read_exact(&mut buffer[..(stop - start) as usize])
    };
    let mut at = first / BLOCK;
    let end = last.div_ceil(BLOCK);
    while at < end {
        let count = (end - at).min(64);
        if read(at, count).is_err() {
            blocks.extend((at..at + count).filter(|&block| read(block, 1).is_err()));
        }
        at += count;
    }
    Ok(blocks)
}

fn run(
    parsed: &Parsed,
    ended: std::result::Result<(), OsString>,
    name: &str,
    out: &mut impl Write,
) -> Outcome<()> {
    let mut job = Job::new();
    for option in &parsed.options {
        match (option.name, option.value) {
            ("help", _) => return Err(Stop::Help),
            ("mbr", None) => job.table = Table::Yes,
            (other, value) => job.option(other, value.unwrap_or_default(), out)?,
        }
    }
    if let Err(e) = ended {
        let said = say(name, "", &e, "");
        bu_sys::messages().write_all(HELP.as_bytes())?;
        return Err(said);
    }
    if job.look && job.list.is_some() {
        return stop("-c and -l are incompatible");
    }
    let Some((&path, rest)) = parsed.operands.split_first() else {
        return Err(Stop::Usage("No device specified.".into()));
    };
    if rest.len() > 1 {
        let line = "Excess arguments on command line";
        write!(bu_sys::messages(), "{line}\n{HELP}")?;
        return Err(Stop::Said);
    }
    let blocks = match rest.first() {
        None => None,
        Some(&arg) => match number(arg).filter(|&n| n <= u64::MAX / 1024) {
            Some(blocks) => Some(blocks),
            None => {
                let given = arg.to_string_lossy();
                return Err(Stop::Usage(format!("Bad block count : {given}")));
            }
        },
    };
    job.make(path, blocks, name, out)
}

/// Create the file of -C with holes for the size that it will have.
fn create(path: &OsStr, size: u64, name: &str) -> Outcome<File> {
    let made = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path);
    let file = match made {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            return Err(say(name, "file ", path, " already exists"))
        }
        Err(_) => return Err(say(name, "unable to create ", path, "")),
    };
    if file.set_len(size).is_err() {
        return Err(say(name, "unable to resize ", path, ""));
    }
    Ok(file)
}

fn open(path: &OsStr, name: &str) -> Outcome<File> {
    let place = Path::new(path);
    let used = bu_probe::in_use(place);
    if matches!(used, Ok(Some(bu_probe::Use::Mounted))) {
        return Err(say(name, "", path, " contains a mounted filesystem."));
    }
    bu_probe::image(place, true).map_err(|e| {
        let reason = bu_diag::file_error(&e);
        say(name, "unable to open ", path, &format!(": {reason}"))
    })
}

impl Job<'_> {
    fn make(
        &self,
        path: &OsStr,
        wanted: Option<u64>,
        name: &str,
        out: &mut impl Write,
    ) -> Outcome<()> {
        // The offset counts sectors of the size that the volume has.
        let front = |sector: usize| self.offset.saturating_mul(sector as u64);
        let mut set = self.set.clone();
        let mut file = match (self.create, wanted) {
            (false, _) => open(path, name)?,
            (true, None) => return stop("Need intended size with -C."),
            (true, Some(blocks)) => create(
                path,
                (blocks * 1024).saturating_add(front(set.sector.unwrap_or(512))),
                name,
            )?,
        };
        if !self.whole && bu_probe::is_divided(&file)? {
            let after = "', not making filesystem (use -I to override)";
            let before = "Partitions or virtual mappings on device '";
            return Err(say(name, before, path, after));
        }
        let size = bu_probe::size(&file)?;
        if size == 0 {
            return Err(say(name, "unable to discover size of ", path, ""));
        }
        let disk = device::facts(&file)?;
        set.around = disk.whole;
        let least = usize::try_from(bu_probe::sector(&file)?).unwrap_or(usize::MAX);
        if least > 32768 {
            return stop("the sectors of this device are too large for FAT");
        }
        if set.sector.map_or(least > 512, |size| size < least) {
            if set.sector.is_some() {
                let line = format!("sector size was set to {least} (minimal for this device)");
                writeln!(bu_sys::messages(), "Warning: {line}")?;
            }
            set.sector = Some(least);
        }
        if let Some(size) = set.sector.filter(|&size| size > 4096) {
            let line = "is non-standard, filesystem may not be usable";
            writeln!(bu_sys::messages(), "Warning: sector size {size} > 4096 {line}")?;
        }
        let sector = set.sector.unwrap_or(512);
        let there = size.saturating_sub(front(sector));
        // Half of a block at the end of the device comes on top of the blocks.
        let mut bytes = wanted.map_or(there, |blocks| (blocks * 1024).saturating_add(there % 1024));
        if wanted.is_some_and(|blocks| blocks != there / 1024) {
            let (found, blocks) = (there / 1024, bytes / 1024);
            let line = format!("block count mismatch: found {found} but assuming {blocks}.");
            writeln!(bu_sys::messages(), "Warning: {line}")?;
        }
        // The sectors are counted in 32 bits.
        let most = u64::from(u32::MAX) * sector as u64;
        if bytes > most {
            writeln!(
                out,
                "Warning: target too large, space at end will be left unused"
            )?;
            bytes = most;
        }
        if set.root_entries.is_some() && set.is_wide(size) {
            let line = "root directory entries specified with -r have no effect on FAT32";
            writeln!(bu_sys::messages(), "Warning: {line}")?;
        }
        if self.verbose && set.width.is_none() && set.is_wide(size) {
            writeln!(out, "Auto-selecting FAT32 for large filesystem")?;
        }
        let label = self.label(name)?;
        let table = match self.table {
            Table::Yes => true,
            Table::No => false,
            Table::Auto => disk.is_built_in && self.offset == 0,
        };
        let wide = set.is_wide(size);
        let mut message = self.message.clone();
        let mut shorten = |out: &mut dyn Write, table| {
            let room = make::text_room(wide, table);
            if message.len() > room {
                writeln!(out, "Warning: message too long; truncated")?;
                message.truncate(room);
            }
            io::Result::Ok(())
        };
        if !set.atari {
            shorten(out, false)?;
        } else if !wide && self.hidden.is_some_and(|count| count > 0xffff) {
            return stop("#hidden doesn't fit in 16bit field of Atari format\n");
        }
        let mut layout = Layout::new(bytes, size, &set).map_err(|why| Stop::Error(why.into()))?;
        if table {
            if self.verbose {
                writeln!(out, "Adding MBR table")?;
            }
            if !set.atari {
                shorten(out, true)?;
            }
        }
        if layout.is_narrow() {
            let line = "Number of clusters for 32 bit FAT is less then suggested minimum.";
            writeln!(bu_sys::messages(), "WARNING: {line}")?;
        }
        if let Err(why) = layout.finish(bytes, &set) {
            return stop(why);
        }
        // A volume that would end behind the end of its disk is of no use.
        let front = front(layout.sector);
        let mut size = size;
        if let (true, Some(blocks)) = (self.create, wanted) {
            // GEMDOS may have larger sectors than those that the offset had at first.
            size = (blocks * 1024).saturating_add(front);
            if file.set_len(size).is_err() {
                return Err(say(name, "unable to resize ", path, ""));
            }
        }
        if layout.bytes() > size.saturating_sub(front) {
            return stop("the filesystem would not fit on the device");
        }
        let pinned = stamp::pinned().map_err(Stop::Error)?;
        let contents = Contents {
            label,
            id: match (self.id, pinned) {
                (Some(id), _) => id,
                (None, Some(seconds)) => seconds as u32,
                (None, None) => random_id()?,
            },
            stamp: if self.fixed_time {
                Stamp::utc(FIXED_TIME)
            } else {
                Stamp::now().map_err(Stop::Error)?
            },
            hidden: self
                .hidden
                .unwrap_or((disk.start / (layout.sector as u64 / 512)) as u32),
            message: &message,
            table,
        };
        if layout.atari && layout.total > 32765 {
            writeln!(
                out,
                "Warning: More than 32765 sector need TOS 1.04 or higher."
            )?;
        }
        if self.verbose {
            let shown = label.map(|l| self.page.decode(l.trim_ascii_end()));
            describe(out, path, &layout, &contents, shown.as_deref())?;
        }
        let blocks = match self.list {
            Some(list) => listed(list)?,
            None if self.look => {
                if self.verbose {
                    writeln!(out, "Searching for bad blocks ")?;
                    out.flush()?;
                }
                unreadable(&mut file, front, &layout)?
            }
            None => Vec::new(),
        };
        let mut bad = BTreeSet::new();
        for &block in &blocks {
            match layout.bad_clusters(block, self.look) {
                Ok(clusters) => bad.extend(clusters),
                Err(line) => {
                    writeln!(bu_sys::messages(), "{line}")?;
                    return stop("Error in bad blocks file");
                }
            }
        }
        if !blocks.is_empty() {
            let count = blocks.len() as u64;
            writeln!(out, "{count} bad block{}", plural(count))?;
        }
        // The search takes time, in which the image can be mounted.
        if bu_probe::image_in_use(&file)?.is_some() {
            return Err(say(name, "", path, " contains a mounted filesystem."));
        }
        make::make(&mut file, front, &layout, &contents, &bad)?;
        Ok(())
    }

    /// The label as the disk has it, if there is one.
    fn label(&self, name: &str) -> Outcome<Option<[u8; names::LABEL]>> {
        let Some(arg) = self.label else {
            return Ok(None);
        };
        let line = |refusal| match refusal {
            Refusal::TooLong => "Label can be no longer than 11 characters".into(),
            Refusal::Control => "Labels with characters below 0x20 are not allowed\n".into(),
            Refusal::Punctuation => {
                "Labels with characters *?.,;:/\\|+=<>[]\" are not allowed\n".into()
            }
            Refusal::LeadingSpace => "Label can't start with a space character".into(),
            Refusal::Text(why) => {
                let _ = writeln!(io::stderr(), "{why}");
                String::from("Error when processing label")
            }
        };
        let label = names::encode(&self.page, arg).map_err(|r| Stop::Error(line(r)))?;
        if names::is_lowercase(arg) {
            let warning = "lowercase labels might not work properly on some systems";
            writeln!(bu_sys::messages(), "{name}: Warning: {warning}")?;
        }
        names::validate(&label).map_err(|r| Stop::Error(line(r)))?;
        Ok(Some(label).filter(|l| *l != names::NO_NAME && *l != [b' '; names::LABEL]))
    }
}

/// A volume ID that no other volume is likely to have.
fn random_id() -> Outcome<u32> {
    let mut bytes = [0; 4];
    if bu_sys::random_bytes(&mut bytes)? != bytes.len() {
        return stop("short random read");
    }
    Ok(u32::from_le_bytes(bytes))
}

#[test]
fn a_search_reads_the_first_and_the_last_sector_of_the_clusters() {
    /// A disk that does not give out some sectors.
    struct Disk(u64, [u64; 2]);
    impl Read for Disk {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let sectors = self.0 / 512..(self.0 + buffer.len() as u64).div_ceil(512);
            if self.1.iter().any(|n| sectors.contains(n)) {
                return Err(io::Error::other("broken"));
            }
            self.0 += buffer.len() as u64;
            Ok(buffer.len())
        }
    }
    impl Seek for Disk {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            if let SeekFrom::Start(at) = to {
                self.0 = at;
            }
            Ok(self.0)
        }
    }
    let set = Settings {
        align: false,
        sectors_per_cluster: Some(1),
        ..Settings::default()
    };
    let bytes = 2881 * 512;
    let layout = Layout::new(bytes, 1440 << 10, &set).unwrap();
    // The root directory ends with sector 32, and that is no fault of a cluster.
    let blocks = unreadable(&mut Disk(0, [33, 2880]), 0, &layout).unwrap();
    assert_eq!(blocks, [16, 1440]);
    let bad = blocks.iter().map(|&block| layout.bad_clusters(block, true));
    let bad: Vec<_> = bad.flat_map(|clusters| clusters.unwrap()).collect();
    assert_eq!(bad, [2, 2849]);
    let blocks = unreadable(&mut Disk(0, [32, 32]), 0, &layout).unwrap();
    assert!(blocks.is_empty());
    assert!(layout.bad_clusters(16, false).is_err());
}
