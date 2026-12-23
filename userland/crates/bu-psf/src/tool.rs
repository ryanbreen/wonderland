//! The one job behind psfaddtable, psfgettable, psfstriptable, and psfxtable:
//! read a font, and write it, its table, or both.
use crate::{decode, encode, text, Fault, Table};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::Path,
    process::ExitCode,
};

// sysexits(3), as the reference uses them.
const USAGE: u8 = 64;
const DATA: u8 = 65;
const NO_INPUT: u8 = 66;
const CANT_CREATE: u8 = 73;
const IO: u8 = 74;

/// What the font written holds as its table.
#[derive(Debug, Eq, PartialEq)]
pub enum NewTable {
    /// The input font's own.
    Keep,
    /// None.
    Strip,
    /// The table in this text file.
    Read(OsString),
}

/// The files of one run. "-" is standard input or standard output.
#[derive(Debug, Eq, PartialEq)]
pub struct Job {
    pub font: OsString,
    pub table: NewTable,
    pub font_out: Option<OsString>,
    pub table_out: Option<OsString>,
}

/// What a command line asks for.
#[derive(Debug, Eq, PartialEq)]
pub enum Request {
    Run(Job),
    Help,
    Version,
    Usage,
}

/// One of the commands: its name, version, and help. The help's first line
/// is what a usage error prints.
pub struct Tool {
    pub name: &'static str,
    pub version: &'static str,
    pub help: &'static str,
}

/// A failure's status and message.
type Failure = (u8, String);

fn shown(path: &OsStr) -> String {
    String::from_utf8_lossy(path.as_bytes()).into_owned()
}

fn unopened(status: u8, path: &OsStr) -> impl FnOnce(io::Error) -> Failure + '_ {
    move |e| {
        let reason = bu_diag::file_error(&e);
        (
            status,
            format!("Unable to open file: {}: {reason}", shown(path)),
        )
    }
}

/// The word after a command's name when it is the only one and asks about the
/// command itself. The font and table names of these commands may otherwise
/// start with a dash.
pub fn about(args: &[OsString]) -> Option<Request> {
    match args {
        [only] if only == "--help" || only == "-h" => Some(Request::Help),
        [only] if only == "--version" || only == "-V" => Some(Request::Version),
        _ => None,
    }
}

impl Tool {
    /// Carry out a request and give the exit status.
    pub fn answer(&self, request: Request) -> ExitCode {
        let printed = |result: io::Result<()>| match result {
            Ok(()) => 0,
            Err(e) => self.report((IO, e.to_string())),
        };
        ExitCode::from(match request {
            Request::Help => printed(bu_diag::stdout(|out| writeln!(out, "{}", self.help))),
            Request::Version => printed(bu_diag::print_version(self.name, self.version)),
            Request::Usage => {
                let usage = self.help.lines().next().unwrap_or_default();
                let _ = writeln!(io::stderr(), "{usage}");
                USAGE
            }
            Request::Run(job) => match self.run(&job) {
                Ok(()) => 0,
                Err(failure) => self.report(failure),
            },
        })
    }

    fn report(&self, (status, message): Failure) -> u8 {
        self.warn(&message);
        status
    }

    fn warn(&self, message: &str) {
        let _ = writeln!(io::stderr(), "{}: {message}", self.name);
    }

    /// Every file is opened before any is read, so an output is emptied even
    /// when the font turns out to be bad. An output that is another of the
    /// files is refused before any is emptied, and leaves no new file.
    fn run(&self, job: &Job) -> Result<(), Failure> {
        let font = open(&job.font)?;
        let table = match &job.table {
            NewTable::Read(path) => Some(open(path)?),
            _ => None,
        };
        let mut made = Vec::new();
        let mut create = |path| create(path, &mut made);
        let font_out = job.font_out.as_deref().map(&mut create).transpose()?;
        let table_out = job.table_out.as_deref().map(&mut create).transpose()?;
        let mut inputs = vec![(&font, &*job.font)];
        if let (NewTable::Read(path), Some(table)) = (&job.table, &table) {
            inputs.push((table, path));
        }
        let outputs = [(&font_out, &job.font_out), (&table_out, &job.table_out)]
            .into_iter()
            .filter_map(|(out, path)| Some((out.as_ref()?, path.as_deref()?)));
        let outputs: Vec<Opened> = outputs.collect();
        if let Err(failure) = distinct(&inputs, &outputs) {
            made.into_iter().for_each(remove);
            return Err(failure);
        }
        for (out, path) in outputs {
            empty(out).map_err(unopened(CANT_CREATE, path))?;
        }

        let bytes = contents(font, &job.font)?;
        let mut font = decode(&bytes).map_err(|fault| {
            if fault != Fault::Magic {
                self.warn(&fault.to_string());
            }
            (DATA, format!("Bad magic number on {}", shown(&job.font)))
        })?;
        if let NewTable::Read(path) = &job.table {
            // With a table to read, the font's own is never looked at.
            if table_out.is_some() {
                return Err((DATA, "input font does not have an index".to_owned()));
            }
            let bytes = contents(table.expect("opened above"), path)?;
            let junk = |rest: &[u8]| {
                let rest = String::from_utf8_lossy(rest);
                self.warn(&format!("trailing junk ({rest}) ignored"));
            };
            let pairs = text::parse(&bytes, font.count as u32, text::Dialect::Font, junk)
                .map_err(|fault| (DATA, fault.to_string()))?;
            let mut new: Table = vec![Vec::new(); font.count];
            for (glyph, entry) in pairs {
                new[glyph as usize].push(entry);
            }
            font.table = Some(new);
        }
        if let (Some(out), Some(path)) = (table_out, &job.table_out) {
            let empty = vec![Vec::new(); font.count];
            finish(out, path, &listing(font.table.as_ref().unwrap_or(&empty)))?;
        }
        if let (Some(out), Some(path)) = (font_out, &job.font_out) {
            if job.table == NewTable::Strip {
                font.table = None;
            } else {
                font.table
                    .get_or_insert_with(|| vec![Vec::new(); font.count]);
            }
            finish(out, path, &encode(&font))?;
        }
        Ok(())
    }
}

