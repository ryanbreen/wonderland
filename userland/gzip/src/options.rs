use super::*;
use bu_opt::{Arg, Spec};

// Resolve one long word at a time so informational options still exit
// immediately. A detached suffix is consumed by the same code as -S.
const LONG: &[Spec] = &[
    Spec::new("ascii", None, Arg::Flag),
    Spec::new("best", None, Arg::Flag),
    Spec::new("bits", None, Arg::Required),
    Spec::new("decompress", None, Arg::Flag),
    Spec::new("force", None, Arg::Flag),
    Spec::new("fast", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("keep", None, Arg::Flag),
    Spec::new("list", None, Arg::Flag),
    Spec::new("license", None, Arg::Flag),
    Spec::new("lzw", None, Arg::Flag),
    Spec::new("name", None, Arg::Flag),
    Spec::new("no-name", None, Arg::Flag),
    Spec::new("quiet", None, Arg::Flag),
    Spec::new("recursive", None, Arg::Flag),
    Spec::new("rsyncable", None, Arg::Flag),
    Spec::new("silent", None, Arg::Flag),
    Spec::new("stdout", None, Arg::Flag),
    Spec::new("suffix", None, Arg::Optional),
    Spec::new("synchronous", None, Arg::Flag),
    Spec::new("to-stdout", None, Arg::Flag),
    Spec::new("test", None, Arg::Flag),
    Spec::new("uncompress", None, Arg::Flag),
    Spec::new("verbose", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

// GNU gzip manual, Invoking gzip. The Unix -a warning, suffix limit,
// and GZIP allowlist follow gzip 1.13 (bcapture --linux).
#[derive(Default)]
pub(super) struct Options {
    version: &'static str,
    pub decode: bool,
    pub stdout: bool,
    pub keep: bool,
    pub recursive: bool,
    pub list: bool,
    pub test: bool,
    /// Whether to save or restore the name, and the time.
    pub name: Option<bool>,
    pub time: Option<bool>,
    pub level: u8,
    pub force: bool,
    pub quiet: bool,
    pub verbose: bool,
    pub suffix: OsString,
    pub synchronous: bool,
    pub rsyncable: bool,
    ascii: bool,
}

/// limits.h(0p): the longest name of a file, in bytes, where ours run.
const NAME_MAX: usize = 255;

const HELP: &str = "\
  -d, --decompress, --uncompress   Expand compressed input
  -c, --stdout, --to-stdout        Send data to standard output
  -k, --keep                      Retain input files
  -f, --force                     Replace files and allow linked inputs
  -r, --recursive                 Visit files under each directory
  -l, --list                      Show sizes, savings, and names
  -t, --test                      Check each stream without saving it
  -n, --no-name                   Omit or ignore stored names and times
  -N, --name                      Save or restore a basename and time
  -m, -M                          Leave out the time only, or keep it
  -S, --suffix=SUF                Select a compressed file ending
  -q, --quiet                     Suppress warnings and listing headings
  -v, --verbose                   Show conversion details
  -a, --ascii                     Accepted with a warning on Unix
  -1 .. -9, --fast, --best        Select compression effort (default 6)
      --rsyncable                 Restart compression at content boundaries
      --synchronous               Sync file output before removing input
  -b, --bits=N                    Read a number and ignore it, as gzip does
  -h, -H, --help                  Show these options
  -L, --license                   Show the license terms
  -V, --version                   Show the version
Read standard input for a dash or when no files are given.
";

fn diagnostic(parts: &[&[u8]], hint: bool) {
    if let Ok(mut err) = bu_sys::stderr() {
        let _ = err.write_all(b"gzip: ");
        for part in parts {
            let _ = err.write_all(part);
        }
        let _ = err.write_all(b"\n");
        if hint {
            let _ = err.write_all(b"Try `gzip --help' for more information.\n");
        }
    }
}

fn error(parts: &[&[u8]]) -> ExitCode {
    diagnostic(parts, true);
    ExitCode::FAILURE
}

/// The size of the codes of old .Z files, which nothing uses any more.
fn bits(value: &OsStr) -> Result<(), ExitCode> {
    if value.as_bytes().iter().all(u8::is_ascii_digit) {
        return Ok(());
    }
    Err(error(&[b"-b operand is not an integer"]))
}

fn info(command: &str, version: &str, flag: u8, mut out: impl Write) -> io::Result<()> {
    match flag {
        b'h' | b'H' => {
            let action = match command {
                "gzip" => "Compress files in place.",
                "zcat" => "Expand streams to standard output.",
                _ => "Expand files in place.",
            };
            write!(
                out,
                "Usage: {command} [OPTION]... [FILE]...\n{action}\n{HELP}"
            )
        }
        b'L' => write!(out, "Wonderland gzip\n{}", bu_diag::LICENSE),
        _ => writeln!(out, "{}", bu_diag::version_line(command, version)),
    }
}

impl Options {
    pub fn parse(
        command: &str,
        version: &'static str,
        argv: impl Iterator<Item = OsString>,
    ) -> Result<(Self, Vec<OsString>), ExitCode> {
        let mut opts = Self {
            version,
            decode: command != "gzip",
            stdout: command == "zcat",
            level: 6,
            suffix: ".gz".into(),
            ..Self::default()
        };
        let mut files = Vec::new();
        if let Some(defaults) = std::env::var_os("GZIP").filter(|s| !s.is_empty()) {
            let words = defaults
                .as_bytes()
                .split(u8::is_ascii_whitespace)
                .filter(|w| !w.is_empty())
                .map(|w| OsStr::from_bytes(w).to_owned());
            opts.arguments(command, words, true, &mut files)?;
            if !opts.quiet {
                diagnostic(
                    &[b"warning: GZIP environment variable is deprecated; use an alias or script"],
                    false,
                );
            }
        }
        opts.arguments(command, argv.skip(1), false, &mut files)?;
        if opts.list || opts.test {
            opts.decode = true;
            opts.stdout = true;
        }
        if opts.ascii && !opts.quiet {
            diagnostic(&[b"option --ascii ignored on this system"], false);
        }
        // The 1.13 reference rejects 31 bytes and accepts 30.
        if opts.suffix.is_empty()
            || opts.suffix.len() > 30
            || opts.suffix.as_bytes().contains(&b'/')
        {
            diagnostic(&[b"invalid suffix '", opts.suffix.as_bytes(), b"'"], false);
            return Err(ExitCode::FAILURE);
        }
        if files.is_empty() {
            files.push("-".into());
        }
        Ok((opts, files))
    }

    fn arguments(
        &mut self,
        command: &str,
        mut args: impl Iterator<Item = OsString>,
        env: bool,
        files: &mut Vec<OsString>,
    ) -> Result<(), ExitCode> {
        while let Some(arg) = args.next() {
            let bytes = arg.as_bytes();
            if !bytes.starts_with(b"-") || bytes == b"-" {
                if env {
                    return Err(error(&[
                        bytes,
                        b": non-option in GZIP environment variable",
                    ]));
                }
                files.push(arg);
                continue;
            }
            if bytes == b"--" {
                if env {
                    return Err(error(&[
                        bytes,
                        b": option not valid in GZIP environment variable",
                    ]));
                }
                files.extend(args);
                break;
            }
            let flags: &[u8] = if bytes.starts_with(b"--") {
                let parsed = bu_opt::getopt_native(LONG, std::slice::from_ref(&arg))
                    .map_err(|msg| error(&[msg.as_bytes()]))?;
                let option = &parsed.options[0];
                if option.name == "bits" {
                    if env {
                        return Err(error(&[
                            bytes,
                            b": option not valid in GZIP environment variable",
                        ]));
                    }
                    bits(option.value.unwrap_or_default())?;
                    continue;
                }
                if let Some(suffix) = option.value {
                    if env {
                        return Err(error(&[
                            bytes,
                            b": option not valid in GZIP environment variable",
                        ]));
                    }
                    self.suffix = suffix.to_owned();
                    continue;
                }
                match option.name {
                    "decompress" | "uncompress" => b"d",
                    "keep" => b"k",
                    "stdout" | "to-stdout" => b"c",
                    "recursive" => b"r",
                    "list" => b"l",
                    "test" => b"t",
                    "no-name" => b"n",
                    "fast" => b"1",
                    "best" => b"9",
                    "force" => b"f",
                    "quiet" | "silent" => b"q",
                    "verbose" => b"v",
                    "name" => b"N",
                    "ascii" => b"a",
                    "help" => b"h",
                    "license" => b"L",
                    "version" => b"V",
                    "suffix" => b"S",
                    "lzw" => b"Z",
                    "rsyncable" => {
                        self.rsyncable = true;
                        continue;
                    }
                    "synchronous" if !env => {
                        self.synchronous = true;
                        continue;
                    }
                    _ => {
                        return Err(error(&[
                            bytes,
                            b": option not valid in GZIP environment variable",
                        ]))
                    }
                }
            } else {
                &bytes[1..]
            };
            for (i, &b) in flags.iter().enumerate() {
                if env && !matches!(b, b'1'..=b'9' | b'n' | b'N' | b'q' | b'v') {
                    return Err(error(&[
                        b"-",
                        &[b],
                        b": option not valid in GZIP environment variable",
                    ]));
                }
                match b {
                    b'd' => self.decode = true,
                    b'k' => self.keep = true,
                    b'c' => self.stdout = true,
                    b'r' => self.recursive = true,
                    b'l' => self.list = true,
                    b't' => self.test = true,
                    b'n' | b'N' => {
                        self.name = Some(b == b'N');
                        self.time = self.name;
                    }
                    b'm' | b'M' => self.time = Some(b == b'M'),
                    b'1'..=b'9' => self.level = b - b'0',
                    b'a' => self.ascii = true,
                    b'f' => self.force = true,
                    b'q' | b'v' => {
                        self.quiet = b == b'q';
                        self.verbose = b == b'v';
                    }
                    b'S' | b'b' => {
                        let value = if i + 1 < flags.len() {
                            OsStr::from_bytes(&flags[i + 1..]).to_owned()
                        } else {
                            args.next().ok_or_else(|| {
                                error(&[b"option requires an argument -- '", &[b], b"'"])
                            })?
                        };
                        if b == b'S' {
                            self.suffix = value;
                        } else {
                            bits(&value)?;
                        }
                        break;
                    }
                    b'h' | b'H' | b'L' | b'V' => {
                        let (name, result) = if command == "uncompress" && b != b'L' {
                            (
                                command,
                                info(command, self.version, b, bu_diag::FilterOutput),
                            )
                        } else {
                            ("gzip", info(command, self.version, b, bu_sys::Stdout))
                        };
                        return Err(match result {
                            Ok(()) => ExitCode::SUCCESS,
                            Err(e) => bu_diag::Diagnostics(name).error(e, 1),
                        });
                    }
                    b'Z' => return Err(error(&[b"-Z not supported in this version"])),
                    _ => return Err(error(&[b"invalid option -- '", &[b], b"'"])),
                }
            }
        }
        Ok(())
    }

    pub fn suffix<'a>(&self, path: &'a Path) -> Option<&'a [u8]> {
        let name = path.file_name()?.as_bytes();
        [
            self.suffix.as_bytes(),
            b".tgz",
            b".taz",
            b".gz",
            b"-gz",
            b".z",
            b"-z",
            b"_z",
        ]
        .into_iter()
        .filter_map(|s| {
            let at = name.len().checked_sub(s.len())?;
            (at > 0 && name[at..].eq_ignore_ascii_case(s)).then_some(&name[at..])
        })
        // The suffix z is the end of .gz too, but takes no part of it.
        .max_by_key(|s| s.len())
    }
    pub fn target(&self, path: &Path) -> Option<PathBuf> {
        let mut name = path.file_name()?.as_bytes().to_vec();
        if self.decode {
            let extension = self.suffix(path)?;
            name.truncate(name.len() - extension.len());
            if extension.eq_ignore_ascii_case(b".tgz") || extension.eq_ignore_ascii_case(b".taz") {
                name.extend_from_slice(b".tar");
            }
        } else {
            name.extend_from_slice(self.suffix.as_bytes());
        }
        if matches!(name.as_slice(), b"." | b".." | b"") {
            return None;
        }
        Some(path.with_file_name(OsString::from_vec(name)))
    }
    /// The name for a file whose own name leaves no room for the suffix. The gzip
    /// manual, Overview: the parts between the dots lose their ends, first those of
    /// more than three bytes. Black-box runs of gzip 1.13 showed that the last part
    /// goes first, and what is left of the name when all parts are down to one byte.
    pub fn shortened(&self, path: &Path) -> Option<PathBuf> {
        let name = path.file_name()?.as_bytes();
        if name.ends_with(b".tar") {
            // The same manual: this one gets the extension .tgz instead.
            return Some(path.with_extension("tgz"));
        }
        let room = NAME_MAX.checked_sub(self.suffix.len())?;
        let mut parts: Vec<_> = name.split(|&b| b == b'.').collect();
        let mut over = name.len().saturating_sub(room);
        for least in [3, 2, 1] {
            for part in parts.iter_mut().rev() {
                let cut = part.len().saturating_sub(least).min(over);
                *part = &part[..part.len() - cut];
                over -= cut;
            }
        }
        let mut name = parts.join(&b'.');
        name.truncate(room);
        name.extend_from_slice(self.suffix.as_bytes());
        Some(path.with_file_name(OsString::from_vec(name)))
    }
}
