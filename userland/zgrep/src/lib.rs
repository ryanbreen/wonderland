//! gzip's zgrep(1), bzip2's bzgrep(1), XZ Utils' xzgrep(1), and the GNU grep
//! manual, Command-line Options. Parse only the wrapper boundary. Matching and
//! output belong to grep.
#![forbid(unsafe_code)]
use std::{
    env,
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::{Command, ExitCode, ExitStatus, Stdio},
};

use bu_expand::{Family, Format, Input};

/// The package whose command this is. It sets the formats and the interface.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Gzip,
    Zstd,
    Bzip2,
    Xz,
}
impl Kind {
    fn of(name: &str) -> Self {
        match name.as_bytes() {
            [b'b', b'z', ..] => Self::Bzip2,
            [b'x' | b'l', b'z', ..] => Self::Xz,
            _ if name == "zstdgrep" => Self::Zstd,
            _ => Self::Gzip,
        }
    }
    fn family(self) -> Option<Family> {
        match self {
            Self::Bzip2 => Some(Family::Bzip2),
            Self::Xz => Some(Family::Xz),
            Self::Gzip | Self::Zstd => None,
        }
    }
    fn unsupported(self, option: &OsStr) -> OsString {
        let mut message = option.to_owned();
        message.push(if self == Self::Xz {
            ": Option not supported"
        } else {
            ": option not supported"
        });
        message
    }
    /// bzgrep passes grep's NUL modes on. zgrep and xzgrep refuse them.
    /// zstdgrep passes everything on (cases null and recursive).
    fn refuses(self, option: &str) -> bool {
        match option {
            _ if self == Self::Zstd => false,
            "directories"
            | "recursive"
            | "dereference-recursive"
            | "exclude"
            | "exclude-dir"
            | "exclude-from"
            | "include" => true,
            "null" | "null-data" => self != Self::Bzip2,
            _ => false,
        }
    }
    fn formats(self) -> &'static str {
        match self {
            Self::Gzip | Self::Zstd => "compressed or plain files",
            Self::Bzip2 => "bzip2 or plain files",
            Self::Xz => "files compressed by xz, gzip, bzip2, lzop, zstd, or lz4,\nor plain files",
        }
    }
}

struct Search {
    kind: Kind,
    options: Vec<OsString>,
    /// -L was given after any -l.
    without_match: bool,
    /// Whether the output is names of files.
    lists: bool,
    patterns: bool,
    stdin_patterns: Option<bu_sys::ScratchFile>,
}

fn info(text: std::fmt::Arguments<'_>) -> Result<(), OsString> {
    bu_diag::stdout(|out| writeln!(out, "{text}")).map_err(|e| bu_diag::file_error(&e).into())
}

impl Search {
    // grep's stdin is the decoded file. Preserve -f - across invocations
    // without holding an unbounded pattern file in memory.
    fn patterns_path(&mut self) -> io::Result<&OsStr> {
        if self.stdin_patterns.is_none() {
            let path = env::temp_dir().join(format!("zgrep-{}", std::process::id()));
            let (guard, mut file) = bu_sys::ScratchFile::create(path)?;
            io::copy(&mut bu_sys::stdin()?, &mut file)?;
            self.stdin_patterns = Some(guard);
        }
        Ok(self.stdin_patterns.as_ref().unwrap().path().as_os_str())
    }

