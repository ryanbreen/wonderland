//! Program fragments stay in command-line order. An include, unlike -f,
//! doesn't consume the position of the main program. See the GNU Awk
//! User's Guide, sections 2.2, 2.5.1 and 2.7.
use super::{
    inplace, modules,
    parser::{own_word, unescape, KEYWORDS},
    raw, syntax,
    value::set_point,
    ByteSlice, OsStr, OsStrExt, OsStringExt,
};
use bu_bytes::Charset;
use bu_opt::{
    Arg::{self, Flag, Optional, Required},
    Spec,
};
use std::{
    collections::HashSet,
    env,
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Default)]
pub struct Config {
    pub version: &'static str,
    pub source: String,
    pub args: Vec<Vec<u8>>,
    pub vars: Vec<(String, Vec<u8>)>,
    pub csv: bool,
    pub big: bool,
    pub bytes: bool,
    /// In the C locale, case is a matter of ASCII. With -b alone it is one of
    /// Latin-1 too.
    pub ascii: bool,
    pub posix: bool,
    pub traditional: bool,
    pub sandbox: bool,
    pub exec: bool,
    pub non_decimal: bool,
    /// Numbers have the decimal point of the locale.
    pub numeric: bool,
    pub dump: Option<OsString>,
    pub pretty: Option<OsString>,
    pub profile: Option<OsString>,
    pub pot: bool,
    /// Run the program under the debugger, with the commands of a file if it is not empty.
    pub debug: Option<OsString>,
    /// Show the name of each instruction before it runs.
    pub trace: bool,
    pub lint: Lint,
    /// Modules loaded with -l or @load, and libraries read with -i or @include.
    pub modules: Vec<String>,
    pub libraries: Vec<String>,
    /// Where the source has the library that edits in place.
    pub inplace: Option<usize>,
    /// Where the source has each @namespace that only puts the namespace back
    /// after a file.
    pub implied: Vec<usize>,
    /// Program files, and the file and line of each line of the source. The
    /// first file is the command line.
    pub files: Vec<String>,
    /// The program files as they ended, so that one comes behind those that it includes.
    pub ended: Vec<usize>,
    /// What each of these files holds.
    pub texts: Vec<String>,
    pub lines: Vec<(usize, usize)>,
    /// Where rules and functions have to be whole, in the order of the text.
    pub ends: Vec<End>,
    /// What --lint says of the sources themselves, in the order of the text.
    pub notes: Vec<Note>,
    /// For each source file, the file and the line that includes it.
    pub included: Vec<Option<(usize, usize)>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Lint {
    #[default]
    Off,
    On,
    Fatal,
    Invalid,
    NoExtensions,
    Old,
}

impl Config {
    /// The name messages start with.
    pub fn name(&self) -> String {
        self.args
            .first()
            .map_or_else(String::new, |s| s.diagnostic().to_string())
    }
    /// Name a line of the source.
    pub fn place(&self, line: usize) -> String {
        match self.lines.get(line.wrapping_sub(1)) {
            Some(&(file, line)) if file > 0 => format!("{}:{line}", self.files[file]),
            Some(&(_, line)) => format!("cmd. line:{line}"),
            None => format!("cmd. line:{line}"),
        }
    }
}

const OPTIONS: &[(char, &str, Arg, &str)] = &[
    (
        'F',
        "field-separator",
        Required,
        "Set FS before running BEGIN",
    ),
    (
        'v',
        "assign",
        Required,
        "Set NAME=VALUE before running BEGIN",
    ),
    ('f', "file", Required, "Read program text from a file or -"),
    ('e', "source", Required, "Append program text"),
    (
        'E',
        "exec",
        Required,
        "Read a program file and treat all remaining arguments as paths",
    ),
    (
        'i',
        "include",
        Required,
        "Read a library once using AWKPATH",
    ),
    (
        'k',
        "csv",
        Flag,
        "Parse comma-separated records with quoted fields",
    ),
    ('b', "characters-as-bytes", Flag, "Count bytes in strings"),
    ('c', "traditional", Flag, "Use traditional awk rules"),
    ('P', "posix", Flag, "Use POSIX awk rules"),
    (
        'r',
        "re-interval",
        Flag,
        "Allow interval quantifiers (default)",
    ),
    (
        'S',
        "sandbox",
        Flag,
        "Forbid external commands and redirections",
    ),
    (
        'M',
        "bignum",
        Flag,
        "Compute with integers and fractions of any precision",
    ),
    (
        'n',
        "non-decimal-data",
        Flag,
        "Read octal and hex numbers in data",
    ),
    ('N', "use-lc-numeric", Flag, "Use the system decimal point"),
    (
        'L',
        "lint",
        Optional,
        "Warn about portability (fatal, invalid, or no-ext)",
    ),
    (
        't',
        "lint-old",
        Flag,
        "Warn about features absent from early awk",
    ),
    (
        'd',
        "dump-variables",
        Optional,
        "List final globals in a file (default awkvars.out)",
    ),
    (
        'o',
        "pretty-print",
        Optional,
        "Write formatted source without running it",
    ),
    (
        'g',
        "gen-pot",
        Flag,
        "Extract strings marked for translation",
    ),
    ('O', "optimize", Flag, "Allow optimization (default)"),
    ('s', "no-optimize", Flag, "Interpret without optimization"),
    ('l', "load", Required, "Load a module of functions"),
    (
        'D',
        "debug",
        Optional,
        "Debug the program, with commands from a file or from standard input",
    ),
    (
        'p',
        "profile",
        Optional,
        "Run, then write the source with counts",
    ),
    ('I', "trace", Flag, "Show the name of each inner instruction as it runs"),
    ('C', "copyright", Flag, "Show license information"),
    ('V', "version", Flag, "Show version information"),
    ('h', "help", Flag, "Show this summary"),
];

fn help(name: &str) -> String {
    let mut s=format!("Usage: {name} [OPTIONS] [--] 'PROGRAM' [FILE | NAME=VALUE]...\n       {name} [OPTIONS] -f SCRIPT [--] [FILE | NAME=VALUE]...\nRun pattern-action rules on successive records. With no files, read standard input.\n");
    for &(ch, long, arg, desc) in OPTIONS {
        let suffix = match arg {
            Flag => "",
            Required => " ARG",
            Optional => "[=ARG]",
        };
        s.push_str(&format!(
            "  -{ch}, {:31} {desc}\n",
            format!("--{long}{suffix}")
        ));
    }
    s.push_str("  -W OPTION                        Select a long option by name\n  --                               End option processing\n");
    s
}

fn output(s: impl AsRef<[u8]>) -> Result<Option<Config>, Vec<u8>> {
    bu_diag::stdout(|out| out.write_all(s.as_ref())).map_err(|e| {
        let why = bu_diag::write_reason(&e).unwrap_or_default();
        format!("warning: error writing standard output: {why}")
    })?;
    Ok(None)
}

/// Whether NAME can be a variable's, with a namespace in front or without.
pub fn is_name(name: &str) -> bool {
    let legal = |part: &str| {
        let mut bytes = part.bytes();
        bytes
            .next()
            .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
            && bytes.all(|b| b == b'_' || b.is_ascii_alphanumeric())
    };
    let (space, id) = name.split_once("::").unwrap_or(("awk", name));
    legal(space) && legal(id)
}

pub fn assignment(word: &[u8], cfg: &Config) -> Option<(String, Vec<u8>)> {
    let sep = word.iter().position(|&b| b == b'=')?;
    let name = std::str::from_utf8(&word[..sep]).ok()?;
    let value = &word[sep + 1..];
    // A namespace can stand in front.
    let (space, id) = name.split_once("::").unwrap_or(("awk", name));
    if !is_name(name) {
        return None;
    }
    Some((
        if space == "awk" { id } else { name }.into(),
        unescape(value, cfg),
    ))
}

/// Does the assignment WORD name a word or a function of the language?
pub fn reserved(word: &[u8], cfg: &Config) -> bool {
    let name = word.split(|&b| b == b'=').next().unwrap_or_default();
    std::str::from_utf8(name).is_ok_and(|name| {
        (KEYWORDS.contains(&name) || crate::code::builtin(name).is_some())
            && (own_word(name) || !cfg.traditional)
            && !(cfg.posix && name == "func")
    })
}

/// Refuse a namespace in an assignment where there are none.
pub fn unqualified(word: &[u8], traditional: bool) -> Option<String> {
    let name = word.split(|&b| b == b'=').next()?;
    let refused = traditional && word.contains(&b'=') && name.windows(2).any(|w| w == b"::");
    refused.then(|| {
        let name = name.diagnostic();
        format!("error: identifier {name}: qualified names not allowed in traditional / POSIX mode")
    })
}

/// The end of a source, or of its part in front of a directive.
#[derive(Clone, Default)]
pub struct End {
    pub at: usize,
    /// Whether the source ended within a line.
    pub cut: bool,
    /// What is wrong if more has to come: the directive cannot stand there.
    pub directive: Option<String>,
}

/// Something --lint says once the text up to AT is read.
#[derive(Clone)]
pub struct Note {
    pub at: usize,
    pub place: Option<String>,
    pub text: String,
    /// Only gawk has it.
    pub extension: bool,
}

#[derive(Default)]
struct Sources {
    /// What gawk is called.
    name: String,
    loaded: HashSet<PathBuf>,
    text: String,
    modules: Vec<String>,
    libraries: Vec<String>,
    implied: Vec<usize>,
    traditional: bool,
    inplace: Option<usize>,
    /// The place and the line of the first @include or @load.
    directive: Option<(String, String)>,
    /// The place behind the first @load.
    load: Option<String>,
    files: Vec<String>,
    ended: Vec<usize>,
    texts: Vec<String>,
    lines: Vec<(usize, usize)>,
    ends: Vec<End>,
    notes: Vec<Note>,
    included: Vec<Option<(usize, usize)>>,
    /// Where the file is included that is read next.
    from: Option<(usize, usize)>,
}

/// Find a source in the folders of AWKPATH. Without one the result is empty,
/// which no file is called.
fn locate(name: &OsStr, traditional: bool) -> PathBuf {
    if name.as_bytes().contains(&b'/') {
        let path = PathBuf::from(name);
        let mut longer = name.to_owned();
        longer.push(".awk");
        let longer = PathBuf::from(longer);
        // The name as it stands comes first.
        return if traditional || path.exists() || !longer.exists() {
            path
        } else {
            longer
        };
    }
    let search = env::var_os("AWKPATH")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ".:/usr/share/awk".into());
    let suffixes: &[&str] = if traditional { &[""] } else { &["", ".awk"] };
    for suffix in suffixes {
        for dir in env::split_paths(&search) {
            let mut file = name.to_owned();
            file.push(suffix);
            let path = dir.join(file);
            // A pipe can hold a program, and reading a directory says what is wrong.
            // The library for editing in place is always there.
            if path.exists() || path == Path::new(inplace::LIBRARY) {
                return path;
            }
        }
    }
    PathBuf::new()
}

