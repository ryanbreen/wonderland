//! What the command line asks for.
use bu_ext2::Mode;
use bu_opt::Parsed;
use std::{
    ffi::{OsStr, OsString},
    io::{Error, Result, Write},
};

/// Where the numbers of damaged blocks come from.
#[derive(Clone)]
pub enum Source {
    File(OsString),
    /// A test of the device, which can write as well.
    Test {
        write: bool,
    },
}
pub struct Asked {
    pub force: bool,
    pub verbose: bool,
    pub mode: Mode,
    pub superblock: Option<usize>,
    pub size: Option<usize>,
    pub progress: Option<i32>,
    pub damaged: Option<Source>,
    /// The new numbers go to those that are listed already.
    pub more: bool,
    pub pack: bool,
    /// How much is said of what the check costs.
    pub times: usize,
    pub extended: Extended,
    /// The file for what blocks held before they are written.
    pub log: Option<OsString>,
    /// The device that has the journal to itself.
    pub journal: Option<std::path::PathBuf>,
}
/// What -E asks for.
#[derive(Default)]
pub struct Extended {
    pub replay: bool,
    pub discard: bool,
    pub unshare: bool,
    pub convert: bool,
    fixes: bool,
}

const EXTENDED: &str = "
Extended options are separated by commas, and may take an argument which
is set off by an equals ('=') sign.  Valid extended options are:

\tea_ver=2
\tjournal_only
\tdiscard
\tnodiscard
\tno_optimize_extents
\tinode_count_fullmap
\tno_inode_count_fullmap
\treadahead_kb=<buffer size>
\tbmap2extent
\tunshare_blocks
\tfixes_only
\tcheck_encoding

";

/// The options end the program with a status, after something was said.
type Read<T> = Result<std::result::Result<T, u8>>;

