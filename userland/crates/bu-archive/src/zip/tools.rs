//! Info-ZIP command interfaces. Paths and comments stay in their original bytes.
use super::*;
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};
mod inspect;
mod options;
mod record;
mod repair;
mod report;
mod update;
mod volumes;
use record::{Archive, Create, Input, Item};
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
                    ("zipsplit", b'n' | b'b') | ("zipnote", b'b') => {
                        let val = if !rest.is_empty() {
                            rest.to_vec()
                        } else {
                            args.next().ok_or_else(|| bad("missing value"))?
                        };
                        if flag == b'b' {
                            a.dir = path(&val).to_owned()
                        } else {
                            a.limit = std::str::from_utf8(&val)
                                .ok()
                                .and_then(|s| s.parse().ok())
                                .ok_or_else(|| bad("invalid size"))?
                        }
                        break;
                    }
                    ("zipnote", b'w')
                    | ("zipsplit", b't' | b's' | b'q') => a.flags.push(flag),
                    _ => return Err(bad("invalid command arguments")),
                }
            }
        }
        Ok(a)
    }
}

fn extract_first(mut reader: impl Read) -> Result<()> {
    // A pipe can deliver the signature in pieces; read up to four bytes first.
    let mut head = Vec::with_capacity(4);
    match reader.by_ref().take(4).read_to_end(&mut head) {
        // Nothing can be read from a directory, so it has no signature.
        Err(e) if e.kind() != io::ErrorKind::IsADirectory => return Err(e),
        _ => {}
    }
    let gzip = head.starts_with(&[31, 139]);
    if !gzip && head != b"PK\x03\x04" {
        return Err(fail(
            io::stderr(),
            &[b"funzip error: input not a zip or gzip file\n"],
            3,
        ));
    }
    let mut r = BufReader::new(io::Cursor::new(head).chain(reader));
    let mut w = io::stdout().lock();
    let mut work = bu_flate::Work::default();
    if gzip {
        bu_flate::decode_member(&mut r, &mut w, &mut work)?;
    } else {
        bu_flate::first_member(&mut r, &mut w, &mut work)?;
        let mut next = [0; 4];
        if r.read_exact(&mut next).is_ok() && next == *b"PK\x03\x04" {
            eprintln!("funzip warning: zipfile has more than one entry--rest ignored")
        }
    }
    w.flush()
}

/// zipnote's reason for a file without an end record.
fn no_end(name: &[u8]) -> io::Error {
    let lines: &[&[u8]] = &[
        b"zipnote warning: missing end signature--probably not a zip file (did you\n",
        b"zipnote warning: remember to use binary mode when you transferred it?)\n",
        b"zipnote warning: (if you are trying to read a damaged archive try -F)\n",
        b"zipnote error: Zip file structure invalid (",
        name,
        b")\n",
    ];
    fail(io::stderr(), lines, 3)
}

/// The archive `name` can't be opened, or is a directory.
fn cannot_open(cmd: &str, name: &[u8], cause: &io::Error) -> io::Error {
    if cmd == "zipnote" && cause.kind() == io::ErrorKind::IsADirectory {
        return no_end(name);
    }
    let cause = bu_diag::file_error(cause);
    let line = [cmd.as_bytes(), b": ", name, b": ", cause.as_bytes(), b"\n"];
    fail(io::stderr(), &line, 1)
}

fn execute(cmd: &str, argv: impl Iterator<Item = OsString>) -> Result<u8> {
    let mut args = argv.skip(1).map(OsString::into_vec).peekable();
    if args.peek().is_some_and(|s| s == b"--help" || s == b"-h") {
        let usage=match cmd{
"zipnote"=>"[-w] ARCHIVE\nPrint notes or read changes on standard input.",
"zipsplit"=>"[-t] [-n BYTES] [-b DIR] ARCHIVE\nPartition whole members into independent archives.",
_=>"[ARCHIVE]\nWrite the first member of a ZIP or gzip stream.",
};
        return writeln!(io::stdout(), "Usage: {cmd} {usage}").map(|()| 0);
    }
    if cmd == "funzip" {
        let mut input = args.next();
        if input
            .as_ref()
            .is_some_and(|p| p.starts_with(b"-") && p.len() > 1)
        {
            input = args.next()
        }
        return match input {
            Some(p) if p != b"-" => extract_first(File::open(path(&p)).map_err(|_| {
                let line: &[u8] = b"funzip error: cannot find input file\n";
                fail(io::stderr(), &[line], 2)
            })?),
            _ => extract_first(io::stdin().lock()),
        }
        .map(|()| 0);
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
            if cmd != "zipnote"
                || e.kind() != io::ErrorKind::InvalidData
                || e.to_string() != super::directory::MISSING_END
            {
                return e;
            }
            no_end(&name)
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
        ar.source.is_some(),
    )?;
    Ok(0)
}
/// Run the ZIP tool `cmd`; `version` is its package's version.
pub fn run(cmd: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    let argv: Vec<OsString> = argv.collect();
    if argv.len() == 2 && argv[1] == "--version" {
        return bu_sys::finish(cmd, bu_diag::print_version(cmd, version));
    }
    let result = if cmd == "zip" {
        update::run(
            version,
            argv.into_iter().skip(1).map(OsString::into_vec).collect(),
        )
    } else {
        execute(cmd, argv.into_iter())
    };
    match result {
        Ok(status) => status.into(),
        Err(e) => match e.get_ref().and_then(|x| x.downcast_ref::<Exit>()) {
            Some(exit) => exit.0.into(),
            None => {
                eprintln!("{cmd}: {}", bu_diag::file_error(&e));
                ExitCode::FAILURE
            }
        },
    }
}