const OBSOLETE: &str =
    "The time extension is obsolete. Use the timex extension from gawkextlib instead.";
const NO_NEWLINE: &str = "source file does not end in newline";

fn load_error(module: &[u8]) -> Vec<u8> {
    [
        b"fatal: cannot open shared library \x60".as_slice(),
        module,
        b"' for reading: No such file or directory",
    ]
    .concat()
}

/// Say that a directive of LINE cannot stand at PLACE, behind GAP.
fn misplaced(name: &str, place: &str, line: &str, gap: &str) -> String {
    let gap = gap.chars().map(|c| if c == '\t' { c } else { ' ' });
    let gap: String = gap.collect();
    let line = raw(line).diagnostic().to_string();
    format!("{place}: {line}\n{name}: {place}: {gap}^ syntax error")
}

/// Read a namespace directive.
fn namespace(line: &str) -> Option<&str> {
    let name = line.strip_prefix("@namespace")?.trim_ascii_start();
    name.strip_prefix('"')?.split('"').next()
}

impl Sources {
    fn place(&self, file: usize, line: usize) -> String {
        let name = if file == 0 {
            "cmd. line"
        } else {
            &self.files[file]
        };
        format!("{name}:{line}")
    }
    fn note(&mut self, place: Option<String>, text: &str, extension: bool) {
        self.notes.push(Note {
            at: self.text.len(),
            place,
            text: text.to_owned(),
            extension,
        });
    }
    /// Note the word of a directive that is the first of its kind.
    fn note_directive(&mut self, word: &str, file: usize, line: usize) {
        let text = format!("`{word}' is a gawk extension");
        if self.notes.iter().all(|n| n.text != text) {
            let place = self.place(file, line);
            self.note(Some(place), &text, true);
        }
    }
    /// Load MODULE for GAWK, which calls the place AT.
    fn load(&mut self, module: &[u8], gawk: &str, at: &str) -> Result<(), Vec<u8>> {
        let name = module.diagnostic().to_string();
        if !modules::known(&name) {
            return Err(load_error(module));
        }
        if !self.modules.contains(&name) {
            if name == "time" {
                bu_sys::eprintln!("{gawk}: {at}warning: {OBSOLETE}");
            }
            self.modules.push(name);
        }
        Ok(())
    }
    fn library(&mut self, name: &OsStr, depth: usize) -> Result<(), Vec<u8>> {
        self.libraries
            .push(name.as_bytes().diagnostic().to_string());
        self.file(name, true, depth)
    }
    fn file(&mut self, name: &OsStr, once: bool, depth: usize) -> Result<(), Vec<u8>> {
        let stdin = name == "-" || name == "/dev/stdin";
        let path = if stdin {
            PathBuf::from("-")
        } else {
            locate(name, self.traditional)
        };
        // Our own library stands for the one of the system.
        let short = !self.traditional && path == Path::new(inplace::LIBRARY).with_extension("");
        let own = short || path == Path::new(inplace::LIBRARY);
        let path = if own { inplace::LIBRARY.into() } else { path };
        let identity = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !self.loaded.insert(identity) && (once || own) {
            return Ok(());
        }
        if depth > 128 {
            return Err("fatal: too many nested includes".into());
        }
        if own {
            self.files.push(name.as_bytes().diagnostic().to_string());
            self.inplace = Some(self.text.len());
            let file = self.files.len() - 1;
            self.append(&inplace::text(), file, depth)?;
            self.ended.push(file);
            return Ok(());
        }
        let mut src = Vec::new();
        let failed = |before: &[&[u8]], after: &str, e: io::Error| {
            let mut text = before.concat();
            text.extend([b"\x60", name.as_bytes(), b"'", after.as_bytes()].concat());
            text.extend([b": ", bu_diag::file_error(&e).as_bytes()].concat());
            text
        };
        let unreadable = |e| {
            let at = [name.as_bytes(), b":1: error: cannot read source file "];
            failed(&at, "", e)
        };
        let mut file: Box<dyn io::Read> = if stdin {
            Box::new(bu_sys::stdin().map_err(unreadable)?)
        } else {
            let open = |e| failed(&[b"fatal: cannot open source file "], " for reading", e);
            Box::new(fs::File::open(&path).map_err(open)?)
        };
        file.read_to_end(&mut src).map_err(unreadable)?;
        let file = self.files.len();
        self.files.push(name.as_bytes().diagnostic().to_string());
        self.included.resize(file, None);
        let from = self.from.take();
        self.included.push(from);
        let text = syntax(&src);
        if text.is_empty() {
            let empty = format!("source file `{}' is empty", self.files[file]);
            self.note(None, &empty, false);
            self.note(None, NO_NEWLINE, false);
        }
        self.append(&text, file, depth)?;
        if !text.is_empty() && !text.ends_with('\n') {
            let place = self.place(file, text.lines().count());
            // The newline after it is ours.
            self.note(Some(place), NO_NEWLINE, false);
        }
        self.ended.push(file);
        self.texts.resize(self.files.len(), String::new());
        self.texts[file] = text;
        Ok(())
    }

