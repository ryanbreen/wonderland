//! sysctl(8) and sysctl.conf(5). Keep paths, names and values as bytes.
#![forbid(unsafe_code)]
mod config;
use bu_opt::{Arg::*, Spec};
use bu_regex::Regex;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::{Path, PathBuf},
    process::ExitCode,
};

const HELP: &str = "Usage: sysctl [OPTIONS] KEY[=VALUE] ...
       sysctl -p [FILE ...] | --system
  -a, -A, -X, --all    walk the kernel parameter tree
  -r, --pattern ERE    select names with an extended regular expression
  -n, --values         show just the data
  -N, --names          list keys only
  -b, --binary         emit data without its final newline
  -w, --write          require assignments
  -q, --quiet          silence successful writes
  -e, --ignore         skip unknown keys
  -p, -f, --load       apply files in order (use - for standard input)
      --system         apply sysctl.d files and then /etc/sysctl.conf
      --deprecated     list names that newer ones replaced too
      --dry-run        show assignments without making them
  -o, -x               no effect, as in the original
  -d, -h, --help       show this guide
  -V, --version        show the version";
const PROC: &str = "proc/sys"; // sysctl(8), FILES
/// What there is instead on FreeBSD and macOS.
const ELSEWHERE: &[u8] = match cfg!(target_os = "macos") {
    true => b"not supported on macOS, whose own variables /usr/sbin/sysctl shows",
    false => b"not supported on FreeBSD, whose own variables /sbin/sysctl shows",
};
/// The names sysctl(8), --deprecated, keeps out of a listing: arp(7) and
/// ip-sysctl say to use the ones that end in _ms.
const DEPRECATED: [&str; 2] = ["base_reachable_time", "retrans_time"];

fn diagnostic(parts: &[&[u8]]) {
    let mut err = io::stderr().lock();
    let _ = err.write_all(b"sysctl: ");
    for part in parts {
        let _ = err.write_all(part);
    }
    let _ = err.write_all(b"\n");
}

struct Settings<'a> {
    root: &'a Path,
    out: &'a mut dyn Write,
    names: bool,
    values: bool,
    binary: bool,
    ignore: bool,
    system: bool,
    quiet: bool,
    deprecated: bool,
    dry: bool,
    pattern: Option<Regex>,
}

/// One setting asked for: `-KEY=VALUE` in a file may fail, and `-KEY` only
/// keeps the patterns of the files away from KEY.
#[derive(Clone)]
struct Assignment {
    key: Vec<u8>,
    value: Option<Vec<u8>>,
    optional: bool,
}

/// A name spelled with dots for one spelled with slashes, and the reverse.
/// A dot inside a component, as in the interface eth0.1, becomes a slash.
fn swap(name: &[u8]) -> Vec<u8> {
    name.iter()
        .map(|&b| match b {
            b'.' => b'/',
            b'/' => b'.',
            other => other,
        })
        .collect()
}

/// The path below /proc/sys that a user's KEY means. The first separator
/// says which spelling it is.
fn relative(key: &[u8]) -> Vec<u8> {
    match key.iter().find(|b| matches!(b, b'.' | b'/')) {
        Some(b'/') => key.to_vec(),
        _ => swap(key),
    }
}

fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound => "No such file or directory".to_owned(),
        _ => bu_diag::file_error(e),
    }
}

