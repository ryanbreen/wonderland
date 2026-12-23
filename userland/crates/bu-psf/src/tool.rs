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
    path::{Path, PathBuf},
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
    /// files is refused before any is emptied or made.
    fn run(&self, job: &Job) -> Result<(), Failure> {
        let font = open(&job.font)?;
        let table = match &job.table {
            NewTable::Read(path) => Some(open(path)?),
            _ => None,
        };
        let font_out = job.font_out.as_deref().map(present).transpose()?;
        let table_out = job.table_out.as_deref().map(present).transpose()?;
        let mut inputs = vec![(&font, &*job.font)];
        if let (NewTable::Read(path), Some(table)) = (&job.table, &table) {
            inputs.push((table, path));
        }
        let outputs = [(&font_out, &job.font_out), (&table_out, &job.table_out)];
        let there = outputs.into_iter().filter_map(|(out, path)| match out {
            Some(Output::Open(file)) => Some((file, path.as_deref()?)),
            _ => None,
        });
        distinct(&inputs, &there.collect::<Vec<Opened>>())?;
        if let (Some(Output::New(a)), Some(Output::New(b))) = (&font_out, &table_out) {
            if a.same(b) {
                return Err(same_file(&shown(b.path), &shown(a.path)));
            }
        }
        let font_out = font_out.map(Output::open).transpose()?;
        let table_out = table_out.map(Output::open).transpose()?;
        let outputs = [(&font_out, &job.font_out), (&table_out, &job.table_out)]
            .into_iter()
            .filter_map(|(out, path)| Some((out.as_ref()?, path.as_deref()?)));
        let outputs: Vec<Opened> = outputs.collect();
        // Another program may have put one of the files at a new name since.
        distinct(&inputs, &outputs)?;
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

/// An output before any is made.
enum Output<'a> {
    /// None is standard output. The file keeps what it has until `empty`.
    Open(Option<File>),
    New(New<'a>),
}

/// An output that is not there yet: the name given, and the directory and the
/// name in it that the file will have, which differ when the first is a link.
struct New<'a> {
    path: &'a OsStr,
    directory: PathBuf,
    id: (u64, u64),
    name: OsString,
}

/// Open an output that is there, and find where one that is not will be.
fn present(path: &OsStr) -> Result<Output<'_>, Failure> {
    if path == "-" {
        return Ok(Output::Open(None));
    }
    match File::options().write(true).open(path) {
        Ok(file) => Ok(Output::Open(Some(file))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => New::find(path, e).map(Output::New),
        Err(e) => Err(e),
    }
    .map_err(unopened(CANT_CREATE, path))
}

impl Output<'_> {
    fn open(self) -> Result<Option<File>, Failure> {
        match self {
            Output::Open(file) => Ok(file),
            Output::New(New { path, .. }) => {
                let mut options = File::options();
                let file = options.write(true).create(true).truncate(false).open(path);
                file.map(Some).map_err(unopened(CANT_CREATE, path))
            }
        }
    }
}

impl<'a> New<'a> {
    fn find(path: &'a OsStr, missing: io::Error) -> io::Result<Self> {
        let mut file = PathBuf::from(path);
        // Opening it has followed these links, so they come to an end.
        while let Ok(link) = fs::read_link(&file) {
            file.pop();
            file.push(link);
        }
        let Some(name) = file.file_name().map(OsStr::to_owned) else {
            return Err(missing);
        };
        let directory = match file.parent() {
            Some(parent) if parent != Path::new("") => parent.to_path_buf(),
            _ => ".".into(),
        };
        let meta = fs::metadata(&directory)?;
        Ok(Self {
            path,
            directory,
            id: (meta.dev(), meta.ino()),
            name,
        })
    }

    /// Whether another will be the same file.
    fn same(&self, other: &Self) -> bool {
        let (a, b) = (&self.name, &other.name);
        let ascii = a.is_ascii() && b.is_ascii();
        self.id == other.id
            && (a == b || (!ascii || a.eq_ignore_ascii_case(b)) && self.alike(b).unwrap_or(false))
    }

    /// Whether the file system takes another name for this one, in capitals or
    /// in another form of Unicode. A directory of our own shows it, so that no
    /// other program sees the names.
    fn alike(&self, other: &OsStr) -> io::Result<bool> {
        let own = format!(".psf-{}", std::process::id());
        let own = self.directory.join(own);
        fs::create_dir(&own)?;
        let first = own.join(&self.name);
        let made = File::options().write(true).create_new(true).open(&first);
        let alike = made.map(|_| own.join(other).exists());
        let _ = fs::remove_file(&first);
        let _ = fs::remove_dir(&own);
        alike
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

fn same_file(name: &str, other: &str) -> Failure {
    let message = format!("Unable to open file: {name}: Same file as {other}");
    (CANT_CREATE, message)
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
            return Err(same_file(&name, other));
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
    use std::os::unix::fs::PermissionsExt;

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
        // A refused run makes no file, not even one that it takes back: by then,
        // another program could have put its own there. An old time on the
        // directory shows that.
        std::os::unix::fs::symlink("new", path("dangling")).unwrap();
        std::os::unix::fs::symlink(".", path("here")).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH;
        for (mode, font_out, table_out) in [
            (0o644, "new", "font"),
            (0o444, "new", "font"),
            (0o644, "dangling", "font"),
            (0o644, "new", "new"),
            (0o644, "dangling", "new"),
            (0o644, "new", "dangling"),
            (0o644, "new", "here/new"),
        ] {
            let names = (mode, font_out, table_out);
            let mode = fs::Permissions::from_mode(mode);
            fs::set_permissions(path("font"), mode).unwrap();
            File::open(&dir.0).unwrap().set_modified(old).unwrap();
            let (status, _) = run(None, Some(font_out), Some(table_out)).unwrap_err();
            assert_eq!(status, 73, "{names:?}");
            assert!(!path("new").exists(), "{names:?}");
            let modified = fs::metadata(&dir.0).unwrap().modified().unwrap();
            assert_eq!(modified, old, "{names:?}");
            assert_eq!(fs::read(path("font")).unwrap(), font, "{names:?}");
        }
        // Names that differ only in case are one file on some file systems.
        let files = || fs::read_dir(&dir.0).unwrap().count();
        let before = files();
        let result = run(None, Some("new"), Some("NEW"));
        if path("FONT").exists() {
            assert_eq!(result.unwrap_err().0, 73);
            assert_eq!(files(), before);
        } else {
            assert_eq!(result, Ok(()));
            assert_eq!(files(), before + 2);
        }
        // Different files, and what is not a regular file, are still written.
        assert_eq!(run(Some("table"), Some("out"), None), Ok(()));
        assert!(fs::read(path("out")).unwrap().starts_with(&font[..2]));
        assert_eq!(run(None, Some("/dev/null"), Some("/dev/null")), Ok(()));
    }
}