    fn parse<'a>(
        &mut self,
        name: &str,
        version: &str,
        args: &'a [OsString],
    ) -> Result<Vec<&'a OsStr>, OsString> {
        let mut files = Vec::new();
        let mut i = 0;
        while let Some(arg) = args.get(i) {
            let bytes = arg.as_bytes();
            i += 1;
            if !bytes.starts_with(b"-") || bytes == b"-" {
                files.push(arg.as_os_str());
                continue;
            }
            if bytes == b"--" {
                files.extend(args[i..].iter().map(OsString::as_os_str));
                break;
            }
            let mut file = false;
            let mut value_at = None;
            if let Some(word) = bytes.strip_prefix(b"--") {
                // --color and --colour are one option, so a part of both names it.
                let end = word.iter().position(|&b| b == b'=').unwrap_or(word.len());
                let color = matches!(&word[..end], b"col" | b"colo");
                let word = if color { b"color" } else { word };
                let (key, kind) = bu_opt::long_option(grep::OPTIONS, word)?;
                match key {
                    "help" => {
                        let formats = self.kind.formats();
                        let modes = match self.kind {
                            Kind::Bzip2 => "Directory traversal and file selection are unavailable.",
                            Kind::Zstd => "Directory options are accepted, but only the named files are searched.",
                            Kind::Gzip | Kind::Xz => "Directory traversal, file selection, and NUL modes are unavailable.",
                        };
                        info(format_args!("Usage: {name} [GREP-OPTION]... PATTERN [FILE]...\nSearch {formats}. With -e or -f, omit PATTERN.\nUse -H for labels, -h to hide them, and - for standard input.\n{modes}"))?;
                        std::process::exit(0)
                    }
                    "version" => {
                        info(format_args!("{}", bu_diag::version_line(name, version)))?;
                        std::process::exit(0)
                    }
                    _ if self.kind.refuses(key) => return Err(self.kind.unsupported(arg)),
                    "files-with-matches" => (self.without_match, self.lists) = (false, true),
                    "files-without-match" => (self.without_match, self.lists) = (true, true),
                    _ if kind == bu_opt::Arg::Required => {
                        file = key == "file";
                        self.patterns |= file || key == "regexp";
                        value_at = Some(
                            bytes
                                .iter()
                                .position(|&b| b == b'=')
                                .map_or(bytes.len(), |i| i + 1),
                        );
                    }
                    _ => {}
                }
            } else {
                for (offset, &c) in bytes.iter().enumerate().skip(1) {
                    match c {
                        b'z' | b'Z' if self.kind == Kind::Bzip2 => {}
                        b'r' | b'R' | b'z' | b'Z' if self.kind == Kind::Zstd => {}
                        b'd' if self.kind == Kind::Zstd => {
                            value_at = Some(offset + 1);
                            break;
                        }
                        b'd' | b'r' | b'R' | b'z' | b'Z' => {
                            let option = format!("-{}", char::from(c));
                            return Err(self.kind.unsupported(OsStr::new(&option)));
                        }
                        b'l' => (self.without_match, self.lists) = (false, true),
                        b'L' => (self.without_match, self.lists) = (true, true),
                        b'V' if self.kind != Kind::Zstd => {
                            info(format_args!("{}", bu_diag::version_line(name, version)))?;
                            std::process::exit(0)
                        }
                        b'e' | b'f' | b'm' | b'A' | b'B' | b'C' | b'D' => {
                            file = c == b'f';
                            self.patterns |= file || c == b'e';
                            value_at = Some(offset + 1);
                            break;
                        }
                        _ => {}
                    }
                }
            }
            let Some(at) = value_at else {
                self.options.push(arg.clone());
                continue;
            };
            let detached =
                at == bytes.len() && !(bytes.starts_with(b"--") && bytes.contains(&b'='));
            let value = if detached {
                let Some(next) = args.get(i) else {
                    let mut err = arg.clone();
                    err.push(": option requires an argument");
                    return Err(err);
                };
                i += 1;
                next.as_os_str()
            } else {
                OsStr::from_bytes(&bytes[at..])
            };
            if file && value == "-" {
                let path = self
                    .patterns_path()
                    .map_err(|e| OsString::from(bu_diag::file_error(&e)))?
                    .to_owned();
                let mut option = OsStr::from_bytes(&bytes[..at]).to_owned();
                if detached {
                    self.options.extend([option, path]);
                } else {
                    option.push(path);
                    self.options.push(option);
                }
            } else {
                self.options.push(arg.clone());
                if detached {
                    self.options.push(value.to_owned());
                }
            }
        }
        if !self.patterns {
            if files.is_empty() {
                return Err(match self.kind {
                    Kind::Gzip => "missing pattern".into(),
                    // The status of the reference (case no-pattern). A search that
                    // fails gives 2, to be told from one without a match.
                    Kind::Zstd => {
                        bu_sys::eprintln!("{name}: missing pattern");
                        std::process::exit(1)
                    }
                    Kind::Xz => format!("Missing pattern; try '{name} --help' for help").into(),
                    Kind::Bzip2 => {
                        // bzgrep 1.0.8 answers on standard output.
                        info(format_args!(
                            "grep through bzip2 files\nusage: {name} [grep_options] pattern [files]"
                        ))?;
                        std::process::exit(2)
                    }
                });
            }
            self.options
                .extend(["-e".into(), files.remove(0).to_owned()]);
        }
        if files.is_empty() {
            files.push(OsStr::new("-"));
        }
        Ok(files)
    }

    fn grep(&self, name: &str) -> Command {
        let mode = if name.ends_with("egrep") {
            Some("-E")
        } else if name.ends_with("fgrep") {
            Some("-F")
        } else {
            None
        };
        let program = env::var_os("GREP").unwrap_or_default();
        // The scripts of gzip, bzip2, and XZ Utils let GREP hold options too. Split them
        // at white space, and start no shell. zstdgrep takes it for a name.
        if self.kind == Kind::Zstd && !program.is_empty() {
            let mut cmd = Command::new(program);
            cmd.args(mode);
            return cmd;
        }
        let mut words = program
            .as_bytes()
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty())
            .map(OsStr::from_bytes);
        if let Some(first) = words.next() {
            let mut cmd = Command::new(first);
            cmd.args(words);
            // Only bzgrep and xzgrep leave the choice of -E and -F to GREP.
            cmd.args(mode.filter(|_| self.kind == Kind::Gzip));
            cmd
        } else {
            let mut cmd = Command::new("grep");
            cmd.args(mode);
            cmd
        }
    }

    fn one(&self, name: &str, file: &OsStr, multiple: bool) -> io::Result<u8> {
        let mut cmd = self.grep(name);
        // Put the default before user flags so -h can override it.
        if multiple {
            cmd.arg("-H");
        }
        // The scripts of gzip and XZ Utils write the names in a list themselves, without color.
        let lists = self.lists && matches!(self.kind, Kind::Gzip | Kind::Xz);
        if file != "-" || lists {
            cmd.arg("--label").arg(file);
        }
        cmd.args(&self.options);
        if lists {
            cmd.arg("--color=never");
        }
        if self.kind == Kind::Zstd {
            // Without an operand, -r would search the working directory.
            cmd.arg("-");
        }
        let mut child = cmd.stdin(Stdio::piped()).spawn()?;
        let stream = child.stdin.take().unwrap();
        if self.kind == Kind::Zstd {
            let input = Input::open(Format::Zstd, file);
            // zstd ignores a missing file and a folder, which are empty to
            // grep, and its status stands (cases missing and folder).
            let ignored = matches!(&input, Err(failure) if matches!(
                failure.error().kind(),
                io::ErrorKind::NotFound | io::ErrorKind::IsADirectory
            ));
            let result = bu_sys::unbroken(|| input.and_then(|input| input.feed(&stream)))?;
            drop(stream);
            let status = self.status(child.wait()?)?;
            return Ok(match result {
                Err(failure) if !failure.is_closed_pipe() => {
                    failure.report();
                    if ignored {
                        status
                    } else {
                        2
                    }
                }
                _ => status,
            });
        }
        if let Some(family) = self.kind.family() {
            let input = Input::open(family.reader(file), file);
            // As in the references, grep still answers for an input that
            // does not open: `-c` counts 0 lines in it.
            let (opened, result) = match input {
                Ok(input) => (true, bu_sys::unbroken(|| input.feed(stream))?),
                Err(failure) => {
                    drop(stream);
                    (false, Err(failure))
                }
            };
            let mut status = self.status(child.wait()?)?;
            // bzgrep -L succeeds whether or not it lists the file, even one
            // that does not open (cases without-match, without-match-none, and
            // without-match-missing).
            if self.kind == Kind::Bzip2 && self.without_match && status < 2 {
                status = 0;
            }
            return Ok(match result {
                Err(failure) if !failure.is_closed_pipe() => {
                    failure.report();
                    if self.kind == Kind::Bzip2 && !opened {
                        status
                    } else {
                        2
                    }
                }
                _ => status,
            });
        }
        let decode = bu_sys::unbroken(|| gzip::filter(file, stream))?;
        let status = child.wait()?;
        if matches!(&decode, Err(e) if e.kind() != io::ErrorKind::BrokenPipe) {
            return Ok(2);
        }
        // What was found is found, but the files of a ZIP file that were not read can
        // hold the pattern too.
        match self.status(status) {
            Ok(1) if matches!(decode, Ok(false)) => Ok(2),
            status => status,
        }
    }

    /// What grep's end says. Without a reader there is nothing more to do, which is an
    /// error of its own.
    fn status(&self, status: ExitStatus) -> io::Result<u8> {
        match status.code() {
            Some(0) => Ok(0),
            Some(1) => Ok(1),
            None if bu_expand::unread(status) => match self.kind {
                Kind::Zstd => Ok(1),
                _ => Err(io::ErrorKind::BrokenPipe.into()),
            },
            _ => Ok(2),
        }
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("zgrep", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let mut search = Search {
        kind: Kind::of(name),
        options: Vec::new(),
        without_match: false,
        lists: false,
        patterns: false,
        stdin_patterns: None,
    };
    let files = match search.parse(name, version, &args) {
        Ok(files) => files,
        Err(message) => {
            let _ = io::stderr()
                .write_all(&[name.as_bytes(), b": ", message.as_bytes(), b"\n"].concat());
            return 2.into();
        }
    };
    // bzgrep and zstdgrep succeed only if every file has a match (cases
    // several and list). The others need one match in all.
    let every = matches!(search.kind, Kind::Bzip2 | Kind::Zstd);
    let mut status = u8::from(!every);
    for file in &files {
        match search.one(name, file, files.len() > 1) {
            Ok(2) => status = 2,
            Ok(1) if every => status = status.max(1),
            Ok(0) if !every && status != 2 => status = 0,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
                drop(search);
                bu_expand::end_unread();
                return 2.into();
            }
            Err(e) => {
                bu_sys::eprintln!("{name}: grep: {}", bu_diag::file_error(&e));
                return 2.into();
            }
        }
    }
    status.into()
}