    fn append(&mut self, src: &str, file: usize, depth: usize) -> Result<(), Vec<u8>> {
        let mut space = "awk";
        for (number, line) in src.lines().enumerate() {
            let place = (file, number + 1);
            if let Some(name) = namespace(line) {
                space = name;
            }
            let mut rest = line;
            loop {
                let start = rest.trim_ascii_start();
                let (prefix, arg) = if let Some(arg) = start.strip_prefix("@include") {
                    ("include", arg)
                } else if let Some(arg) = start.strip_prefix("@load") {
                    ("load", arg)
                } else {
                    break;
                };
                let Some((name, tail)) = arg
                    .trim_ascii_start()
                    .strip_prefix('"')
                    .and_then(|s| s.split_once('"'))
                else {
                    break;
                };
                let tail = tail.trim_ascii_start();
                if !matches!(tail.chars().next(), None | Some('#' | ';')) {
                    break;
                }
                let tail = tail.trim_start_matches(';');
                let name = raw(name);
                let at = self.place(file, place.1);
                let gap = &line[..line.len() - start.len() + 1];
                self.ends.push(End {
                    at: self.text.len(),
                    cut: false,
                    directive: Some(misplaced(&self.name, &at, line, gap)),
                });
                if self.directive.is_none() {
                    self.directive = Some((self.place(file, place.1), line.to_owned()));
                }
                let next = place.1 + usize::from(tail.is_empty());
                let next = self.place(file, next);
                if prefix == "load" && self.load.is_none() {
                    self.load = Some(next.clone());
                }
                self.note_directive(prefix, file, place.1);
                let read = if prefix == "load" {
                    let gawk = self.name.clone();
                    self.load(&name, &gawk, &format!("{next}: "))
                } else {
                    self.from = (file > 0).then_some(place);
                    let read = self.library(OsStr::from_bytes(&name), depth + 1);
                    // One that is loaded already was not read.
                    self.from = None;
                    read
                };
                read.map_err(|e| {
                    // Any other has its own place.
                    let Some(text) = e.strip_prefix(b"fatal: ".as_slice()) else {
                        return e;
                    };
                    let at = format!("{}: error: ", self.place(file, place.1));
                    [at.as_bytes(), text].concat()
                })?;
                // The library had a namespace of its own.
                if space != "awk" {
                    self.implied.push(self.text.len());
                    self.text.push_str(&format!("@namespace \"{space}\";"));
                }
                rest = tail;
            }
            self.text.push_str(rest);
            self.text.push('\n');
            self.lines.push(place);
        }
        self.ends.push(End {
            at: self.text.len(),
            cut: !src.ends_with('\n'),
            directive: None,
        });
        if space != "awk" {
            self.implied.push(self.text.len());
            self.text.push_str("@namespace \"awk\"\n");
            self.lines.push((file, src.lines().count()));
        }
        Ok(())
    }
}

