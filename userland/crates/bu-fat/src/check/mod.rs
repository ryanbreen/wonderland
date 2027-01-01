//! `fsck.fat`: look for damage in a volume, and repair it. The order of the
//! work, the questions, and the lines that it says are those of the
//! reference, as runs of it show them. Where the reference would lose text
//! that is still there, this keeps it, and the manual page says how.
use crate::{
    names::CodePage,
    volume::{conclude, fail, Link, Storage, Variant, Volume, Width},
};
use bu_opt::{Arg, Parsed, Spec};
use console::{Console, Quit};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Result},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};
mod boot;
mod chain;
mod console;
mod label;
mod lfn;
mod lost;
mod short;
mod survey;
#[cfg(test)]
mod tests;
mod tree;
pub use label::entry;
pub use survey::Reader;
use survey::{Bits, Survey};
use tree::Node;

const HELP: &str = "Usage: fsck.fat [OPTIONS] DEVICE
Look for damage in the FAT file system in a block device or an image file, and
repair it.

  -a              Repair without questions
  -A              Expect the Atari variant, or the standard one if it was chosen
  -b              Look at the boot sector only, and change nothing
  -c N            DOS code page of the short names (850)
  -d PATH         Drop the file with this short name (may be repeated)
  -f              Keep lost clusters as files, rather than free them
  -F NUMBER       Use this file allocation table, 1 or 2
  -l              List the files that are checked
  -n              Change nothing, and ask nothing
  -p              Same as -a
  -r              Ask before a repair (the default)
  -S              Take a space inside a short name for damage
  -t              Look for bad clusters, and mark them
  -u PATH         Undelete the file with this short name (may be repeated)
  -U              Allow only uppercase letters in the label
  -v              Say more
  -V              Check again after the repair
  --variant=TYPE  Variant of the file system: standard or atari, or atari12 or
                  atari16 for entries of 12 or 16 bits
  -w              Write each repair at once
  -y              Same as -a
  --help          Show this help
  --version       Show the version
