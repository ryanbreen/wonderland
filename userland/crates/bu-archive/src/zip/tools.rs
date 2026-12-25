//! Info-ZIP command interfaces. Paths and comments stay in their original bytes.
use super::*;
use std::{
    fs,
    io::BufRead,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};
mod inspect;
mod options;
mod place;
mod record;
mod repair;
mod report;
mod update;
pub(super) mod volumes;
use record::{Archive, Create, Input, Item, Onto};
use volumes::Source;
#[cfg(test)]
mod tests;

/// The options of zipnote and zipsplit.
#[derive(Default)]
struct Args {
    flags: Vec<u8>,
    paths: Vec<Vec<u8>>,
    dir: PathBuf,
    limit: u64,
    /// The bytes that zipsplit leaves free next to the first part.
    room: u64,
}
/// The arguments of zipnote or zipsplit are wrong.
fn misused(cmd: &str, why: &str) -> io::Error {
    let line = format!("{cmd} error: Invalid command arguments ({why})\n");
    fail(bu_sys::stdout(), &[line.as_bytes()], 16)
}
impl Args {
    fn has(&self, b: u8) -> bool {
        self.flags.contains(&b)
    }
    fn parse(cmd: &str, args: impl Iterator<Item = Vec<u8>>) -> Result<Self> {
        let mut args = args.peekable();
        let mut a = Args {
            limit: 36_000,
            ..Default::default()
        };
        let mut options = true;
        while let Some(v) = args.next() {
            if options && v == b"--" {
                options = false;
                continue;
            }
            if !options || v.len() < 2 || v[0] != b'-' {
                a.paths.push(v);
                continue;
            }
            let flags = &v[1..];
            for (i, &flag) in flags.iter().enumerate() {
                let rest = &flags[i + 1..];
                match (cmd, flag) {
                    ("zipsplit", b'n' | b'b' | b'r') | ("zipnote", b'b') => {
                        let val = if !rest.is_empty() {
                            rest.to_vec()
                        } else {
                            args.next()
                                .ok_or_else(|| misused(cmd, "need to specify zip file"))?
                        };
                        if flag == b'b' {
                            a.dir = path(&val).to_owned()
                        } else {
                            let size = std::str::from_utf8(&val).ok();
                            let size = size.and_then(|s| s.parse().ok());
                            // A part has an end record in any case.
                            let size = size.filter(|&n| flag == b'r' || n > 22);
                            let why = "invalid size given. Use option -h for help.";
                            let size = size.ok_or_else(|| misused(cmd, why))?;
                            *(if flag == b'n' {
                                &mut a.limit
                            } else {
                                &mut a.room
                            }) = size;
                        }
                        break;
                    }
                    ("zipnote", b'w' | b'q') | ("zipsplit", b't' | b's' | b'q' | b'i' | b'p') => {
                        a.flags.push(flag)
                    }
                    ("zipnote", _) => return Err(misused(cmd, "unknown option")),
                    _ => return Err(misused(cmd, "Use option -h for help.")),
                }
            }
        }
        if a.paths.len() > 1 {
            return Err(misused(cmd, "can only specify one zip file"));
        }
        Ok(a)
    }
}

/// The reason for a file without an end record.
fn no_end(cmd: &str, name: &[u8]) -> io::Error {
    let warnings = [
        "missing end signature--probably not a zip file (did you",
        "remember to use binary mode when you transferred it?)",
        "(if you are trying to read a damaged archive try -F)",
    ];
    let warnings = warnings.map(|text| format!("{cmd} warning: {text}\n"));
    let warnings = warnings.concat();
    let start = format!("{cmd} error: Zip file structure invalid (");
    let lines: &[&[u8]] = &[warnings.as_bytes(), start.as_bytes(), name, b")\n"];
    match cmd {
        "zipnote" => fail(bu_sys::messages(), lines, 3),
        _ => fail(bu_sys::stdout(), lines, 3),
    }
}

/// The archive `name` can't be opened, or is a directory.
fn cannot_open(cmd: &str, name: &[u8], cause: &io::Error) -> io::Error {
    if cmd == "zipnote" && cause.kind() == io::ErrorKind::IsADirectory {
        return no_end(cmd, name);
    }
    let cause = bu_diag::file_error(cause);
    let line = [cmd.as_bytes(), b": ", name, b": ", cause.as_bytes(), b"\n"];
    fail(bu_sys::messages(), &line, 1)
}

fn execute(cmd: &str, argv: impl Iterator<Item = OsString>) -> Result<u8> {
    let mut args = argv.skip(1).map(OsString::into_vec).peekable();
    if args.peek().is_some_and(|s| s == b"--help" || s == b"-h") {
        let usage=match cmd{
"zipnote"=>"[-wq] [-b DIR] ARCHIVE\nPrint notes, or with -w read changed ones from standard input.",
_=>"[-tipqs] [-n BYTES] [-r BYTES] [-b DIR] ARCHIVE\nPartition whole members into independent archives.",
};
        return writeln!(bu_sys::stdout(), "Usage: {cmd} {usage}").map(|()| 0);
    }
    let a = Args::parse(cmd, args)?;
    let mut name = a
        .paths
        .first()
        .ok_or_else(|| bad("archive name required"))?
        .clone();
    if name != b"-" && path(&name).extension().is_none() && !path(&name).exists() {
        name.extend(b".zip")
    }
    let dest = path(&name);
    let mut ar = {
        let file = File::open(dest)
            .and_then(|f| match f.metadata()?.is_dir() {
                true => Err(io::ErrorKind::IsADirectory.into()),
                false => Ok(f),
            })
            .map_err(|e| cannot_open(cmd, &name, &e))?;
        Archive::open(Source::new(file)?).map_err(|e| {
            if e.kind() != io::ErrorKind::InvalidData
                || e.to_string() != super::directory::MISSING_END
            {
                return e;
            }
            no_end(cmd, &name)
        })?
    };
    match cmd {
        "zipsplit" => return ar.split(dest, &a).map(|()| 0),
        "zipnote" if !a.has(b'w') => return ar.notes().map(|()| 0),
        "zipnote" => {
            let mut data = Vec::new();
            io::stdin().read_to_end(&mut data)?;
            ar.edit(&data)?
        }
        _ => return Err(bad("unknown command")),
    }
    ar.save(
        dest,
        &(0..ar.items.len()).collect::<Vec<_>>(),
        if ar.source.is_some() {
            Onto::Itself
        } else {
            Onto::Nothing
        },
    )?;
    Ok(0)
}
/// Run the ZIP tool `cmd`; `version` is its package's version.
pub fn run(cmd: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let argv: Vec<OsString> = argv.collect();
    if argv.len() == 2 && argv[1] == "--version" {
        return bu_sys::finish(cmd, bu_diag::print_version(cmd, version));
    }
    let result = if cmd == "zip" {
        update::run(
            version,
            argv.into_iter().skip(1).map(OsString::into_vec).collect(),
        )
    } else if cmd == "funzip" {
        funzip::run(argv.into_iter().skip(1).map(OsString::into_vec))
    } else {
        execute(cmd, argv.into_iter())
    };
    match result {
        Ok(status) => status.into(),
        Err(e) => match e.get_ref().and_then(|x| x.downcast_ref::<Exit>()) {
            Some(exit) => exit.0.into(),
            None => {
                bu_sys::eprintln!("{cmd}: {}", bu_diag::file_error(&e));
                ExitCode::FAILURE
            }
        },
    }
}
