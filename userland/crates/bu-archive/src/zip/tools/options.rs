//! The command line of zip(1). Short options have one or two letters and can
//! be grouped; the longer spelling wins, so -dc is one option and not -d -c.
use super::record::Form;
use super::*;

pub(super) const HELP: &str =
    "Usage: zip [OPTION ...] ARCHIVE [FILE ...] [-x PATTERN ...] [-i PATTERN ...]
Add files to ARCHIVE, or change, repair, or list it. - is a stream.
A bare zip packs standard input to standard output.

Choose what to do; the default adds and replaces entries:
  -u  replace older entries and add new files
  -f  replace older entries only
  -FS  match the files: replace changed entries and delete missing ones
  -d  delete entries that match the FILE patterns
  -U  copy matching entries to the --out archive
  -A  correct the offsets of a self-extracting archive
  -J  strip the data in front of an archive
  -F, -FF  repair a damaged archive, or salvage what can be read, to --out
  -sf, -su, -sU  list the entries to work on and stop

Choose files:
  -r, -R  recurse into directories, or match patterns below this one
  -i, -x PATTERN ...  include or exclude names; a lone @ ends the list
  -@  read names from standard input
  -t, -tt DATE  take files changed since, or before, mmddyyyy or yyyy-mm-dd
  -D  no entries for directories
  -y  store symbolic links as links
  -FI  read from named pipes
  -MM  stop when a FILE is missing or can't be read
  -nw, -ws  take names literally, or stop * at a slash

Choose what is stored:
  -0 to -9  store, or compress faster to better [6]
  -Z METHOD  store, deflate, or bzip2
  -n SUFFIXES  store names that end so (.gif:.zip)
  -j, -p  junk the directories of names, or keep them
  -k  use MS-DOS 8.3 names and attributes
  -l, -ll  convert the line ends of text to CR LF, or back
  -X  leave out times in seconds and owners
  -fd, -fz  write sizes behind the data as a stream does, or in ZIP64 fields
  -e, -P PASSWORD  encrypt files. -e asks for the password; other users can
      see the one behind -P. This old method is weak
  -c, -z  read comments for the entries, or for the archive

Choose the output:
  -O, --out FILE  write a new archive and leave ARCHIVE alone
  -DF  write only new and changed files to --out
  -g  grow the archive
  -s SIZE  split into volumes of SIZE, such as 100m; 0 joins them
  -sv  report each volume
  -sp, -sb  wait for Enter before each new volume, and ring the bell
  -b DIR  put the temporary file in DIR
  -o  give the archive the time of its newest entry
  -T, -TT COMMAND  test the new archive before keeping it
  -m  move: delete the files once the archive is in place

Report:
  -q, -v  say less, or more
  -db, -dc, -du, -dv  show bytes, counts, sizes, and volumes
  -dd, -dg, -ds SIZE  show a dot for every SIZE, by file or overall
  -lf FILE, -la, -li  log to FILE, append to it, and include messages
  -UN=ACTION  what to do about names in Unicode: quit, warn, ignore, no,
      escape, or utf8
  -sc, -sd  show the command line and stop, or show each step of the work
  -h, -h2, -L, -so, -v alone  help, more help, license, options, and version";

pub(super) const MORE: &str = "Usage: zip [OPTION ...] ARCHIVE [FILE ...]

Options may stand anywhere before --. Values follow directly, after =, or as
the next argument: -b/tmp, -b=/tmp, and -b /tmp are the same. Long names can
be cut short while they stay unique. A display option ends with - to turn it
off again. Words in ZIPOPT and ZIP are read before the command line.

Patterns:
  ?  any one character       *  any number of them, slashes too
  [a-f]  one of a list       [!a-f]  one not in the list
  Quote patterns so that zip and not the shell expands them.
  With -ws, * stops at a slash and ** does not. -R patterns always do so,
  and match any trailing part of a path.

