//! getconf(1): the limits and options of the running system, and of its C library.
#![forbid(unsafe_code)]
#[cfg(target_os = "linux")]
mod linux;
mod variables;
#[cfg(target_os = "linux")]
pub use linux::version as library;
use bu_diag::Diagnostics;
use bu_sys::configuration;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};
use variables::{MORE, VARIABLES};

const USAGE: &str = "Usage: getconf [-v SPEC] NAME [PATH]
       getconf [-v SPEC] -a [PATH]
";
const HELP: &str = "Usage: getconf [-v SPEC] NAME [PATH]
       getconf [-v SPEC] -a [PATH]
Read configuration values from the running system.
  -a, --all       List values, using / as the default filesystem path
  -v SPEC         Name a programming environment, which changes no value
  --help          Print usage
  --version       Print the release
";

/// Where a value comes from.
#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
enum Query {
    /// sysconf(3).
    System(i32),
    /// pathconf(3), for the file that the caller names.
    Path(i32),
    /// confstr(3).
    StringValue(i32),
    Limit(i128),
    Text(&'static str),
    /// No system here has a value.
    Unset,
    /// The version of the GNU C library, after this name.
    Library(&'static str),
    /// The level and the type of a cache of the first processor, and what is asked of it.
    Cache(u8, &'static str, &'static str),
}
impl Query {
    fn value(self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        let n = match self {
            Self::System(key) => configuration::system(key),
            Self::Path(key) => configuration::path(key, path),
            Self::StringValue(key) => match configuration::string(key) {
                Err(e) if e.kind() == io::ErrorKind::InvalidInput => return Ok(None),
                value => return Ok(value?.map(|v| v.0)),
            },
            Self::Limit(n) => return Ok(Some(n.to_string().into_bytes())),
            Self::Text(text) => return Ok(Some(text.into())),
            Self::Unset | Self::Library(_) | Self::Cache(..) => Ok(None),
        };
        match n {
            // The C library does not know the name.
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(None),
            n => Ok(n?.map(|n| n.to_string().into_bytes())),
        }
    }
}

fn value(name: &str, query: Query, path: &Path) -> io::Result<Option<Vec<u8>>> {
    #[cfg(target_os = "linux")]
    if let Some(value) = linux::value(name, query, path) {
        return value;
    }
    let _ = name;
    query.value(path)
}

/// What a program can ask for by name.
pub enum Answer {
    /// No such name.
    Unknown,
    /// Only a path has a value for this name.
    NeedsPath,
    /// The value, or why there is none.
    Value(io::Result<Option<Vec<u8>>>),
}

/// The names that `getconf -a` lists.
pub fn names() -> impl Iterator<Item = &'static str> {
    VARIABLES.iter().map(|(name, _)| *name)
}

/// The value for a name, and for a path if it needs one.
pub fn ask(name: &str, path: Option<&Path>) -> Answer {
    let mut all = VARIABLES.iter().chain(MORE);
    match all.find(|(key, _)| name == *key) {
        None => Answer::Unknown,
        Some((_, Query::Path(_))) if path.is_none() => Answer::NeedsPath,
        Some(&(name, query)) => Answer::Value(value(name, query, path.unwrap_or(Path::new("/")))),
    }
}

fn complain(parts: &[&[u8]], status: u8) -> ExitCode {
    let _ = io::stderr().lock().write_all(&parts.concat());
    status.into()
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("getconf");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let mut args: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
    let usage = || complain(&[USAGE.as_bytes()], 2);
    match args.first().map(|a| a.as_bytes()) {
        Some(b"--help") => return diag.help(HELP, 0),
        Some(b"--version") => return diag.version(env!("CARGO_PKG_VERSION"), 0),
        // A 64-bit system has one environment. The original takes every name here too, and
        // answers for that one.
        Some(b"-v") if args.len() > 1 => drop(args.drain(..2)),
        Some([b'-', b'v', _, ..]) => drop(args.remove(0)),
        Some(b"-v") => return usage(),
        _ => {}
    }
    let all = matches!(args.first().map(|a| a.as_bytes()), Some(b"-a" | b"--all"));
    if !all && args.first().is_some_and(|a| *a == "--") {
        args.remove(0);
    }
    let Some(name) = args.first().copied() else {
        return usage();
    };
    if args.len() > 2 {
        return usage();
    }
    let path = args.get(1).map(Path::new);
    if all {
        let path = path.unwrap_or(Path::new("/"));
        let result = bu_diag::stdout(|out| {
            for &(name, query) in VARIABLES {
                // What cannot be read has no value here, as a missing file.
                let value = value(name, query, path).ok().flatten();
                write!(out, "{name:<35}")?;
                out.write_all(&value.unwrap_or_default())?;
                writeln!(out)?;
            }
            Ok(())
        });
        return diag.finish(result, 0);
    }
    let Some(&(known, query)) = VARIABLES.iter().chain(MORE).find(|(key, _)| name == *key) else {
        let name = name.as_bytes();
        return complain(&[b"getconf: Unrecognized variable \x60", name, b"'\n"], 2);
    };
    if matches!(query, Query::Path(_)) != path.is_some() {
        return usage();
    }
    let shown = path.map_or(&b""[..], |p| p.as_os_str().as_bytes());
    match value(known, query, path.unwrap_or(Path::new("/"))) {
        Ok(value) => {
            let value = value.unwrap_or_else(|| b"undefined".to_vec());
            let result = bu_diag::stdout(|out| out.write_all(&[&value[..], b"\n"].concat()));
            diag.finish(result, 0)
        }
        Err(e) => {
            let e = bu_diag::file_error(&e);
            let parts = [b"getconf: pathconf: ", shown, b": ", e.as_bytes(), b"\n"];
            complain(&parts, 3)
        }
    }
}
