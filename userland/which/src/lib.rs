#![forbid(unsafe_code)]
mod shell;

use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    env,
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "Usage: which [OPTION]... COMMAND...
Search PATH for executable files. A slash selects a path directly.
  -a, --all          Print every match
  --skip-dot         Ignore dot-prefixed search directories
  --skip-tilde       Ignore home matches and tilde search directories
  --show-dot         Keep a leading ./ on dot-relative results
  --show-tilde       Abbreviate the home directory for non-root users
  --tty-only         Apply the dot and tilde options after it only on a terminal
  -i, --read-alias   Look at the aliases on standard input first
  --read-functions   Look at the shell functions on standard input
  --skip-alias       Cancel --read-alias
  --skip-functions   Cancel --read-functions
  --help             Print usage
  -v, -V, --version  Print the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("skip-dot", None, Arg::Flag),
    Spec::new("show-dot", None, Arg::Flag),
    Spec::new("skip-tilde", None, Arg::Flag),
    Spec::new("show-tilde", None, Arg::Flag),
    Spec::new("tty-only", None, Arg::Flag),
    Spec::new("read-alias", Some('i'), Arg::Flag),
    Spec::new("skip-alias", None, Arg::Flag),
    Spec::new("read-functions", None, Arg::Flag),
    Spec::new("skip-functions", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// The arguments without their mistaken options, each of which is reported and left out.
fn known(argv: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let accept = |arg: &OsStr| match bu_opt::getopt_long(OPTIONS, &[arg.to_owned()]) {
        Ok(_) => true,
        Err(e) => {
            bu_sys::eprintln!("which: {e}");
            false
        }
    };
    let mut args = Vec::new();
    let mut argv = argv;
    while let Some(arg) = argv.next() {
        let bytes = arg.as_bytes();
        if bytes == b"--" {
            args.push(arg);
            args.extend(argv);
            break;
        }
        if bytes.starts_with(b"--") {
            if accept(&arg) {
                args.push(arg);
            }
        } else if bytes.len() > 1 && bytes[0] == b'-' {
            for letter in &bytes[1..] {
                let one = OsString::from_vec(vec![b'-', *letter]);
                if accept(&one) {
                    args.push(one);
                }
            }
        } else {
            args.push(arg);
        }
    }
    args
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("which");
    bu_sys::quiet_sigpipe();
    let args = known(argv.skip(1));
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    let mut flags = Vec::new();
    let mut terminal_only = false;
    for opt in parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "tty-only" if !bu_sys::isatty_fd(1) => terminal_only = true,
            "show-dot" | "show-tilde" | "skip-dot" | "skip-tilde" if terminal_only => {}
            name => flags.push(name),
        }
    }
    let has = |flag| flags.contains(&flag);
    if parsed.operands.is_empty() {
        return diag.usage("missing command", 255);
    }
    let path = env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    let search = Search {
        path: &path,
        home: env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute()),
        all: has("all"),
        skip_dot: has("skip-dot"),
        show_dot: has("show-dot"),
        skip_tilde: has("skip-tilde"),
        show_tilde: has("show-tilde") && bu_sys::user_ids().0 != 0,
    };
    let reads_aliases = has("read-alias") && !has("skip-alias");
    let reads_functions = has("read-functions") && !has("skip-functions");
    let mut text = Vec::new();
    if reads_aliases || reads_functions {
        if let Err(e) = io::stdin().lock().read_to_end(&mut text) {
            diag.error(
                format_args!("standard input: {}", bu_diag::file_error(&e)),
                1,
            );
        }
    }
    let definitions = shell::Definitions::read(&text, reads_functions);
    let mut failures = 0u8;
    let result = bu_diag::stdout(|out| {
        // The aliases come first, in the order in which they were read.
        let mut aliased = vec![false; parsed.operands.len()];
        let mut is_shown = aliased.clone();
        for alias in definitions.aliases.iter().filter(|_| reads_aliases) {
            let mut operands = parsed.operands.iter().zip(&aliased);
            let Some(at) =
                operands.position(|(name, found)| !found && name.as_bytes() == alias.name)
            else {
                continue;
            };
            aliased[at] = true;
            out.write_all(alias.line)?;
            out.write_all(b"\n")?;
            for command in alias.commands() {
                // Its places are here, and not once more below.
                is_shown[at] |= command == alias.name;
                if let Some(function) = definitions.function(command) {
                    function.print(b"\t", out)?;
                    if !search.all {
                        continue;
                    }
                }
                for place in search.find(OsStr::from_bytes(command))? {
                    out.write_all(&[b"\t", place.as_os_str().as_bytes(), b"\n"].concat())?;
                }
            }
        }
        for (at, arg) in parsed.operands.iter().enumerate() {
            if is_shown[at] || (aliased[at] && !search.all) {
                continue;
            }
            let function = definitions.function(arg.as_bytes());
            if let Some(function) = function {
                function.print(b"", out)?;
                if !search.all {
                    continue;
                }
            }
            let places = search.find(arg)?;
            for place in &places {
                out.write_all(place.as_os_str().as_bytes())?;
                out.write_all(b"\n")?;
            }
            if places.is_empty() && function.is_none() {
                failures = failures.saturating_add(1);
                let _ = io::stderr().lock().write_all(&search.missing(arg));
            }
        }
        Ok(())
    });
    diag.finish(result, failures)
}