/// None is standard input.
fn open(path: &OsStr) -> Result<Option<File>, Failure> {
    if path == "-" {
        return Ok(None);
    }
    File::open(path).map(Some).map_err(unopened(NO_INPUT, path))
}

/// None is standard output. The file keeps what it has until `empty`. A file
/// that was not there before is added to `made`.
fn create<'a>(path: &'a OsStr, made: &mut Vec<&'a Path>) -> Result<Option<File>, Failure> {
    if path == "-" {
        return Ok(None);
    }
    let name = Path::new(path);
    if let Ok(file) = File::options().write(true).create_new(true).open(name) {
        made.push(name);
        return Ok(Some(file));
    }
    // It is there, or it is a link to a file that may not be.
    let new = !name.exists();
    let mut options = File::options();
    let file = options.write(true).create(true).truncate(false).open(name);
    let file = file.map_err(unopened(CANT_CREATE, path))?;
    if new {
        made.push(name);
    }
    Ok(Some(file))
}

/// Take back a file that `create` made. A link to it stays.
fn remove(made: &Path) {
    if let Ok(file) = fs::canonicalize(made) {
        let _ = fs::remove_file(file);
    }
}

/// A device or a pipe has no length to change.
fn empty(out: &Option<File>) -> io::Result<()> {
    match out {
        Some(file) if file.metadata()?.is_file() => file.set_len(0),
        _ => Ok(()),
    }
}

/// An open file, or None for a standard stream, and its name.
type Opened<'a> = (&'a Option<File>, &'a OsStr);

/// What tells a regular file from others, whatever its names. Nothing else can
/// lose its contents.
fn identity(file: &Option<File>, stream: impl AsFd) -> io::Result<Option<(u64, u64)>> {
    let meta = match file {
        Some(file) => file.metadata()?,
        None => File::from(stream.as_fd().try_clone_to_owned()?).metadata()?,
    };
    Ok(meta.is_file().then(|| (meta.dev(), meta.ino())))
}

/// Refuse an output that is an input or the other output. Both outputs may be
/// standard output, which gets one after the other.
fn distinct(inputs: &[Opened], outputs: &[Opened]) -> Result<(), Failure> {
    let mut seen = Vec::new();
    for (file, path) in inputs {
        let this = identity(file, io::stdin()).map_err(unopened(NO_INPUT, path))?;
        let name = file
            .as_ref()
            .map_or("standard input".into(), |_| shown(path));
        seen.push((this, name, false));
    }
    for (file, path) in outputs {
        let this = identity(file, io::stdout()).map_err(unopened(CANT_CREATE, path))?;
        let name = file
            .as_ref()
            .map_or("standard output".into(), |_| shown(path));
        let stdout = file.is_none();
        let same = |(other, _, also): &&(_, String, bool)| *other == this && !(stdout && *also);
        if let (Some(_), Some((_, other, _))) = (this, seen.iter().find(same)) {
            let message = format!("Unable to open file: {name}: Same file as {other}");
            return Err((CANT_CREATE, message));
        }
        seen.push((this, name, stdout));
    }
    Ok(())
}