";
const OPTIONS: &[Spec] = &[
    Spec::short_only("a", 'a'),
    Spec::short_only("A", 'A'),
    Spec::short_only("b", 'b'),
    Spec::new("c", Some('c'), Arg::Required),
    Spec::new("d", Some('d'), Arg::Required),
    Spec::short_only("f", 'f'),
    Spec::new("F", Some('F'), Arg::Required),
    Spec::short_only("l", 'l'),
    Spec::short_only("n", 'n'),
    Spec::short_only("p", 'p'),
    Spec::short_only("r", 'r'),
    Spec::short_only("S", 'S'),
    Spec::short_only("t", 't'),
    Spec::new("u", Some('u'), Arg::Required),
    Spec::short_only("U", 'U'),
    Spec::short_only("v", 'v'),
    Spec::short_only("V", 'V'),
    Spec::short_only("w", 'w'),
    Spec::short_only("y", 'y'),
    Spec::new("variant", None, Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// A file that an option names by the short names of its path.
struct Wanted {
    path: Vec<short::Name>,
    undelete: bool,
    done: bool,
}

/// What the options ask for.
struct Options {
    page: CodePage,
    /// The number of a table, or 0 to choose one.
    table: u32,
    atari: bool,
    /// The width of the entries of an Atari volume, if an option says it.
    width: Option<Width>,
    auto: bool,
    salvage: bool,
    boot_only: bool,
    list: bool,
    read_only: bool,
    strict_space: bool,
    test: bool,
    uppercase: bool,
    verbose: bool,
    verify: bool,
    immediate: bool,
    wanted: Vec<Wanted>,
}

/// Why the options cannot be used.
enum Refused {
    /// A line, before the usage.
    Usage(String),
    /// A line alone, and the status.
    Line(u8, String),
    Help,
}

impl Options {
    fn new(parsed: &Parsed<'_>) -> std::result::Result<Self, Refused> {
        let usage = |line: String| Err(Refused::Usage(line));
        let mut set = Self {
            page: CodePage::default(),
            table: 0,
            atari: false,
            width: None,
            auto: false,
            salvage: false,
            boot_only: false,
            list: false,
            read_only: false,
            strict_space: false,
            test: false,
            uppercase: false,
            verbose: false,
            verify: false,
            immediate: false,
            wanted: Vec::new(),
        };
        for option in &parsed.options {
            let value = option.value.unwrap_or_default();
            let text = value.to_string_lossy();
            match option.name {
                "a" | "p" | "y" => (set.auto, set.salvage) = (true, true),
                "r" => set.auto = false,
                "A" => set.atari = !set.atari,
                "b" => set.boot_only = true,
                "c" => match CodePage::parse(value) {
                    Ok(page) => set.page = page,
                    Err(line) => return usage(line),
                },
                "f" => set.salvage = true,
                "F" => match text.parse::<u8>() {
                    Ok(n) if text.bytes().all(|b| b.is_ascii_digit()) => set.table = n.into(),
                    _ => return usage(format!("Invalid FAT table : {text}")),
                },
                "l" => set.list = true,
                "n" => set.read_only = true,
                "S" => set.strict_space = true,
                "t" => set.test = true,
                "U" => set.uppercase = true,
                "v" => set.verbose = true,
                "V" => set.verify = true,
                "w" => set.immediate = true,
                "variant" => match &*text.to_ascii_lowercase() {
                    "standard" => set.atari = false,
                    "atari" => (set.atari, set.width) = (true, None),
                    "atari12" => (set.atari, set.width) = (true, Some(Width::Twelve)),
                    "atari16" => (set.atari, set.width) = (true, Some(Width::Sixteen)),
                    _ => return usage(format!("Unknown variant: {text}")),
                },
                "help" => return Err(Refused::Help),
                name => set.wanted.push(Wanted::new(value, name == "u")?),
            }
        }
        if set.read_only && (set.test || set.immediate) {
            let line = "-t and -w can not be used in read only mode";
            return Err(Refused::Line(2, line.into()));
        }
        Ok(set)
    }
}

impl Wanted {
    fn new(arg: &OsStr, undelete: bool) -> std::result::Result<Self, Refused> {
        let bytes = arg.as_bytes();
        if bytes.first() != Some(&b'/') {
            let line = format!("{}: Absolute path required.", arg.to_string_lossy());
            return Err(Refused::Line(1, line));
        }
        let path = bytes
            .split(|&b| b == b'/')
            .filter(|part| !part.is_empty())
            .map(short::parse)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|line| Refused::Line(2, line.into()))?;
        if path.is_empty() {
            return Err(Refused::Line(2, "The root directory is not a file.".into()));
        }
        Ok(Self {
            path,
            undelete,
            done: false,
        })
    }
}

struct Check<'a> {
    set: Options,
    volume: Volume,
    ask: &'a mut Console,
    nodes: Vec<Node>,
    /// The file of each cluster, by its place in `nodes` counted from 1.
    owners: Vec<u32>,
    /// The files seen, as the last line counts them.
    files: u32,
    /// Something was repaired, or would be.
    changed: bool,
    /// Something is still wrong that may cost text.
    is_damage_left: bool,
    /// This is the pass that verifies the first one.
    is_second: bool,
    /// A file is shorter than it was: a lost cluster may be its rest.
    is_cut: bool,
    /// A new entry took the place of the end of the root directory, and there
    /// were entries behind it.
    is_end_moved: bool,
    /// Clusters that a file names, once a repair needs a free one.
    named: Option<Bits>,
    /// Those that have the text of a file by the other table.
    other_text: Option<Bits>,
    /// Those that one names in the table in use, where the other differs.
    named_here: Option<Bits>,
    /// Those of files, once a directory names one that may not be its own.
    text: Option<Bits>,
    /// Clusters whose entries a directory has a copy of.
    copied: HashSet<u32>,
    /// Bad clusters whose text is in a good one.
    saved: HashSet<u32>,
    /// Bad clusters with text that nothing names.
    stranded: Vec<u32>,
    /// The directory whose entries are at work, and whether its clusters are known to be
    /// its alone.
    dir: Option<u32>,
    is_alone: bool,
    /// What names each cluster, as far as writing an entry needs to know.
    claims: Option<Survey>,
    /// Shared clusters that got no entry.
    refused: Vec<u32>,
    /// Those that their directory has to leave.
    to_move: HashSet<u32>,
    /// How often the work started again because of them.
    rounds: u32,
    /// Clusters that this run freed. Nothing is written over them.
    freed: Bits,
    /// Where to look for the next free cluster.
    cursor: u32,
    /// The links of chains that a repair cut, as they were.
    cuts: HashMap<u32, Link>,
    /// The last walk over clusters without entries.
    empty: RefCell<chain::Empty>,
    /// The sector with the count of free clusters, if the volume has a good one.
    info: Option<u32>,
}

pub fn fsck(version: &str, mut argv: impl Iterator<Item = OsString>) -> ExitCode {
    let prog = argv.next().unwrap_or_default();
    let name = Path::new(&prog)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or("fsck.fat");
    let diag = bu_diag::Diagnostics(name);
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => parsed,
        Err(e) => {
            bu_sys::eprint!("{name}: {}\n{HELP}", e.to_string_lossy());
            return ExitCode::from(2);
        }
    };
    if parsed.options.iter().any(|o| o.name == "version") {
        return diag.version(version, 0);
    }
    let (line, code) = match (Options::new(&parsed), &parsed.operands[..]) {
        (Err(Refused::Help), _) => return diag.help(HELP, 0),
        (Ok(set), [path]) => return ExitCode::from(run(set, path)),
        (Ok(_), _) => (HELP.into(), 2),
        (Err(Refused::Usage(line)), _) => (format!("{line}\n{HELP}"), 2),
        (Err(Refused::Line(code, line)), _) => (format!("{line}\n"), code),
    };
    bu_sys::eprint!("{line}");
    ExitCode::from(code)
}

/// Open a disk to change it, or to read it. One that is in use is not changed.
pub fn open(path: &OsStr, write: bool) -> Result<File> {
    let opened = if write {
        bu_probe::image(Path::new(path), true)
    } else {
        File::open(path)
    };
    opened.map_err(|e| match e.raw_os_error() {
        Some(_) => fail(6, format!("open: {}", bu_diag::file_error(&e))),
        None => e,
    })
}