struct Search<'a> {
    path: &'a OsStr,
    home: Option<PathBuf>,
    all: bool,
    skip_dot: bool,
    show_dot: bool,
    skip_tilde: bool,
    show_tilde: bool,
}

impl Search<'_> {
    /// The files that a name stands for, as they are shown: the first, or `all`.
    fn find(&self, name: &OsStr) -> io::Result<Vec<PathBuf>> {
        let direct = name.as_bytes().contains(&b'/');
        let dirs = if direct {
            vec![PathBuf::new()]
        } else if self.path.is_empty() {
            vec![]
        } else {
            env::split_paths(self.path).collect()
        };
        let mut found = Vec::new();
        for dir in dirs {
            let candidate = dir.join(name);
            let dot = (direct && candidate.is_relative() && !candidate.starts_with("~"))
                || candidate.as_os_str().as_bytes().starts_with(b".")
                || (!direct && dir.as_os_str().is_empty());
            let relative = candidate.is_relative() && !candidate.starts_with("~");
            if relative && self.skip_dot {
                continue;
            }
            let expanded = if let Ok(rest) = candidate.strip_prefix("~") {
                if self.skip_tilde {
                    continue;
                }
                let Some(root) = &self.home else { continue };
                root.join(rest)
            } else {
                candidate
            };
            let bytes = expanded.as_os_str().as_bytes();
            if !expanded.is_file() || bu_sys::check_access(bytes, bu_sys::Access::EXECUTE).is_err()
            {
                continue;
            }
            let absolute = if expanded.is_absolute() {
                expanded
            } else {
                env::current_dir()?.join(&expanded)
            };
            let mut normalized = PathBuf::new();
            for component in absolute.components() {
                match component {
                    std::path::Component::ParentDir => {
                        normalized.pop();
                    }
                    std::path::Component::CurDir => {}
                    c => normalized.push(c),
                }
            }
            let absolute = normalized;
            let under_home = self
                .home
                .as_ref()
                .and_then(|h| absolute.strip_prefix(h).ok());
            if self.skip_tilde && under_home.is_some() {
                continue;
            }
            found.push(match under_home {
                Some(rest) if self.show_tilde => Path::new("~").join(rest),
                _ if dot && self.show_dot => Path::new(".").join(
                    absolute
                        .strip_prefix(env::current_dir()?)
                        .unwrap_or(&absolute),
                ),
                _ => absolute,
            });
            if !self.all {
                break;
            }
        }
        Ok(found)
    }

    /// The message about a name without a file.
    fn missing(&self, name: &OsStr) -> Vec<u8> {
        let name = name.as_bytes();
        let Some(at) = name.iter().rposition(|&b| b == b'/') else {
            return [b"which: no ", name, b" in (", self.path.as_bytes(), b")\n"].concat();
        };
        let start: &[u8] = match name[0] {
            b'/' | b'.' | b'~' => b"",
            _ => b"./",
        };
        let (dir, name) = (&name[..at], &name[at + 1..]);
        [b"which: no ", name, b" in (", start, dir, b")\n"].concat()
    }
}