Examples:
  zip -r site.zip site                 pack a directory
  zip -r src.zip . -i '*.c' '*.h'      pack chosen files below this directory
  zip -R src.zip '*.c' '*.h'           the same
  zip -FS -r site.zip site             make the archive match the files
  zip -d site.zip '*.bak'              delete entries
  zip -U site.zip '*.html' --out h.zip copy entries to another archive
  zip -r -DF site.zip site --out new.zip   pack what changed since site.zip
  zip -r -T -m old.zip logs            move files once the archive tests good
  zip -r -s 100m big.zip data          split into big.z01, big.z02, ..., big.zip
  zip -s 0 big.zip --out whole.zip     join a split archive
  zip -F bad.zip --out good.zip        repair; use -FF if that fails";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Flag,
    /// Can be turned off with a dash behind it.
    Toggle,
    Value,
    List,
    /// Known, so that its letters are not read as two other options.
    Refused,
}
use Kind::*;

struct Entry(&'static str, &'static str, Kind, &'static str);
const OPTIONS: &[Entry] = &[
    Entry("0", "store", Flag, "store"),
    Entry("1", "compress-1", Flag, "compress fastest"),
    Entry("2", "compress-2", Flag, "compress faster"),
    Entry("3", "compress-3", Flag, "compress at level 3"),
    Entry("4", "compress-4", Flag, "compress at level 4"),
    Entry("5", "compress-5", Flag, "compress at level 5"),
    Entry("6", "compress-6", Flag, "compress at level 6"),
    Entry("7", "compress-7", Flag, "compress at level 7"),
    Entry("8", "compress-8", Flag, "compress at level 8"),
    Entry("9", "compress-9", Flag, "compress best"),
    Entry("@", "names-stdin", Flag, "read names from standard input"),
    Entry("A", "adjust-sfx", Flag, "correct offsets behind a stub"),
    Entry("b", "temp-path", Value, "directory of the temporary file"),
    Entry("c", "entry-comments", Flag, "read entry comments"),
    Entry("d", "delete", Flag, "delete entries"),
    Entry("db", "display-bytes", Toggle, "show bytes done and left"),
    Entry("dc", "display-counts", Toggle, "show entries done and left"),
    Entry("dd", "display-dots", Toggle, "show dots for each file"),
    Entry(
        "dg",
        "display-globaldots",
        Toggle,
        "show dots for the archive",
    ),
    Entry("ds", "dot-size", Value, "bytes for each dot"),
    Entry("du", "display-usize", Toggle, "show uncompressed sizes"),
    Entry("dv", "display-volume", Toggle, "show volume numbers"),
    Entry("D", "no-dir-entries", Flag, "no entries for directories"),
    Entry("DF", "difference-archive", Flag, "write only changed files"),
    Entry("e", "encrypt", Flag, "encrypt entries, ask for password"),
    Entry("f", "freshen", Flag, "replace older entries"),
    Entry(
        "fd",
        "force-descriptors",
        Flag,
        "write sizes behind the data",
    ),
    Entry("fz", "force-zip64", Toggle, "use ZIP64 fields"),
    Entry("F", "fix", Flag, "repair an archive"),
    Entry("FF", "fixfix", Flag, "salvage an archive"),
    Entry("FI", "fifo", Toggle, "read named pipes"),
    Entry("FS", "filesync", Flag, "match the archive to the files"),
    Entry("g", "grow", Flag, "add to the archive"),
    Entry("h", "help", Flag, "help"),
    Entry("H", "", Flag, "help"),
    Entry("?", "", Flag, "help"),
    Entry("h2", "more-help", Flag, "more help"),
    Entry("i", "include", List, "include only matching names"),
    Entry("j", "junk-paths", Flag, "store names without directories"),
    Entry("J", "junk-sfx", Flag, "strip a stub"),
    Entry("k", "DOS-names", Flag, "store MS-DOS names"),
    Entry("l", "to-crlf", Flag, "convert LF to CR LF"),
    Entry("la", "log-append", Toggle, "append to the log"),
    Entry("lf", "logfile-path", Value, "log to this file"),
    Entry("li", "log-info", Toggle, "log messages too"),
    Entry("ll", "from-crlf", Flag, "convert CR LF to LF"),
    Entry("L", "license", Flag, "license"),
    Entry("m", "move", Flag, "delete files once packed"),
    Entry("mm", "", Refused, ""),
    Entry("MM", "must-match", Flag, "stop at a missing file"),
    Entry("n", "suffixes", Value, "suffixes to store"),
    Entry("nw", "no-wild", Flag, "take names and patterns literally"),
    Entry("o", "latest-time", Flag, "use the newest entry's time"),
    Entry(
        "O",
        "output-file",
        Value,
        "set out zipfile different than in zipfile",
    ),
    Entry("p", "paths", Flag, "store names with directories"),
    Entry(
        "P",
        "password",
        Value,
        "encrypt entries, option value is password",
    ),
    Entry("q", "quiet", Flag, "say less"),
    Entry("r", "recurse-paths", Flag, "recurse into directories"),
    Entry("R", "recurse-patterns", Flag, "match patterns below here"),
    Entry("RE", "regex", Flag, "allow [list] in patterns"),
    Entry("s", "split-size", Value, "bytes in each volume"),
    Entry("sb", "split-bell", Flag, "ring the bell for each volume"),
    Entry("sc", "show-command", Flag, "show the command line"),
    Entry("sd", "show-debug", Flag, "show each step"),
    Entry("sf", "show-files", Toggle, "list the entries to work on"),
    Entry("so", "show-options", Flag, "list the options"),
    Entry("sp", "split-pause", Flag, "wait before each volume"),
    Entry(
        "su",
        "show-unicode",
        Toggle,
        "list, with escaped Unicode too",
    ),
    Entry("sU", "show-just-unicode", Toggle, "list in escaped Unicode"),
    Entry("sv", "split-verbose", Flag, "report each volume"),
    Entry("t", "from-date", Value, "files changed since a date"),
    Entry("tt", "before-date", Value, "files changed before a date"),
    Entry("T", "test", Flag, "test the archive"),
    Entry("TT", "unzip-command", Value, "test with this command"),
    Entry("u", "update", Flag, "replace older entries and add files"),
    Entry("U", "copy-entries", Flag, "copy entries to a new archive"),
    Entry("UN", "unicode", Value, "handling of Unicode names"),
    Entry("v", "verbose", Flag, "say more"),
    Entry("ws", "wild-stop-dirs", Flag, "* stops at a slash"),
    Entry("x", "exclude", List, "exclude matching names"),
    Entry("X", "no-extra", Flag, "no extra fields"),
    Entry("y", "symlinks", Flag, "store links as links"),
    Entry("z", "archive-comment", Flag, "read an archive comment"),
    Entry("Z", "compression-method", Value, "store, deflate, or bzip2"),
];

/// The table that -so prints.
pub(super) fn listing() -> String {
    let mut text = String::from("available options:\n sh  long                val   description\n --  ----                ---   -----------\n");
    for Entry(short, long, kind, about) in OPTIONS {
        let value = match kind {
            Flag => "",
            Toggle => "neg",
            Value => "req",
            List => "list",
            Refused => continue,
        };
        text.push_str(&format!(" {short:<3} {long:<19} {value:<5} {about}\n"));
    }
    text
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Mode {
    #[default]
    Add,
    Update,
    Freshen,
    Sync,
    Delete,
    Copy,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Method {
    Store,
    #[default]
    Deflate,
    Bzip2,
}
/// Which text conversion to apply to files that hold text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ends {
    CrLf,
    Lf,
}
/// What -UN says about a Unicode name that doesn't belong to its entry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Unicode {
    Quit,
    #[default]
    Warn,
    Ignore,
    No,
    /// Warn, and show such a name with the numbers of its characters.
    Escape,
    Utf8,
}

pub(super) const MIB: u64 = 1 << 20;

pub(super) struct Options {
    flags: BTreeSet<&'static str>,
    pub mode: Mode,
    pub paths: Vec<Vec<u8>>,
    pub level: u8,
    pub method: Method,
    pub ends: Option<Ends>,
    pub suffixes: Vec<Vec<u8>>,
    pub include: Vec<Vec<u8>>,
    exclude: Vec<Vec<u8>>,
    pub since: Option<i64>,
    pub before: Option<i64>,
    pub dots: Option<u64>,
    /// Bytes in a volume; 0 asks for a single file.
    pub split: Option<u64>,
    pub temp: Option<PathBuf>,
    pub out: Option<Vec<u8>>,
    pub log: Option<Vec<u8>>,
    pub tester: Option<Vec<u8>>,
    pub unicode: Unicode,
    pub password: Option<Vec<u8>>,
    pub form: Form,
    /// How often -d, -f, -u, and -U were given.
    actions: usize,
    /// The options as typed, for -sc and the hint of an empty result.
    pub typed: Vec<Vec<u8>>,
}

/// Why the options are not taken.
#[derive(Debug)]
pub enum Refusal {
    /// Warnings, and then the reason.
    Words(Vec<Vec<u8>>),
    /// A file of patterns for this option does not open.
    Patterns(std::io::Error, &'static str, Vec<u8>),
}
impl From<Vec<Vec<u8>>> for Refusal {
    fn from(lines: Vec<Vec<u8>>) -> Self {
        Self::Words(lines)
    }
}

fn quoted(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// A name or pattern as the archive has it: without "/" and "./" in front.
pub(super) fn stored(word: &[u8]) -> &[u8] {
    let mut rest = word;
    while let Some(next) = rest.strip_prefix(b"./").or(rest.strip_prefix(b"/")) {
        rest = next;
    }
    rest
}

/// Match `*` within one path component, and `**` across them.
pub(super) fn matches_within(pattern: &[u8], name: &[u8]) -> bool {
    if let Some(at) = pattern.windows(2).position(|w| w == b"**") {
        let rest = pattern[at..].iter().position(|&b| b != b'*');
        let tail = rest.map_or(&[][..], |n| &pattern[at + n..]);
        return (0..=name.len()).any(|i| {
            matches_within(&pattern[..at], &name[..i])
                && (i..=name.len()).any(|j| matches_within(tail, &name[j..]))
        });
    }
    let mut names = name.split(|&b| b == b'/');
    pattern.split(|&b| b == b'/').all(|p| {
        names
            .next()
            .is_some_and(|n| bu_walk::matches_bytes(p, n, false))
    }) && names.next().is_none()
}

/// A size of at most 8 characters with a unit of k, m, g, or t. Bare numbers count MiB.
fn size(value: &[u8]) -> Option<u64> {
    if value.len() > 8 {
        return None;
    }
    let text = std::str::from_utf8(value).ok()?;
    let (number, shift) = match text.as_bytes().last()?.to_ascii_lowercase() {
        b'k' => (&text[..text.len() - 1], 10),
        b'm' => (&text[..text.len() - 1], 20),
        b'g' => (&text[..text.len() - 1], 30),
        b't' => (&text[..text.len() - 1], 40),
        _ => (text, 20),
    };
    if !number.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    number.parse::<u64>().ok()?.checked_mul(1 << shift)
}

/// Why a size was not read, with the warning that comes first for some.
fn unread_size(value: &[u8], reason: Vec<u8>, quiet: bool) -> Vec<Vec<u8>> {
    let warning: &[u8] = match value {
        _ if quiet => return vec![reason],
        [b'0'..=b'9', ..] if value.len() > 8 => b"Number too long to read (8 characters max): ",
        [b'0'..=b'9', ..] => return vec![reason],
        _ => b"Unable to read number (must start with digit): ",
    };
    vec![quoted(&[warning, value]), reason]
}

/// The start of a local day, or a time in it.
fn date(value: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(value).ok()?;
    let (day, time) = match text.split_once('T') {
        Some((day, time)) => (day, time.to_owned()),
        None => (text, String::from("00:00:00")),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let fields: Vec<&str> = day.split('-').collect();
    let (year, month, day) = match fields[..] {
        [all] if all.len() == 8 && digits(all) => (&all[4..], &all[..2], &all[2..4]),
        [y, m, d] if y.len() == 4 && digits(y) && digits(m) && digits(d) => (y, m, d),
        _ => return None,
    };
    let time = match time.bytes().filter(|&b| b == b':').count() {
        1 => format!("{time}:00"),
        _ => time,
    };
    // A day past the end of its month counts on into the next one.
    let day: i64 = day.parse().ok().filter(|d| (1..=31).contains(d))?;
    let first = zone()
        .parse(
            &format!("{year}-{month}-01 {time}"),
            Timestamp::new(0, 0).ok()?,
        )
        .ok()?;
    zone()
        .parse(
            &format!("{year}-{month}-{day:02} {time}"),
            Timestamp::new(0, 0).ok()?,
        )
        .map(Timestamp::seconds)
        .ok()
        .or(Some(first.seconds() + (day - 1) * 86400))
}

impl Options {
    pub fn has(&self, name: &str) -> bool {
        self.flags.contains(name)
    }
    /// Drop what has no use with -d, and tell whether there was any.
    pub fn drop_for_delete(&mut self) -> bool {
        let before = self.flags.len();
        self.flags.retain(|flag| !matches!(*flag, "m" | "r" | "R" | "c" | "z"));
        self.flags.len() < before
    }
    pub fn matches(&self, pattern: &[u8], name: &[u8]) -> bool {
        if self.has("nw") {
            pattern == name
        } else if self.has("ws") {
            matches_within(pattern, name)
        } else {
            bu_walk::matches_bytes(pattern, name, false)
        }
    }
    /// Whether the word `pattern` means the entry `name`. `exact` says that it is the
    /// whole name of an entry, as `[Content_Types].xml` is in an office file.
    pub fn picks(&self, pattern: &[u8], exact: bool, name: &[u8]) -> bool {
        if exact {
            pattern == name
        } else {
            self.matches(pattern, name)
        }
    }
    pub fn selected(&self, name: &[u8]) -> bool {
        let any = |list: &[Vec<u8>]| list.iter().any(|p| self.matches(p, name));
        (self.include.is_empty() || any(&self.include)) && !any(&self.exclude)
    }
    /// Whether -x leaves out all that the folder `name`, with its slash, holds.
    pub fn excluded_below(&self, name: &[u8]) -> bool {
        let end: &[u8] = if self.has("ws") { b"**" } else { b"*" };
        !self.has("nw")
            && self
                .exclude
                .iter()
                .any(|p| p.ends_with(end) && self.matches(p, name))
    }
    pub fn filters(&self) -> bool {
        !self.include.is_empty() || !self.exclude.is_empty()
    }
    pub fn in_time(&self, seconds: i64) -> bool {
        self.since.is_none_or(|t| seconds >= t) && self.before.is_none_or(|t| seconds < t)
    }
    /// The method and level for one name.
    pub fn compression(&self, name: &[u8]) -> (Method, u8) {
        let stored = self.level < 9 && self.suffixes.iter().any(|s| name.ends_with(s));
        if stored || self.level == 0 || self.method == Method::Store {
            (Method::Store, 0)
        } else {
            (self.method, self.level)
        }
    }

    /// Parse the words of ZIPOPT and ZIP, then the command line. An error is
    /// the reason alone, without zip's prefix.
    pub fn parse(argv: impl Iterator<Item = Vec<u8>>) -> std::result::Result<Self, Refusal> {
        let reason = |parts: &[&[u8]]| Refusal::from(vec![quoted(parts)]);
        let mut o = Self {
            flags: BTreeSet::new(),
            mode: Mode::Add,
            paths: Vec::new(),
            level: 6,
            method: Method::Deflate,
            ends: None,
            suffixes: [".Z", ".zip", ".zoo", ".arc", ".lzh", ".arj"]
                .map(|s| s.as_bytes().to_vec())
                .into(),
            include: Vec::new(),
            exclude: Vec::new(),
            since: None,
            before: None,
            dots: None,
            split: None,
            temp: None,
            out: None,
            log: None,
            tester: None,
            unicode: Unicode::Warn,
            password: None,
            form: Form::default(),
            actions: 0,
            typed: Vec::new(),
        };
        let words = ["ZIPOPT", "ZIP"]
            .iter()
            .filter_map(std::env::var_os)
            .flat_map(|v| {
                v.into_vec()
                    .split(u8::is_ascii_whitespace)
                    .filter(|w| !w.is_empty())
                    .map(<[u8]>::to_vec)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut args = words.into_iter().chain(argv).peekable();
        while let Some(arg) = args.next() {
            if arg == b"--" {
                if o.paths.is_empty() {
                    return Err(reason(&[b"can't use -- before archive name"]));
                }
                o.typed.push(arg);
                o.paths.extend(args.by_ref());
                break;
            }
            if arg.len() < 2 || arg[0] != b'-' {
                o.paths.push(arg);
                continue;
            }
            o.typed.push(arg.clone());
            // A long name stands alone; short ones share an argument.
            let mut rest = &arg[1..];
            let mut long = None;
            if let Some(name) = arg.strip_prefix(b"--") {
                let end = name.iter().position(|&b| b == b'=').unwrap_or(name.len());
                let (mut key, value) = name.split_at(end);
                if value.is_empty() && key.len() > 1 {
                    key = key.strip_suffix(b"-").unwrap_or(key);
                }
                let mut found: Vec<&Entry> = OPTIONS
                    .iter()
                    .filter(|e| !e.1.is_empty() && e.1.as_bytes().starts_with(key))
                    .collect();
                if let Some(&exact) = found.iter().find(|e| e.1.as_bytes() == key) {
                    found = vec![exact];
                }
                match found[..] {
                    [entry] => long = Some(entry),
                    [] => {
                        return Err(reason(&[b"long option '", key, b"' not supported"]));
                    }
                    _ => return Err(reason(&[b"long option '", key, b"' ambiguous"])),
                }
                rest = &name[key.len()..];
            }
            loop {
                let entry = match long {
                    Some(entry) => entry,
                    None => {
                        let find = |n: usize| {
                            rest.get(..n)
                                .and_then(|s| OPTIONS.iter().find(|e| e.0.as_bytes() == s))
                        };
                        let Some(entry) = find(2).or_else(|| find(1)) else {
                            return Err(reason(&[
                                b"short option '",
                                &rest[..1],
                                b"' not supported",
                            ]));
                        };
                        rest = &rest[entry.0.len()..];
                        entry
                    }
                };
                let Entry(id, _, kind, about) = *entry;
                let missing = || {
                    reason(&[
                        b"option '",
                        id.as_bytes(),
                        b"' (",
                        about.as_bytes(),
                        b") requires a value",
                    ])
                };
                match kind {
                    // The only one is -mm.
                    Refused => {
                        return Err(reason(&[b"-mm not supported, Must_Match is -MM"]));
                    }
                    Flag | Toggle => {
                        let off = rest.first() == Some(&b'-');
                        if off {
                            rest = &rest[1..];
                            if kind == Flag {
                                return Err(reason(&[
                                    b"option '",
                                    id.as_bytes(),
                                    b"' (",
                                    about.as_bytes(),
                                    b") not negatable",
                                ]));
                            }
                        }
                        o.set(id, !off);
                        if o.has("r") && o.has("R") {
                            return Err(reason(&[b"do not specify both -r and -R"]));
                        }
                    }
                    Value => {
                        let value = if rest.is_empty() {
                            let value = args.next().ok_or_else(missing)?;
                            o.typed.push(value.clone());
                            value
                        } else {
                            rest.strip_prefix(b"=").unwrap_or(rest).to_vec()
                        };
                        if id == "P" {
                            // Neither the log nor a message shows it.
                            let last = o.typed.last_mut().expect("the option was typed");
                            last.truncate(last.len() - value.len());
                            last.extend(b"***");
                        }
                        o.value(id, value)?;
                        break;
                    }
                    List => {
                        let mut list = Vec::new();
                        if !rest.is_empty() {
                            list.push(rest.strip_prefix(b"=").unwrap_or(rest).to_vec());
                        } else {
                            while let Some(p) = args.next_if(|p| p.len() < 2 || p[0] != b'-') {
                                o.typed.push(p.clone());
                                if p == b"@" {
                                    break;
                                }
                                list.push(p);
                            }
                        }
                        if list.is_empty() {
                            return Err(missing());
                        }
                        // @FILE names a file of patterns.
                        for pattern in list {
                            let target = if id == "x" {
                                &mut o.exclude
                            } else {
                                &mut o.include
                            };
                            let Some(file) = pattern.strip_prefix(b"@") else {
                                target.push(stored(&pattern).to_vec());
                                continue;
                            };
                            let data = fs::read(path(file))
                                .map_err(|e| Refusal::Patterns(e, id, pattern.clone()))?;
                            target.extend(
                                data.split(|&b| b == b'\n')
                                    .map(|l| stored(l.strip_suffix(b"\r").unwrap_or(l)).to_vec())
                                    .filter(|l| !l.is_empty()),
                            );
                        }
                        break;
                    }
                }
                if rest.is_empty() {
                    break;
                }
                if long.is_some() {
                    return Err(reason(&[
                        b"option '",
                        id.as_bytes(),
                        b"' (",
                        about.as_bytes(),
                        b") does not allow a value",
                    ]));
                }
            }
        }
        o.agree().map_err(|text| reason(&[text.as_bytes()]))?;
        Ok(o)
    }
    /// Refuse options that say different things about what to do.
    fn agree(&self) -> std::result::Result<(), &'static str> {
        let fixes = self.has("F") || self.has("FF");
        if self.has("DF") && (self.has("d") || self.has("U")) {
            return Err("can't use --diff (-DF) with -d or -U");
        }
        if self.has("DF") && fixes {
            return Err("can't use --diff (-DF) with fix (-F or -FF)");
        }
        // An action without files to act on changes nothing in a repair.
        if fixes && self.actions < 2 && (self.paths.len() > 1 || self.has("@")) {
            return Err("no other actions allowed when fixing archive (-F or -FF)");
        }
        if self.has("FS") && (self.actions > 0 || self.has("g") || fixes) {
            return Err("can't use -d, -f, -u, -U, or -g with filesync -FS\n");
        }
        if self.actions > 1 {
            return Err("specify just one action");
        }
        Ok(())
    }

    fn set(&mut self, id: &'static str, on: bool) {
        if matches!(id, "d" | "f" | "u" | "U") {
            self.actions += 1;
        }
        match id {
            "u" => self.mode = Mode::Update,
            "f" => self.mode = Mode::Freshen,
            "FS" => self.mode = Mode::Sync,
            "d" => self.mode = Mode::Delete,
            "fd" => self.form.descriptors = true,
            "U" => self.mode = Mode::Copy,
            "l" => self.ends = Some(Ends::CrLf),
            "ll" => self.ends = Some(Ends::Lf),
            "p" => {
                self.flags.remove("j");
            }
            "j" => {
                self.flags.remove("p");
            }
            // The last of these two counts.
            "q" => {
                self.flags.remove("v");
            }
            "v" => {
                self.flags.remove("q");
            }
            _ => {}
        }
        if let [level @ b'0'..=b'9'] = *id.as_bytes() {
            self.level = level - b'0';
            // Only -Z compresses again after -0.
            if level == b'0' {
                self.method = Method::Store;
            }
        }
        if id == "fz" {
            self.form.zip64 = Some(on);
        }
        if on {
            self.flags.insert(id);
        } else if matches!(id, "sf" | "su" | "sU") {
            // A listing turned off still shows its total.
            self.flags.extend(["sf", "total"]);
        } else {
            self.flags.remove(id);
        }
    }

    pub fn lists(&self) -> bool {
        self.has("sf") || self.has("su") || self.has("sU")
    }
    /// The bytes that each dot stands for.
    pub fn dot_size(&self) -> Option<u64> {
        let shown = self.has("dd") || self.has("dg") || self.dots.is_some();
        Some(self.dots.unwrap_or(10 * MIB)).filter(|&n| shown && n > 0)
    }

    fn value(&mut self, id: &'static str, value: Vec<u8>) -> std::result::Result<(), Vec<Vec<u8>>> {
        let wrong = |parts: &[&[u8]]| vec![quoted(parts)];
        self.flags.insert(id);
        match id {
            "b" => self.temp = Some(path(&value).to_owned()),
            "P" if value.is_empty() => {
                return Err(wrong(&[b"zero length password not allowed"]));
            }
            "P" => self.password = Some(value),
            "O" => self.out = Some(value),
            "lf" => self.log = Some(value),
            "TT" => self.tester = Some(value),
            "n" => {
                self.suffixes = value
                    .split(|&b| b == b':')
                    .filter(|s| !s.is_empty())
                    .map(<[u8]>::to_vec)
                    .collect();
            }
            "ds" => {
                let bytes = size(&value).ok_or_else(|| {
                    let text = b"option -ds (--dot-size) has bad size:  '";
                    unread_size(&value, quoted(&[text, &value, b"'"]), self.has("q"))
                })?;
                if (1..32 << 10).contains(&bytes) {
                    return Err(wrong(&[
                        b"dot size must be at least 32 KB:  '",
                        &value,
                        b"'",
                    ]));
                }
                self.dots = Some(bytes);
            }
            "s" => {
                let bytes = if value == b"-" { Some(0) } else { size(&value) };
                let bytes = bytes.ok_or_else(|| {
                    let reason = quoted(&[b"bad split size:  '", &value, b"'"]);
                    unread_size(&value, reason, self.has("q"))
                })?;
                if (1..64 << 10).contains(&bytes) {
                    return Err(wrong(&[b"minimum split size is 64 KB:  '", &value, b"'"]));
                }
                self.split = Some(bytes);
            }
            "t" | "tt" => {
                let time = date(&value).ok_or_else(|| {
                    wrong(&[
                        b"invalid date entered for -",
                        id.as_bytes(),
                        b" option - use mmddyyyy or yyyy-mm-dd",
                    ])
                })?;
                if id == "t" {
                    self.since = Some(time);
                } else {
                    self.before = Some(time);
                }
            }
            "UN" => {
                self.unicode = match value.first().map(u8::to_ascii_lowercase) {
                    Some(b'q') => Unicode::Quit,
                    Some(b'w') => Unicode::Warn,
                    Some(b'e') => Unicode::Escape,
                    Some(b'i') => Unicode::Ignore,
                    Some(b'n') => Unicode::No,
                    Some(b'u') => Unicode::Utf8,
                    _ => {
                        return Err(vec![
                            quoted(&[
                                b"-UN must be Quit, Warn, Ignore, No, Escape, or UTF8: ",
                                &value,
                            ]),
                            b"-UN (unicode) bad value".to_vec(),
                        ])
                    }
                }
            }
            "Z" => {
                let name = value.to_ascii_lowercase();
                self.method = match &name[..] {
                    [] => None,
                    n if b"store".starts_with(n) => Some(Method::Store),
                    n if b"deflate".starts_with(n) => Some(Method::Deflate),
                    n if b"bzip2".starts_with(n) => Some(Method::Bzip2),
                    _ => None,
                }
                .ok_or_else(|| {
                    vec![
                        b"valid compression methods are:  store, deflate, bzip2".to_vec(),
                        quoted(&[b"unknown compression method found:  ", &value]),
                        b"Option -Z (--compression-method):  unknown method".to_vec(),
                    ]
                })?;
            }
            _ => {}
        }
        Ok(())
    }
}