pub fn number(text: &str) -> Option<usize> {
    let digits = text.bytes().all(|c| c.is_ascii_digit());
    text.parse().ok().filter(|_| digits)
}
impl Extended {
    /// Read the words of one -E.
    fn read(&mut self, words: &str) -> Read<()> {
        let mut wrong = None;
        for word in words.split(',').filter(|_| !words.is_empty()) {
            let (name, value) = match word.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (word, None),
            };
            match name {
                "ea_ver" => match value {
                    Some("2") => {}
                    Some("1") => {
                        return Err(Error::other("attributes of version 1 are not supported"))
                    }
                    Some(_) => wrong = Some("Invalid EA version.\n".to_owned()),
                    None => wrong = Some(String::new()),
                },
                "readahead_kb" => match value {
                    // The tables are read in long runs as it is.
                    Some(size) if number(size).is_some() => {}
                    Some(_) => wrong = Some("Invalid readahead buffer size.\n".into()),
                    None => wrong = Some(String::new()),
                },
                "journal_only" => self.replay = true,
                "unshare_blocks" => self.unshare = true,
                "discard" => self.discard = true,
                "nodiscard" => self.discard = false,
                "bmap2extent" => self.convert = true,
                "fixes_only" => self.fixes = true,
                "fragcheck" | "optimize_extents" => {
                    return Err(Error::other(format!(
                        "the extended option {name} is not supported"
                    )))
                }
                // Only repairs are made without being asked for, and these three say
                // how the original keeps its counts, or are about features whose
                // volumes are refused.
                "no_optimize_extents"
                | "inode_count_fullmap"
                | "no_inode_count_fullmap"
                | "check_encoding" => {}
                _ => wrong = Some(format!("Unknown extended option: {word}\n")),
            }
        }
        if let Some(wrong) = wrong {
            write!(bu_sys::messages(), "{wrong}{EXTENDED}")?;
            return Ok(Err(1));
        }
        Ok(Ok(()))
    }
}
impl Asked {
    pub fn read(p: &Parsed<'_>) -> Read<Self> {
        let mut asked = Self {
            force: false,
            verbose: false,
            mode: Mode::Ask,
            superblock: None,
            size: None,
            progress: None,
            damaged: None,
            more: true,
            pack: false,
            times: 0,
            extended: Extended::default(),
            log: None,
            journal: None,
        };
        let (mut keep, mut tests, mut list, mut anew) = (false, 0, None, false);
        for o in &p.options {
            let value = o.value.unwrap_or_default();
            let text = value.to_string_lossy();
            let invalid = |what: &str| -> Read<Self> {
                let mut err = bu_sys::messages().lock();
                writeln!(
                    err,
                    "\nInvalid non-numeric argument to {what} (\"{text}\")\n"
                )?;
                Ok(Err(1))
            };
            let mode = match o.name {
                "f" => {
                    asked.force = true;
                    continue;
                }
                "v" => {
                    asked.verbose = true;
                    continue;
                }
                "t" => {
                    asked.times += 1;
                    continue;
                }
                "D" => {
                    asked.pack = true;
                    continue;
                }
                "c" => {
                    tests += 1;
                    continue;
                }
                "k" => {
                    keep = true;
                    continue;
                }
                "l" | "L" => {
                    list = Some(OsStr::to_owned(value));
                    anew |= o.name == "L";
                    continue;
                }
                "C" => {
                    let bare = text.strip_prefix('-').unwrap_or(&text);
                    let fd = number(bare).and_then(|n| i32::try_from(n).ok());
                    let Some(fd) = fd else {
                        return invalid("-C");
                    };
                    asked.progress = Some(if bare.len() < text.len() { -fd } else { fd });
                    continue;
                }
                "E" => {
                    if let Err(status) = asked.extended.read(&text)? {
                        return Ok(Err(status));
                    }
                    continue;
                }
                "z" => {
                    asked.log = Some(value.into());
                    continue;
                }
                "j" => {
                    asked.journal = Some(value.into());
                    continue;
                }
                "r" => continue,
                "b" => {
                    let Some(number) = number(&text) else {
                        return invalid("-b");
                    };
                    asked.superblock = Some(number);
                    continue;
                }
                "B" => {
                    let sizes = |n: &usize| n.is_power_of_two() && (1024..=1 << 16).contains(n);
                    asked.size = Some(number(&text).filter(sizes).ok_or_else(|| {
                        Error::other(format!("no filesystem has blocks of {text} bytes"))
                    })?);
                    continue;
                }
                "n" => Mode::Read,
                "y" => Mode::Yes,
                "p" | "a" => Mode::Preen,
                _ => unreachable!(),
            };
            if asked.mode != Mode::Ask && asked.mode != mode {
                return Err(Error::other(
                    "Only one of the options -p/-a, -n or -y may be specified.",
                ));
            }
            asked.mode = mode;
        }
        let reads = asked.mode == Mode::Read;
        for (first, second, both) in [
            ("-n", "-D", reads && asked.pack),
            ("-n", "-c", reads && tests > 0),
            ("-n", "-l/-L", reads && list.is_some()),
            ("-D", "-E fixes_only", asked.pack && asked.extended.fixes),
            (
                "-E bmap2extent",
                "fixes_only",
                asked.extended.convert && asked.extended.fixes,
            ),
            // What the device forgets, nothing can bring back.
            (
                "-z",
                "-E discard",
                asked.log.is_some() && asked.extended.discard,
            ),
        ] {
            if both {
                return Err(Error::other(format!(
                    "The {first} and {second} options are incompatible."
                )));
            }
        }
        if tests > 0 && list.is_some() {
            writeln!(
                bu_sys::messages(),
                "The -c and the -l/-L options may not be both used at the same time."
            )?;
            return Ok(Err(16));
        }
        if tests > 0 {
            asked.more = keep;
            asked.damaged = Some(Source::Test { write: tests > 1 });
        } else if let Some(path) = list {
            asked.more = !anew;
            asked.damaged = Some(Source::File(path));
        }
        Ok(Ok(asked))
    }
}