impl Settings<'_> {
    /// Whether these are the settings of a Mac, and not those below another root.
    fn is_mac(&self) -> bool {
        cfg!(target_os = "macos") && self.root == Path::new("/")
    }

    /// Write what KEY holds, each of its lines under the name.
    fn display(&mut self, name: &[u8], data: &[u8]) -> io::Result<()> {
        if self.names {
            self.out.write_all(name)?;
            return self.out.write_all(b"\n");
        }
        if data.is_empty() {
            return Ok(());
        }
        for line in data
            .strip_suffix(b"\n")
            .unwrap_or(data)
            .split(|&b| b == b'\n')
        {
            if !(self.values || self.binary) {
                self.out.write_all(name)?;
                self.out.write_all(b" = ")?;
            }
            self.out.write_all(line)?;
            if !self.binary {
                self.out.write_all(b"\n")?;
            }
        }
        Ok(())
    }

    fn matches(&self, name: &[u8]) -> io::Result<bool> {
        self.pattern
            .as_ref()
            .map_or(Ok(true), |re| re.is_match_bytes(name))
            .map_err(io::Error::other)
    }

    /// Where RELATIVE is, and what it is. Absolute operands and parent
    /// components name nothing below /proc/sys.
    fn find(&self, relative: &[u8]) -> io::Result<(PathBuf, fs::Metadata)> {
        if relative
            .split(|&b| b == b'/')
            .any(|s| matches!(s, b"" | b"." | b".."))
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        let path = self.root.join(PROC).join(OsStr::from_bytes(relative));
        let metadata = fs::metadata(&path)?;
        Ok((path, metadata))
    }

    /// Show every key below the directory RELATIVE.
    fn list(&mut self, relative: &[u8]) -> io::Result<bool> {
        let dir = self.root.join(PROC).join(OsStr::from_bytes(relative));
        let entries = fs::read_dir(dir).and_then(|entries| {
            entries
                .map(|e| e.map(|entry| entry.file_name()))
                .collect::<io::Result<Vec<_>>>()
        });
        let mut names = match entries {
            Ok(names) => names,
            Err(_) if cfg!(target_os = "freebsd") || self.is_mac() => {
                diagnostic(&[ELSEWHERE]);
                return Ok(false);
            }
            Err(e) => {
                let why = reason(&e);
                diagnostic(&[
                    b"cannot open directory /proc/sys/",
                    relative,
                    b": ",
                    why.as_bytes(),
                ]);
                return Ok(false);
            }
        };
        names.sort();
        let mut ok = true;
        for name in names {
            // Reading stat_refresh makes the kernel gather its counters.
            if name == "stat_refresh"
                || !self.deprecated && DEPRECATED.iter().any(|&old| name == old)
            {
                continue;
            }
            let mut key = relative.to_vec();
            if !key.is_empty() {
                key.push(b'/');
            }
            key.extend_from_slice(name.as_bytes());
            // A key that went away with its device is not an error here.
            if let Ok((path, metadata)) = self.find(&key) {
                ok &= if metadata.is_dir() {
                    self.list(&key)?
                } else {
                    self.show(&key, &path, &metadata)?
                };
            }
        }
        Ok(ok)
    }

    fn show(&mut self, relative: &[u8], path: &Path, metadata: &fs::Metadata) -> io::Result<bool> {
        let name = swap(relative);
        // A key that is only written, such as net.ipv4.route.flush, has
        // nothing to show.
        if metadata.permissions().mode() & 0o444 == 0 || !self.matches(&name)? {
            return Ok(true);
        }
        if self.names {
            self.display(&name, b"")?;
            return Ok(true);
        }
        match fs::read(path) {
            Ok(data) => self.display(&name, &data)?,
            Err(e) => {
                match e.kind() {
                    io::ErrorKind::PermissionDenied => {
                        diagnostic(&[b"permission denied on key '", &name, b"'"]);
                    }
                    // A key that has no value now, such as stable_secret.
                    _ if e.raw_os_error() == Some(bu_sys::errno::EIO) => (),
                    _ => diagnostic(&[b"reading key \"", &name, b"\": ", reason(&e).as_bytes()]),
                }
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Show the key or the directory a user named.
    fn query(&mut self, key: &[u8]) -> io::Result<bool> {
        let mut relative = relative(key);
        match self.find(relative.strip_suffix(b"/").unwrap_or(&relative)) {
            Ok((_, metadata)) if metadata.is_dir() => {
                // A shell completes the name of a directory with a slash.
                relative.truncate(
                    relative
                        .strip_suffix(b"/")
                        .map_or(relative.len(), <[u8]>::len),
                );
                self.list(&relative)
            }
            Ok(_) if relative.ends_with(b"/") => {
                Ok(self.missing(&relative, &io::ErrorKind::NotADirectory.into()))
            }
            Ok((path, metadata)) => self.show(&relative, &path, &metadata),
            Err(e) => Ok(self.missing(&relative, &e)),
        }
    }

    /// Report a key that is not there. True when that may be.
    fn missing(&self, relative: &[u8], e: &io::Error) -> bool {
        if self.ignore && e.kind() == io::ErrorKind::NotFound {
            return true;
        }
        if cfg!(target_os = "freebsd") || self.is_mac() {
            diagnostic(&[ELSEWHERE]);
            return false;
        }
        let why = reason(e);
        diagnostic(&[b"cannot stat /proc/sys/", relative, b": ", why.as_bytes()]);
        false
    }

    fn set(&mut self, wanted: &Assignment) -> io::Result<bool> {
        let relative = relative(&wanted.key);
        let name = swap(&relative);
        if !self.matches(&name)? {
            return Ok(true);
        }
        let (path, metadata) = match self.find(&relative) {
            Ok(found) => found,
            Err(e) => return Ok(self.missing(&relative, &e) || wanted.optional),
        };
        if metadata.is_dir() || metadata.permissions().mode() & 0o222 == 0 {
            diagnostic(&[b"setting key \"", &name, b"\": Operation not permitted"]);
            return Ok(true);
        }
        // A single record including its terminator also clears an empty
        // UTS field. Open the existing node without O_CREAT.
        let mut record = wanted.value.clone().unwrap_or_default();
        record.push(b'\n');
        if !self.dry {
            let written = fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(path)
                .and_then(|mut f| f.write_all(&record));
            if let Err(e) = written {
                match e.kind() {
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                        let end: &[u8] = if wanted.optional { b", ignoring" } else { b"" };
                        diagnostic(&[b"permission denied on key \"", &name, b"\"", end]);
                    }
                    _ => {
                        let why = reason(&e);
                        diagnostic(&[b"setting key \"", &name, b"\": ", why.as_bytes()]);
                    }
                }
                return Ok(wanted.optional);
            }
        }
        if self.dry || !self.quiet {
            self.display(&name, &record)?;
        }
        Ok(true)
    }
}

fn run(args: &[OsString], root: &Path, out: &mut dyn Write) -> io::Result<bool> {
    let options = bu_opt::getopt_native(
        &[
            Spec::new("all", Some('a'), Flag),
            Spec::short_only("all", 'A'),
            Spec::short_only("all", 'X'),
            Spec::new("names", Some('N'), Flag),
            Spec::new("values", Some('n'), Flag),
            Spec::new("binary", Some('b'), Flag),
            Spec::new("ignore", Some('e'), Flag),
            Spec::new("quiet", Some('q'), Flag),
            Spec::new("write", Some('w'), Flag),
            Spec::new("pattern", Some('r'), Required),
            Spec::new("load", Some('p'), Optional),
            Spec::new("", Some('f'), Optional),
            Spec::new("system", None, Flag),
            Spec::new("deprecated", None, Flag),
            Spec::new("dry-run", None, Flag),
            Spec::short_only("compat", 'x'),
            Spec::short_only("compat", 'o'),
            Spec::short_only("help", 'd'),
            Spec::new("help", Some('h'), Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        args,
    );
    let parsed = match options {
        Ok(p) => p,
        Err(e) => {
            // As in the original, which shows its help and reports success.
            diagnostic(&[e.as_bytes()]);
            bu_diag::stdout(|out| writeln!(out, "{HELP}"))?;
            return Ok(true);
        }
    };
    let has = |n| parsed.options.iter().any(|o| o.name == n);
    if has("help") {
        bu_diag::stdout(|out| writeln!(out, "{HELP}"))?;
        return Ok(true);
    }
    if has("version") {
        bu_diag::stdout(|out| {
            writeln!(
                out,
                "{}",
                bu_diag::version_line("sysctl", env!("CARGO_PKG_VERSION"))
            )
        })?;
        return Ok(true);
    }
    let mut pattern = None;
    let mut files = Vec::new();
    for opt in &parsed.options {
        if let Some(arg) = opt.value {
            if opt.name == "pattern" {
                // procps 4.0.4 treats an invalid pattern as an empty selection.
                let Ok(re) = Regex::new_bytes(arg.as_bytes(), Default::default()) else {
                    return Ok(true);
                };
                pattern = Some(re);
            } else {
                files.push(arg);
            }
        }
    }
    let mut sys = Settings {
        root,
        out,
        names: has("names"),
        values: has("values"),
        // The files of a system name keys that not every kernel has.
        ignore: has("ignore") || has("system"),
        system: has("system"),
        deprecated: has("deprecated"),
        dry: has("dry-run"),
        quiet: has("quiet"),
        binary: has("binary"),
        pattern,
    };
    if has("all") {
        // Some keys can't be read by everyone, or at all: only a tree
        // that isn't there fails.
        let there = root.join(PROC).is_dir();
        return Ok(sys.list(b"")? || there);
    }
    // A closed pipe can deliver SIGPIPE on the first write. Defer stdout
    // until the batch finishes. Read-only queries can still stream.
    let load = has("load") || has("");
    let mut pending = Vec::new();
    if has("system") || load || parsed.operands.iter().any(|s| s.as_bytes().contains(&b'=')) {
        sys.out = &mut pending;
    }
    let result = if has("system") {
        sys.system()
    } else if load {
        files.extend(parsed.operands);
        sys.load(&files)
    } else if parsed.operands.is_empty() {
        if args.is_empty() {
            bu_sys::eprintln!("{HELP}");
        } else {
            diagnostic(&[b"no variables specified\nTry \x60sysctl --help' for more information."]);
        }
        Ok(false)
    } else {
        parsed.operands.iter().try_fold(true, |ok, operand| {
            let word = operand.as_bytes();
            let success = if has("write") || word.contains(&b'=') {
                match sys.assignment(word, b"command line", 0) {
                    Some(wanted) => sys.set(&wanted)?,
                    None => false,
                }
            } else {
                sys.query(word)?
            };
            Ok(ok && success)
        })
    };
    out.write_all(&pending)?;
    result
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    match run(&args, Path::new("/"), &mut bu_sys::stdout()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            diagnostic(&[bu_diag::file_error(&e).as_bytes()]);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