fn run(set: Options, path: &OsStr) -> u8 {
    let mut ask = Console::new(!(set.auto || set.read_only || set.boot_only), set.immediate);
    let is_quit = |e: &io::Error| e.get_ref().is_some_and(|e| e.is::<Quit>());
    let result = match start(set, path, &mut ask) {
        Err(e) if is_quit(&e) => Ok(0),
        result => result,
    };
    conclude(result, ask.out(), None)
}

fn start(set: Options, path: &OsStr, ask: &mut Console) -> Result<u8> {
    // The version of the interface, as the reference shows it first.
    ask.say("fsck.fat 4.2 (2021-01-31)")?;
    let file = open(path, !(set.read_only || set.boot_only))?;
    look(set, Box::new(file), path, ask)
}

/// Check the volume of a disk, and say what is wrong. The result is the status.
fn look(set: Options, disk: Box<dyn Storage>, path: &OsStr, ask: &mut Console) -> Result<u8> {
    let variant = match set.atari {
        true => Variant::Atari(set.width),
        false => Variant::Standard,
    };
    let (volume, is_restored) = boot::open(disk, variant, &set.page, ask)?;
    let mut check = Check::new(set, volume, ask);
    check.changed = is_restored;
    check.tell_width()?;
    let has_rest = check.boot_sector()?;
    if check.set.boot_only {
        if check.changed {
            check.ask.say("\nLeaving filesystem unchanged.")?;
        }
        return Ok(check.changed.into());
    }
    if !has_rest {
        return check.finish(None);
    }
    check.choose_table()?;
    if check.set.verify {
        check.ask.say("Starting check/repair pass.")?;
    }
    check.pass()?;
    check.dirty_mark()?;
    check.free_summary()?;
    if check.set.verify {
        check.ask.say("Starting verification pass.")?;
        check.is_second = true;
        let was_changed = std::mem::take(&mut check.changed);
        check.pass()?;
        if check.changed {
            check.free_summary()?;
        }
        check.changed |= was_changed;
    }
    check.finish(Some(path))
}

impl<'a> Check<'a> {
    fn new(set: Options, volume: Volume, ask: &'a mut Console) -> Self {
        Self {
            nodes: Vec::new(),
            owners: Vec::new(),
            files: 0,
            changed: false,
            is_damage_left: false,
            is_second: false,
            is_cut: false,
            is_end_moved: false,
            named: None,
            other_text: None,
            named_here: None,
            text: None,
            copied: HashSet::new(),
            saved: HashSet::new(),
            stranded: Vec::new(),
            dir: None,
            is_alone: false,
            claims: None,
            refused: Vec::new(),
            to_move: HashSet::new(),
            rounds: 0,
            freed: Bits::new(volume.count + 2),
            cursor: 2,
            cuts: HashMap::new(),
            empty: RefCell::default(),
            info: None,
            set,
            volume,
            ask,
        }
    }

    /// Check the files, the label, and the clusters that no file has.
    fn pass(&mut self) -> Result<()> {
        while !self.tree()? {}
        self.report_wanted()?;
        self.labels()?;
        self.lost()?;
        if std::mem::take(&mut self.is_end_moved) {
            // There may be a label among them.
            self.labels()?;
        }
        Ok(())
    }

    /// Note a repair. With `-w`, it is on the disk before the next one.
    fn repaired(&mut self) {
        self.changed = true;
    }
    fn step(&mut self) -> Result<()> {
        if self.set.immediate {
            self.volume.flush()?;
        }
        Ok(())
    }

    /// Write what changed, or ask first, and say what the volume has.
    fn finish(&mut self, path: Option<&OsStr>) -> Result<u8> {
        if self.set.immediate {
            self.volume.flush()?;
        } else if self.changed && self.set.read_only {
            self.ask.say("\nLeaving filesystem unchanged.")?;
        } else if self.changed {
            self.ask.say("\n*** Filesystem was changed ***")?;
            let mut write = true;
            if self.set.auto {
                self.ask.say("Writing changes.")?;
            } else {
                self.ask.say(
                    "The changes have not yet been written, you can still choose to leave the\n\
                     filesystem unmodified:",
                )?;
                let choices = ["Write changes", "Leave filesystem unchanged"];
                write = self.ask.menu(&choices)? == 1;
            }
            if write {
                self.volume.flush()?;
            }
        }
        let Some(path) = path else {
            return Ok(1);
        };
        let used = (2..self.volume.count + 2)
            .filter(|&n| self.volume.raw(n) != 0)
            .count();
        self.ask.say(&format!(
            "{}: {} files, {used}/{} clusters",
            path.to_string_lossy(),
            self.files,
            self.volume.count
        ))?;
        Ok(u8::from(self.changed || self.is_damage_left))
    }
}

/// `1 cluster`, or `2 clusters`.
fn counted(n: u64, thing: &str) -> String {
    format!("{n} {thing}{}", if n == 1 { "" } else { "s" })
}