// Limit each getopt call to one option word and its possible argument.
// This preserves clusters and long abbreviations while allowing -E to
// stop option processing even when the next word looks like a flag.
fn takes_next(word: &str) -> bool {
    if let Some(long) = word.strip_prefix("--") {
        return OPTIONS
            .iter()
            .any(|&(_, s, a, _)| s.starts_with(long) && a == Required);
    }
    let mut chars = word[1..].chars();
    while let Some(c) = chars.next() {
        if let Some(&(_, _, arg, _)) = OPTIONS.iter().find(|&&(short, _, _, _)| short == c) {
            if arg != Flag {
                return arg == Required && chars.as_str().is_empty();
            }
        }
    }
    false
}

pub fn parse(
    version: &'static str,
    mut argv: impl Iterator<Item = OsString>,
) -> Result<Option<Config>, (u8, Vec<u8>)> {
    let path = argv.next().unwrap_or_default();
    let name = Path::new(&path).file_name().unwrap_or(OsStr::new("gawk"));
    parse_options(name, version, &argv.collect::<Vec<_>>()).map_err(|e| {
        let status = if e.starts_with(b"fatal:") || e.windows(7).any(|w| w == b": fatal") {
            2
        } else {
            1
        };
        (status, [name.as_bytes(), b": ", &e, b"\n"].concat())
    })
}