fn contents(input: Option<File>, path: &OsStr) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    match input {
        Some(mut file) => file.read_to_end(&mut bytes),
        None => io::stdin().lock().read_to_end(&mut bytes),
    }
    .map_err(|e| {
        let reason = bu_diag::file_error(&e);
        (
            DATA,
            format!("Unable to read file: {}: {reason}", shown(path)),
        )
    })?;
    Ok(bytes)
}

fn finish(out: Option<File>, path: &OsStr, bytes: &[u8]) -> Result<(), Failure> {
    let reason = match out {
        Some(mut file) => file.write_all(bytes).map_err(|e| bu_diag::file_error(&e)),
        None => {
            return bu_diag::stdout(|out| out.write_all(bytes)).map_err(|e| (IO, e.to_string()))
        }
    };
    reason.map_err(|reason| {
        (
            IO,
            format!("Unable to write file: {}: {reason}", shown(path)),
        )
    })
}

/// A table in the form psfaddtable reads back.
fn listing(table: &Table) -> Vec<u8> {
    let mut out = String::from("#\n# Character table extracted from font\n#\n");
    for (glyph, entries) in table.iter().enumerate() {
        let names: Vec<String> = entries
            .iter()
            .map(|entry| {
                let parts: Vec<_> = entry.iter().map(|value| format!("U+{value:04x}")).collect();
                parts.join(", ")
            })
            .collect();
        out.push_str(&format!("0x{glyph:03x}\t{}\n", names.join(" ")));
    }
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const TOOL: Tool = Tool {
        name: "tool",
        version: "0",
        help: "",
    };

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_output_is_never_one_of_the_other_files() {
        let dir = Dir(std::env::temp_dir().join(format!("bu-psf-{}", std::process::id())));
        let path = |name: &str| dir.0.join(name);
        let _ = fs::remove_dir_all(&dir.0);
        fs::create_dir(&dir.0).unwrap();
        let font = [&b"\x36\x04\x00\x01"[..], &[7; 256]].concat();
        fs::write(path("font"), &font).unwrap();
        fs::write(path("table"), "1 U+0041\n").unwrap();
        fs::write(path("out"), "kept").unwrap();
        fs::hard_link(path("font"), path("hard")).unwrap();
        fs::hard_link(path("table"), path("hard-table")).unwrap();
        std::os::unix::fs::symlink("font", path("soft")).unwrap();
        let run = |table: Option<&str>, font_out: Option<&str>, table_out: Option<&str>| {
            let name = |name: &str| path(name).into_os_string();
            TOOL.run(&Job {
                font: name("font"),
                table: table.map_or(NewTable::Keep, |t| NewTable::Read(name(t))),
                font_out: font_out.map(name),
                table_out: table_out.map(name),
            })
        };
        for (table, font_out, table_out, other) in [
            (None, Some("font"), None, "font"),
            (None, Some("hard"), None, "font"),
            (None, Some("soft"), None, "font"),
            (None, None, Some("hard"), "font"),
            (None, Some("out"), Some("font"), "font"),
            (Some("table"), Some("table"), None, "table"),
            (Some("table"), Some("hard-table"), None, "table"),
            (None, Some("out"), Some("out"), "out"),
        ] {
            let same = font_out.filter(|_| table_out.is_none() || table_out == font_out);
            let same = path(same.or(table_out).unwrap());
            let message = format!(
                "Unable to open file: {}: Same file as {}",
                same.display(),
                path(other).display()
            );
            let names = (table, font_out, table_out);
            assert_eq!(
                run(table, font_out, table_out),
                Err((73, message)),
                "{names:?}"
            );
            assert_eq!(fs::read(path("font")).unwrap(), font, "{names:?}");
            assert_eq!(fs::read(path("table")).unwrap(), b"1 U+0041\n", "{names:?}");
            assert_eq!(fs::read(path("out")).unwrap(), b"kept", "{names:?}");
        }
        // A refused run leaves no new file, and no link to one is lost.
        std::os::unix::fs::symlink("new", path("dangling")).unwrap();
        for (font_out, table_out) in [
            ("new", "font"),
            ("dangling", "font"),
            ("new", "new"),
            ("dangling", "new"),
            ("new", "dangling"),
        ] {
            let names = (font_out, table_out);
            let (status, _) = run(None, Some(font_out), Some(table_out)).unwrap_err();
            assert_eq!(status, 73, "{names:?}");
            assert!(!path("new").exists(), "{names:?}");
            assert!(path("dangling").is_symlink(), "{names:?}");
            assert_eq!(fs::read(path("font")).unwrap(), font, "{names:?}");
        }
        // Different files, and what is not a regular file, are still written.
        assert_eq!(run(Some("table"), Some("out"), None), Ok(()));
        assert!(fs::read(path("out")).unwrap().starts_with(&font[..2]));
        assert_eq!(run(None, Some("/dev/null"), Some("/dev/null")), Ok(()));
    }
}