fn parse_options(
    program: &OsStr,
    version: &'static str,
    mut args: &[OsString],
) -> Result<Option<Config>, Vec<u8>> {
    let display = program.as_bytes().diagnostic().to_string();
    let name = display.as_str();
    let specs: Vec<_> = OPTIONS
        .iter()
        .map(|&(ch, long, arg, _)| Spec::new(long, Some(ch), arg))
        .collect();
    let mut config = Config {
        version,
        posix: env::var_os("POSIXLY_CORRECT").is_some(),
        args: vec![program.as_bytes().to_vec()],
        ..Config::default()
    };
    let mut assignments = Vec::new();
    let mut sources = Sources {
        files: vec![String::new()],
        name: display.clone(),
        ..Sources::default()
    };
    let mut main = false;
    let mut loads = false;
    let mut listings = Vec::new();
    while let Some(arg) = args.first() {
        if config.exec {
            break;
        }
        let word = syntax(arg.as_bytes());
        if word == "--" {
            args = &args[1..];
            break;
        }
        if !word.starts_with('-') || word == "-" {
            break;
        }
        let word = if let Some(suffix) = word.strip_prefix("-W") {
            let long = if suffix.is_empty() {
                args = &args[1..];
                &syntax(
                    args.first()
                        .ok_or("option requires an argument -- 'W'")?
                        .as_bytes(),
                )
            } else {
                suffix
            };
            format!("--{long}")
        } else {
            word
        };
        let count = if args.len() > 1 && takes_next(&word) {
            2
        } else {
            1
        };
        let mut words = args[..count].to_vec();
        words[0] = OsString::from_vec(raw(&word));
        let options = match bu_opt::parse(&specs, &words, true) {
            Ok(parsed) => parsed.options,
            Err(e)
                if main
                    && !config.posix
                    && (e.starts_with("invalid option")
                        || e.starts_with("unrecognized option")) =>
            {
                break
            }
            Err(e) => {
                return Err(format!("{e}\nTry '{name} --help' for more information.").into_bytes())
            }
        };
        args = &args[count..];
        for opt in options {
            let value = opt.value.unwrap_or_default();
            let bytes = value.as_bytes();
            let s = syntax(bytes);
            match opt.name {
                "help" => return output(help(name)),
                "version" => return output(format!("{}\n", bu_diag::version_text(name, version))),
                "copyright" => return output(format!("Wonderland gawk\n{}", bu_diag::LICENSE)),
                "assign" | "field-separator" => assignments.push((opt.name, bytes.to_vec())),
                "file" | "exec" | "include" => {
                    if opt.name == "include" {
                        sources.library(value, 0)?;
                    } else {
                        sources.file(value, false, 0)?;
                        main = true;
                    }
                    config.exec = opt.name == "exec";
                }
                "source" if s.is_empty() => {
                    bu_sys::eprintln!("{name}: warning: empty argument to `-e/--source' ignored");
                }
                "source" => {
                    sources.append(&s, 0, 0)?;
                    main = true;
                }
                "posix" => config.posix = true,
                "traditional" => {
                    config.traditional = true;
                    sources.traditional = true;
                }
                "sandbox" => config.sandbox = true,
                "bignum" => config.big = true,
                "non-decimal-data" => config.non_decimal = true,
                "csv" => config.csv = true,
                "characters-as-bytes" => config.bytes = true,
                "load" => {
                    sources.load(bytes, name, "")?;
                    loads = true;
                }
                "debug" => config.debug = Some(value.to_owned()),
                "trace" => config.trace = true,
                "dump-variables" => {
                    config.dump = Some(if value.is_empty() {
                        "awkvars.out".into()
                    } else {
                        value.to_owned()
                    })
                }
                "lint-old" => config.lint = Lint::Old,
                "lint" => {
                    config.lint = match s.as_str() {
                        "fatal" => Lint::Fatal,
                        "invalid" => Lint::Invalid,
                        "no-ext" => Lint::NoExtensions,
                        _ => Lint::On,
                    }
                }
                "pretty-print" | "profile" => {
                    let file = Some(if value.is_empty() {
                        OsString::from("awkprof.out")
                    } else {
                        value.to_owned()
                    });
                    listings.extend(file.clone());
                    if opt.name == "profile" {
                        config.profile = file;
                    } else {
                        config.pretty = file;
                    }
                }
                "gen-pot" => config.pot = true,
                "use-lc-numeric" => config.numeric = true,
                // Intervals are always enabled, and evaluation has no
                // optimizer. The manual page says so.
                "re-interval" | "optimize" | "no-optimize" => {}
                _ => unreachable!(),
            }
        }
    }
    if !main {
        let (program, remaining) = args
            .split_first()
            .ok_or_else(|| format!("missing program\nTry '{name} --help' for more information."))?;
        if program.is_empty() {
            for text in ["empty program text on command line", NO_NEWLINE] {
                sources.note(Some(sources.place(0, 1)), text, false);
            }
        }
        sources.append(&syntax(program.as_bytes()), 0, 0)?;
        args = remaining;
    }
    if config.debug.is_some() {
        // A session writes neither.
        (config.pretty, config.profile) = (None, None);
    }
    if config.profile.is_some() && config.pretty.take().is_some() {
        // The profile goes to the file named last, and the others are empty.
        bu_sys::eprintln!("{name}: warning: `--profile' overrides `--pretty-print'");
        config.profile = listings.pop();
        for file in listings {
            let screen = file == "-" || file == "/dev/stdout";
            if !screen && Some(&file) != config.profile.as_ref() {
                let _ = fs::write(file, "");
            }
        }
    }
    let mut overrides = Vec::new();
    if config.posix && config.traditional {
        overrides.push("`--posix' overrides `--traditional'");
    }
    if config.non_decimal && (config.posix || config.traditional) {
        overrides.push("`--posix'/`--traditional' overrides `--non-decimal-data'");
        config.non_decimal = false;
    }
    if config.posix && config.bytes {
        overrides.push("`--posix' overrides `--characters-as-bytes'");
    }
    for text in overrides {
        bu_sys::eprintln!("{name}: warning: {text}");
    }
    if config.posix {
        config.traditional = true;
        config.bytes = false;
        config.numeric = true;
    }
    if config.numeric {
        // A mark of more than one byte is left out.
        if let [point] = bu_nls::Numbers::current().point[..] {
            set_point(point);
        }
    }
    // --posix cancels -b, but the C locale itself is single-byte.
    config.ascii = Charset::of_locale() == Charset::Bytes;
    config.bytes |= config.ascii;
    for (kind, value) in assignments {
        let bytes = value.as_slice();
        let s = syntax(bytes);
        match kind {
            "assign" => {
                if let Some(e) = unqualified(bytes, config.traditional) {
                    return Err(e.into_bytes());
                }
                if reserved(bytes, &config) {
                    let var = s.split('=').next().unwrap_or_default();
                    return Err(
                        format!("fatal: cannot use gawk builtin `{var}' as variable name")
                            .into_bytes(),
                    );
                }
                config.vars.push(assignment(bytes, &config).ok_or_else(|| {
                    if !bytes.contains(&b'=') {
                        return b"option requires an assignment -- 'v'".to_vec();
                    }
                    let var = bytes.split(|&b| b == b'=').next().unwrap_or_default();
                    [
                        b"fatal: \x60".as_slice(),
                        var,
                        b"' is not a legal variable name",
                    ]
                    .concat()
                })?)
            }
            "field-separator" => config.vars.push((
                "FS".into(),
                if config.traditional && !config.posix && s == "t" {
                    "\t".into()
                } else {
                    unescape(bytes, &config)
                },
            )),
            _ => unreachable!(),
        }
    }
    config
        .args
        .extend(args.iter().map(|s| s.as_bytes().to_vec()));
    if config.sandbox && !sources.modules.is_empty() {
        let place = sources.load.filter(|_| !loads);
        let place = place.map_or_else(String::new, |at| at + ": ");
        return Err(
            format!("{place}fatal: extensions are not allowed in sandbox mode").into_bytes(),
        );
    }
    if config.traditional {
        if loads {
            return Err("fatal: -l / @load are gawk extensions".into());
        }
        if let Some((place, line)) = sources.directive {
            let gap = line.len() - line.trim_ascii_start().len() + 1;
            return Err(misplaced(name, &place, &line, &line[..gap]).into_bytes());
        }
    }
    config.source = sources.text;
    config.modules = sources.modules;
    config.libraries = sources.libraries;
    config.inplace = sources.inplace;
    config.implied = sources.implied;
    if config.debug.is_some() && sources.files.len() < 2 {
        return Err("--debug needs a program from a file (-f)".into());
    }
    config.files = sources.files;
    config.ended = sources.ended;
    config.texts = sources.texts;
    config.lines = sources.lines;
    config.ends = sources.ends;
    config.notes = sources.notes;
    config.included = sources.included;
    match config.lint {
        Lint::Off | Lint::Old => {}
        // It looks at the other assignments too.
        Lint::Fatal => config.vars.insert(0, ("LINT".into(), "fatal".into())),
        Lint::Invalid => config.vars.insert(0, ("LINT".into(), "invalid".into())),
        _ => config.vars.insert(0, ("LINT".into(), "1".into())),
    }
    Ok(Some(config))
}
