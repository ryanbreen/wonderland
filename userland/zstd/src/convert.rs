//! Open inputs, choose and write outputs, and run a codec between them.
use crate::behind::behind;
use crate::{
    options::{refuse, Format, Mode, Options, Output, Refusal},
    report::{self, Progress, Trace},
};
use bu_sys::ScratchFile;
use bu_zstd::{fault_of, Dictionary, Fault, Limits};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::{self, File, FileTimes, Metadata, OpenOptions, Permissions},
    io::{self, BufReader, BufWriter, IsTerminal, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{fchown, FileTypeExt, MetadataExt, PermissionsExt},
        },
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

const STDIN: &[u8] = b"/*stdin*\\";
const STDOUT: &[u8] = b"/*stdout*\\";

/// The suffixes that -d takes off, and what it puts there instead.
const SUFFIXES: &[(&str, &str)] = &[
    (".zst", ""),
    (".tzst", ".tar"),
    (".gz", ""),
    (".tgz", ".tar"),
    (".lzma", ""),
    (".xz", ""),
    (".txz", ".tar"),
    (".lz4", ""),
    (".tlz4", ".tar"),
];
/// What --exclude-compressed skips: the suffixes above, and these. zstd 1.5.7
/// skipped a file with each of them.
const COMPRESSED: &[&str] = &[
    ".bz2", ".tbz2", ".lz", ".br", ".zip", ".7z", ".rar", ".jpg", ".jpeg", ".png", ".webp", ".mp3",
    ".mp4", ".woff2",
];

/// Why a file was not converted: a line for standard error, or nothing when
/// the reason is shown already.
enum Failure {
    Line(Vec<u8>),
    Status(u8, Vec<u8>),
    Shown,
}
type Attempt<T> = Result<T, Failure>;
/// The exit status after a write error.
const UNWRITTEN: u8 = 70;

/// What became of an input.
enum Done {
    Zstd,
    /// Another format was read or written.
    Other,
    /// It was only copied.
    Copy,
}

/// The place where outputs go: standard output, one file, or a file for each.
enum Sink<'a> {
    None,
    Out(File),
    One(&'a mut Target),
}

/// An output file under a temporary name.
struct Target {
    path: PathBuf,
    guard: Option<ScratchFile>,
    /// Nothing had this name when the output was opened.
    fresh: bool,
    file: Sparse,
}

/// Leaves holes where whole pages are zero.
struct Sparse {
    file: File,
    on: bool,
    hole: u64,
}
impl Sparse {
    fn skip(&mut self) -> io::Result<()> {
        if self.hole != 0 {
            self.file.seek(SeekFrom::Current(self.hole as i64))?;
            self.hole = 0;
        }
        Ok(())
    }
    fn finish(&mut self) -> io::Result<()> {
        if self.hole != 0 {
            let end = self.file.stream_position()? + self.hole;
            self.file.set_len(end)?;
            self.skip()?;
        }
        Ok(())
    }
}
impl Write for Sparse {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        const PAGE: usize = 4096;
        if !self.on {
            return self.file.write(data);
        }
        let zero = |page: &&[u8]| page.len() == PAGE && page.iter().all(|&b| b == 0);
        let empty = data.chunks(PAGE).take_while(zero).count() * PAGE;
        self.hole += empty as u64;
        let rest = &data[empty..];
        if rest.is_empty() {
            return Ok(empty);
        }
        self.skip()?;
        let full = rest.chunks(PAGE).take_while(|page| !zero(page)).count() * PAGE;
        self.file.write_all(&rest[..full.min(rest.len())])?;
        Ok(empty + full.min(rest.len()))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// Counts bytes for the summary and the progress line.
struct Count<'a, T>(T, &'a Cell<u64>, &'a dyn Fn());
impl<T: Read> Read for Count<'_, T> {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(data)?;
        self.1.set(self.1.get() + n as u64);
        (self.2)();
        Ok(n)
    }
}
impl<T: Write> Write for Count<'_, T> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.0.write(data)?;
        self.1.set(self.1.get() + n as u64);
        (self.2)();
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Notes that the output is at fault, and not the input.
struct Sound<'a, W>(W, &'a AtomicBool);
impl<W: Write> Write for Sound<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = self.0.write(data);
        if n.as_ref()
            .is_err_and(|e| e.kind() != io::ErrorKind::Interrupted)
        {
            self.1.store(false, Ordering::Relaxed);
        }
        n
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn line(parts: &[&[u8]]) -> Failure {
    Failure::Line(parts.concat())
}
/// A descriptor of our own for standard output, unless it is closed.
fn stdout() -> io::Result<File> {
    bu_sys::stdout_ready()?;
    Ok(io::stdout().as_fd().try_clone_to_owned()?.into())
}

fn failed(name: &[u8], e: &io::Error) -> Failure {
    let reason = bu_diag::file_error(e);
    line(&[b"zstd: ", name, b": ", reason.as_bytes(), b"\n"])
}

/// Bytes that could not be written end the work.
fn unwritten(e: &io::Error) -> Failure {
    let reason = bu_diag::file_error(e);
    let text = format!("zstd: error {UNWRITTEN} : Write error : cannot write block : {reason} \n");
    Failure::Status(UNWRITTEN, text.into_bytes())
}

/// The device and inode that identify a file.
type Id = (u64, u64);
fn id(m: &Metadata) -> Id {
    (m.dev(), m.ino())
}

/// Whether the file read is no longer the one found, or was written to.
/// A writer can set the modification time back, but not the change time.
fn changed(read: &Metadata, now: &Metadata) -> bool {
    let data = |m: &Metadata| {
        let times = (m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec());
        (m.len(), times)
    };
    id(read) != id(now) || read.is_file() && data(read) != data(now)
}

pub struct Run<'a> {
    o: &'a Options,
    dictionary: Option<Dictionary>,
    /// The file that the dictionary came from.
    source: Option<Id>,
    /// What no output may replace: the inputs, also those that are skipped, and
    /// the outputs placed so far.
    taken: RefCell<BTreeSet<Id>>,
    trace: Option<Trace>,
}

/// A yes or no from standard input.
fn agreed(question: &[u8]) -> bool {
    let _ = io::stderr().write_all(question);
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).is_ok() && answer.starts_with(['y', 'Y'])
}

impl<'a> Run<'a> {
    /// `dictionary` comes with the metadata of the file that was read for it.
    pub fn new(o: &'a Options, dictionary: Option<(Dictionary, Metadata)>) -> Self {
        let inputs = o.files.iter().chain(&o.dictionary).chain(&o.patch_from);
        // An input can be a link: both it and its file count.
        let found = inputs.flat_map(|f| [fs::symlink_metadata(f), fs::metadata(f)]);
        let source = dictionary.as_ref().map(|(_, m)| id(m));
        let found = found.flatten().map(|m| id(&m)).chain(source);
        let taken = RefCell::new(found.collect());
        Self {
            o,
            dictionary: dictionary.map(|(d, _)| d),
            source,
            taken,
            trace: None,
        }
    }
    /// Open the file of --trace, which must not be one that the run needs: a
    /// line in a dictionary would make what was compressed with it unreadable.
    pub fn trace(
        &mut self,
        path: &OsStr,
        version: &str,
        files: &[OsString],
    ) -> Result<(), Refusal> {
        let refused = |why: &str| {
            refuse(
                1,
                [b"zstd: ", path.as_bytes(), why.as_bytes(), b"\n"].concat(),
            )
        };
        let outputs: Vec<PathBuf> = match &self.o.output {
            _ if self.o.mode == Mode::Test => Vec::new(),
            Output::File(path) => vec![path.into()],
            Output::Stdout => Vec::new(),
            Output::Beside => files.iter().flat_map(|f| self.beside(f).ok()).collect(),
        };
        let mut streams = Vec::new();
        if files.iter().any(|f| f == "-") {
            streams.extend(bu_sys::stdin_file().and_then(|f| f.metadata()));
        }
        // What standard input holds goes to standard output unless -o is given.
        // A test writes no results.
        let piped = matches!(self.o.output, Output::Beside) && !streams.is_empty();
        let writes = piped || matches!(self.o.output, Output::Stdout);
        if writes && self.o.mode != Mode::Test {
            streams.extend(stdout().and_then(|f| f.metadata()));
        }
        // A terminal or /dev/null can serve as several files. An input that was
        // missing can be the trace itself, once that is made.
        let inputs = files.iter().filter(|f| *f != "-").map(Path::new);
        let busy = |m: &Metadata| {
            let names = outputs.iter().map(PathBuf::as_path).chain(inputs.clone());
            let found = names.filter_map(|p| fs::metadata(p).ok());
            !m.file_type().is_char_device()
                && (self.taken.borrow().contains(&id(m))
                    || found
                        .chain(streams.iter().cloned())
                        .any(|f| id(&f) == id(m)))
        };
        let trace = Trace::new(path, version, busy)
            .map_err(|e| refused(&format!(": {}", bu_diag::file_error(&e))))?;
        if trace.is_none() {
            for file in inputs {
                if let Err(e) = fs::metadata(file) {
                    let why = bu_diag::file_error(&e);
                    return Err(refuse(1, bu_zstd::cannot_stat(file.as_os_str(), &why)));
                }
            }
            let why = " is an input, a dictionary, or an output; --trace needs its own file";
            return Err(refused(why));
        }
        self.trace = trace;
        Ok(())
    }
    fn say(&self, level: i32, text: impl AsRef<[u8]>) {
        if self.o.display >= level {
            let _ = io::stderr().write_all(text.as_ref());
        }
    }
    fn restores(&self) -> bool {
        self.o.mode != Mode::Compress
    }

    /// Convert every input, and return the exit status.
    pub fn all(&self, files: &[OsString]) -> u8 {
        let many = files.len() > 1;
        let mut one = None;
        if let (Output::File(path), false) = (&self.o.output, self.o.mode == Mode::Test) {
            if many && !self.joins(path) {
                return 1;
            }
            if many {
                match self.target(path.into(), None) {
                    Ok(target) => one = Some(target),
                    Err(e) => return self.tell(e),
                }
            }
        }
        if many && matches!(self.o.output, Output::Stdout) && self.o.mode != Mode::Test {
            self.say(3, "zstd: WARNING: all input files will be processed and concatenated into stdout. \nThe concatenated output CANNOT regenerate original file names nor directory structure. \n");
        }
        let mut sums = (0, 0);
        let (mut done, mut status) = (0, 0);
        for (i, file) in files.iter().enumerate() {
            match self.file(file, (i + 1, files.len()), one.as_mut()) {
                Ok((from, to)) => {
                    done += 1;
                    sums.0 += from;
                    sums.1 += to;
                }
                Err(e) => {
                    status = self.tell(e);
                    // The next output has no room or no place either.
                    if status == UNWRITTEN {
                        return status;
                    }
                }
            }
        }
        if let Some(target) = one {
            // An incomplete output is of no use, and an older one may be.
            if status != 0 {
                return status;
            }
            if let Err(e) = self.keep(target, None) {
                return self.tell(e);
            }
        }
        if self.o.dir.as_ref().is_some_and(|dir| !dir.mirror) {
            let mut names: Vec<_> = files
                .iter()
                .filter_map(|f| Path::new(f).file_name())
                .collect();
            names.sort();
            for pair in names.windows(2).filter(|pair| pair[0] == pair[1]) {
                let name = pair[0].as_bytes();
                self.say(
                    2,
                    [b"WARNING: Two files have same filename: ", name, b"\n"].concat(),
                );
            }
        }
        if many && done != 0 && !self.quiet() {
            self.say(2, report::total(self.restores(), done, sums));
        }
        status
    }

    /// Whether --exclude-compressed skips a file.
    fn excluded(&self, path: &OsStr) -> bool {
        let mut skipped = SUFFIXES.iter().map(|(suffix, _)| suffix).chain(COMPRESSED);
        self.o.exclude_compressed
            && !self.restores()
            && skipped.any(|s| path.as_bytes().ends_with(s.as_bytes()))
    }

    fn tell(&self, e: Failure) -> u8 {
        match e {
            Failure::Line(text) => {
                self.say(1, text);
                1
            }
            Failure::Status(status, text) => {
                self.say(1, text);
                status
            }
            Failure::Shown => 1,
        }
    }

    /// Standard output carries data, so the summary needs -v or --progress.
    fn quiet(&self) -> bool {
        self.o.display < 3
            && self.o.progress != Some(true)
            && self.o.mode != Mode::Test
            && matches!(self.o.output, Output::Stdout)
    }

    /// Whether to go on with several inputs and one output.
    fn joins(&self, path: &OsStr) -> bool {
        if self.o.display < 2 {
            if !self.o.force {
                self.say(1, "Concatenating multiple processed inputs into a single output loses file metadata. \nAborting. \n");
            }
            return self.o.force;
        }
        self.say(
            2,
            [
                b"zstd: WARNING: all input files will be processed and concatenated into a single output file: ",
                path.as_bytes(),
                b" \nThe concatenated output CANNOT regenerate original file names nor directory structure. \n",
            ]
            .concat(),
        );
        if self.o.remove {
            self.say(
                2,
                "Since it's a destructive operation, input files will not be removed. \n",
            );
        }
        if self.o.force || agreed(b"Proceed? (y/n): ") {
            return true;
        }
        self.say(2, "Aborting... \n");
        false
    }

    /// The name of the output that goes with an input.
    fn beside(&self, path: &OsStr) -> Attempt<PathBuf> {
        let bytes = path.as_bytes();
        let mut name = bytes.to_vec();
        if self.restores() {
            let base = Path::new(path).file_name().unwrap_or(path).len();
            let known = |&&(suffix, _): &&(&str, &str)| {
                base > suffix.len() && bytes.ends_with(suffix.as_bytes())
            };
            let Some((suffix, plain)) = SUFFIXES.iter().find(known) else {
                return Err(line(&[
                    b"zstd: ",
                    bytes,
                    b": unknown suffix (.zst/.tzst/.gz/.tgz/.lzma/.xz/.txz/.lz4/.tlz4 expected). Can't derive the output file name. Specify it with -o dstFileName. Ignoring.\n",
                ]));
            };
            name.truncate(bytes.len() - suffix.len());
            name.extend(plain.as_bytes());
        } else {
            name.extend(self.o.format.suffix().as_bytes());
        }
        let name = PathBuf::from(OsStr::from_bytes(&name));
        let Some(dir) = &self.o.dir else {
            return Ok(name);
        };
        let root = Path::new(&dir.path);
        if !dir.mirror {
            return Ok(root.join(name.file_name().unwrap_or_default()));
        }
        if name.components().any(|c| c == Component::ParentDir) {
            return Err(line(&[
                b"zstd: --output-dir-mirror cannot compress '",
                bytes,
                b"' into '",
                dir.path.as_bytes(),
                b"' \n",
            ]));
        }
        let parts = name
            .components()
            .filter(|c| matches!(c, Component::Normal(_)));
        Ok(root.join(parts.collect::<PathBuf>()))
    }

    /// Make the directories of a mirrored output. A link below the chosen
    /// directory could lead out of it, so none is followed.
    fn enclose(&self, root: &Path, dest: &Path) -> Attempt<()> {
        let dir = dest.parent().unwrap_or(root);
        let mut below = dir.ancestors().take_while(|d| *d != root);
        let made = match below.find(|d| d.is_symlink()) {
            Some(_) => Err(io::ErrorKind::NotADirectory.into()),
            None => fs::create_dir_all(dir),
        };
        made.map_err(|e| failed(dir.as_os_str().as_bytes(), &e))
    }

    /// Open an output, after asking to replace an existing one.
    fn target(&self, path: PathBuf, input: Option<&Metadata>) -> Attempt<Target> {
        let name = path.as_os_str().as_bytes().to_vec();
        let error = |e| failed(&name, &e);
        let existing = fs::symlink_metadata(&path).ok();
        // A device takes the data itself. Anything else is replaced as a whole,
        // and so is a link in the directory chosen for the outputs.
        let found = match self.o.dir {
            Some(_) => existing.clone(),
            None if existing.is_none() => None,
            None => fs::metadata(&path).ok(),
        };
        let device = found.filter(|m| {
            let kind = m.file_type();
            kind.is_char_device() || kind.is_block_device() || kind.is_fifo()
        });
        if device.is_some() {
            let file = OpenOptions::new().write(true).open(&path).map_err(error)?;
            let on = false;
            let file = Sparse { file, on, hole: 0 };
            return Ok(Target {
                path,
                guard: None,
                fresh: false,
                file,
            });
        }
        let fresh = existing.is_none();
        if let Some(old) = existing {
            if old.is_dir() {
                return Err(error(io::ErrorKind::IsADirectory.into()));
            }
            if self.taken.borrow().contains(&id(&old)) {
                if input.is_some_and(|m| id(m) == id(&old)) {
                    return Err(line(&[
                        b"zstd: Refusing to open an output file which will overwrite the input file \n",
                    ]));
                }
                let why = b" is an input or an earlier output; not overwritten \n";
                return Err(line(&[b"zstd: ", &name, why]));
            }
            if !self.o.force {
                let exists = [b"zstd: ", &name[..], b" already exists; "].concat();
                let from_stdin = self.o.files.iter().any(|f| f == "-");
                if self.o.display < 2 || from_stdin {
                    return Err(line(&[&exists, b"not overwritten  \n"]));
                }
                if !agreed(&[&exists[..], b"overwrite (y/n) ? "].concat()) {
                    self.say(2, "Not overwritten  \n \n");
                    return Err(Failure::Shown);
                }
            }
        }
        let temp = path.with_file_name(format!(".zstd-{}", std::process::id()));
        let mode = if input.is_some() { 0o600 } else { 0o666 };
        let (guard, file) = ScratchFile::create_with_mode(temp, mode).map_err(error)?;
        // Another spelling of the temporary name can lead to the same file, and
        // the cleanup would then remove the finished output.
        let own = id(&file.metadata().map_err(error)?);
        if fs::symlink_metadata(&path).is_ok_and(|m| id(&m) == own) {
            return Err(line(&[b"zstd: ", &name, b": reserved temporary path\n"]));
        }
        // zstd(1): holes are the default for files, and for restored data only.
        let on = self.o.sparse.unwrap_or(self.restores());
        Ok(Target {
            path,
            guard: Some(guard),
            fresh,
            file: Sparse { file, on, hole: 0 },
        })
    }

    /// Give a finished output its name, and the input's owner, mode, and times.
    /// Returns false for a device, which keeps nothing.
    fn keep(&self, mut target: Target, input: Option<&Metadata>) -> Attempt<bool> {
        let result = (|| {
            target.file.finish()?;
            let Some(guard) = target.guard.take() else {
                return Ok(false);
            };
            let file = &target.file.file;
            if let Some(m) = input {
                // Only root can give a file away, but others can choose among
                // their groups.
                if fchown(file, Some(m.uid()), Some(m.gid())).is_err() {
                    let _ = fchown(file, None, Some(m.gid()));
                }
                file.set_permissions(Permissions::from_mode(m.mode() & 0o777))?;
                let times = FileTimes::new().set_accessed(m.accessed()?);
                file.set_times(times.set_modified(m.modified()?))?;
            }
            if self.o.remove {
                file.sync_all()?;
            }
            // This fails if another process made the file meanwhile.
            let entry = |name| bu_sys::Entry { parent: None, name };
            let replace = !target.fresh || self.o.force;
            entry(guard.path()).publish(&entry(&target.path), replace)?;
            guard.keep()?;
            // --rm relies on this file, so look once the temporary name is gone.
            let placed = id(&fs::symlink_metadata(&target.path)?);
            if placed != id(&file.metadata()?) {
                return Err(io::Error::other("replaced by another file"));
            }
            self.taken.borrow_mut().insert(placed);
            Ok(true)
        })();
        result.map_err(|e: io::Error| failed(target.path.as_os_str().as_bytes(), &e))
    }

    fn file(
        &self,
        path: &OsStr,
        place: (usize, usize),
        one: Option<&mut Target>,
    ) -> Attempt<(u64, u64)> {
        let stdin = path == "-";
        let name = if stdin { STDIN } else { path.as_bytes() };
        let beside = matches!(self.o.output, Output::Beside) && self.o.mode != Mode::Test;
        let beside = if beside && !stdin {
            Some(self.beside(path)?)
        } else {
            None
        };
        let mut meta = None;
        let input = if stdin {
            if !self.o.force && io::stdin().is_terminal() {
                return Err(line(&[b"zstd: refusing terminal input\n"]));
            }
            bu_sys::stdin_file().map_err(|e| failed(name, &e))?
        } else {
            // The outputs can need the dictionary, so --rm must not take it.
            // The reference also refuses to compress it without --rm.
            let guarded = !self.restores() || self.o.remove;
            let dictionary = |m: &Metadata| guarded && Some(id(m)) == self.source;
            let both = b" as an input file and dictionary \n";
            let both = || Err(line(&[b"zstd: cannot use ", name, both]));
            if self.source.is_some() && fs::metadata(path).is_ok_and(|m| dictionary(&m)) {
                return both();
            }
            if self.excluded(path) {
                return Ok((0, 0));
            }
            let ignored =
                |e: io::Error| Failure::Line(bu_zstd::cannot_stat(path, &bu_diag::file_error(&e)));
            let m = fs::metadata(path).map_err(ignored)?;
            if m.is_dir() {
                return Err(line(&[b"zstd: ", name, b" is a directory -- ignored \n"]));
            }
            let file = File::open(path).map_err(|e| {
                let reason = bu_diag::file_error(&e);
                line(&[b"zstd: ", name, b": ", reason.as_bytes(), b" \n"])
            })?;
            let read = file.metadata().map_err(|e| failed(name, &e))?;
            // The name can have changed hands since.
            if dictionary(&read) {
                return both();
            }
            meta = Some(read);
            file
        };
        // Only a regular file has a size to rely on.
        let size = match &meta {
            Some(m) if m.is_file() => Some(m.len()),
            _ => self.o.stream_size,
        };
        if self.o.show_params {
            let _ = io::stderr().write_all(&self.parameters(name, size));
        }
        if self.o.mode == Mode::Test {
            return self.finish(input, Sink::None, (name, b""), size, place);
        }
        if let Some(target) = one {
            let label = target.path.as_os_str().as_bytes().to_vec();
            return self.finish(input, Sink::One(target), (name, &label), size, place);
        }
        let dest = match (&self.o.output, beside) {
            (Output::File(path), _) => PathBuf::from(path),
            (_, Some(dest)) => {
                if let Some(dir) = self.o.dir.as_ref().filter(|dir| dir.mirror) {
                    self.enclose(Path::new(&dir.path), &dest)?;
                }
                dest
            }
            _ => {
                let asked = self.o.force || self.o.stdout;
                if !self.restores() && !asked && io::stdout().is_terminal() {
                    return Err(line(&[b"zstd: refusing terminal output\n"]));
                }
                let out = stdout().map_err(|e| unwritten(&e))?;
                return self.finish(input, Sink::Out(out), (name, STDOUT), size, place);
            }
        };
        let label = dest.as_os_str().as_bytes().to_vec();
        let mut target = self.target(dest, meta.as_ref())?;
        let sizes = self.finish(input, Sink::One(&mut target), (name, &label), size, place)?;
        if self.keep(target, meta.as_ref())? && self.o.remove && !stdin {
            // Another file can have the name by now, or this one more data.
            let now = fs::metadata(path).map_err(|e| failed(name, &e))?;
            if meta.is_some_and(|read| changed(&read, &now)) {
                let why = b" changed after it was read; not removed \n";
                return Err(line(&[b"zstd: ", name, why]));
            }
            fs::remove_file(path).map_err(|e| failed(name, &e))?;
        }
        Ok(sizes)
    }

    /// The lines of --show-default-cparams.
    fn parameters(&self, name: &[u8], size: Option<u64>) -> Vec<u8> {
        let p = self.o.defaults(size);
        let head = match size {
            Some(n) => format!(" ({n} bytes)\n"),
            None => " (src size unknown)\n".into(),
        };
        let rows = [
            ("windowLog", p.window),
            ("chainLog", p.chain),
            ("hashLog", p.hash),
            ("searchLog", p.search),
            ("minMatch", p.min_match),
            ("targetLength", p.target),
        ];
        let rows: String = rows
            .iter()
            .map(|(k, v)| format!(" - {k:<13} : {v}\n"))
            .collect();
        let kind = format!(
            " - strategy      : ZSTD_{} ({})\n",
            p.strategy_name(),
            p.strategy
        );
        [name, head.as_bytes(), rows.as_bytes(), kind.as_bytes()].concat()
    }

    /// Run the codec, and show the line for a single input.
    fn finish(
        &self,
        input: File,
        sink: Sink,
        (name, dest): (&[u8], &[u8]),
        size: Option<u64>,
        place: (usize, usize),
    ) -> Attempt<(u64, u64)> {
        let shown = self
            .o
            .progress
            .unwrap_or_else(|| io::stderr().is_terminal());
        let shown = shown && !(self.quiet() || self.o.display < 2 && self.o.progress.is_none());
        let restores = self.restores();
        let progress = Cell::new(Some(Progress::new(shown, place, name)));
        let with = |f: &dyn Fn(&mut Progress)| {
            if let Some(mut p) = progress.take() {
                f(&mut p);
                progress.set(Some(p));
            }
        };
        let (from, to) = (Cell::new(0), Cell::new(0));
        let tick = || with(&|p| p.update(restores, from.get(), to.get(), size));
        if restores {
            with(&|p| p.start());
        }
        let start = Instant::now();
        let reader = Count(input, &from, &tick);
        // While data are restored, writing takes as long as the rest.
        let apart = restores && self.o.workers != 0;
        let sound = AtomicBool::new(true);
        let copied = match sink {
            Sink::None => self.convert(reader, Count(io::sink(), &to, &tick), size),
            Sink::Out(out) => {
                let mut out = Sound(out, &sound);
                if apart {
                    behind(&mut out, |out| {
                        self.convert(reader, Count(out, &to, &tick), size)
                    })
                } else {
                    self.convert(reader, Count(out, &to, &tick), size)
                }
            }
            Sink::One(target) => {
                let mut out = Sound(&mut target.file, &sound);
                if apart {
                    behind(&mut out, |out| {
                        self.convert(reader, Count(out, &to, &tick), size)
                    })
                } else {
                    self.convert(reader, Count(out, &to, &tick), size)
                }
            }
        };
        with(&|p| p.clear());
        let sizes = (from.get(), to.get());
        // As with the reference, the other formats leave no line.
        if let (Some(trace), Ok(Done::Zstd)) = (&self.trace, &copied) {
            let level = if restores { None } else { Some(self.o.level) };
            // One piece of work is too short to share.
            let shared = self.o.workers != 0 && sizes.0 > 512 << 10;
            let workers = if shared && !restores {
                self.o.workers
            } else {
                0
            };
            let dictionary = self.dictionary.as_ref().map_or(0, Dictionary::len);
            trace
                .add(level, workers, dictionary, sizes, start.elapsed())
                .map_err(|e| failed(b"trace", &e))?;
        }
        match copied {
            Err(e) if !sound.load(Ordering::Relaxed) => Err(unwritten(&e)),
            Err(e) => Err(self.explain(name, &e)),
            Ok(Done::Copy) => Ok(sizes),
            Ok(_) => {
                if self.o.display >= 3 || place.1 == 1 && !self.quiet() {
                    let summary = match self.restores() {
                        true => report::restored(name, sizes.1),
                        false => report::compressed(name, sizes, dest),
                    };
                    self.say(if self.o.progress == Some(true) { 1 } else { 2 }, summary);
                }
                Ok(sizes)
            }
        }
    }

    fn convert(
        &self,
        mut input: impl Read,
        out: impl Write,
        size: Option<u64>,
    ) -> io::Result<Done> {
        let level = self.o.level.clamp(1, 9) as u8;
        if !self.restores() {
            match self.o.format {
                Format::Zstd => {
                    // Files in proc(5) say that they are empty. A pipe can be.
                    let mut head = Vec::new();
                    if size.is_none_or(|n| n == 0) {
                        input.by_ref().take(1).read_to_end(&mut head)?;
                    }
                    let size = match (size, head.is_empty()) {
                        (Some(0), false) => None,
                        (None, true) => Some(0),
                        (size, _) => size,
                    };
                    let (settings, _) = self.o.settings(size, self.dictionary.as_ref());
                    bu_zstd::encode_with((&head[..]).chain(input), out, &settings)?;
                    return Ok(Done::Zstd);
                }
                Format::Gzip => {
                    let (mut input, mut out) = (BufReader::new(input), BufWriter::new(out));
                    bu_flate::encode(&mut input, &mut out, bu_flate::Format::Gzip, level, None, 0)?;
                    out.flush()?;
                }
                Format::Lz4 => {
                    let settings = bu_lz4::Settings {
                        level: self.o.level,
                        size,
                        checksum: self.o.check,
                    };
                    bu_lz4::encode(&mut input, &mut { out }, &settings)?;
                }
                format => {
                    let xz = format == Format::Xz;
                    let mut out = BufWriter::new(out);
                    let options = bu_xz::Options {
                        format: if xz {
                            bu_xz::Format::Xz
                        } else {
                            bu_xz::Format::Lzma
                        },
                        level,
                        threads: 1,
                        ..bu_xz::Options::default()
                    };
                    bu_xz::encode(input, &mut out, options)?;
                    out.flush()?;
                }
            }
            return Ok(Done::Other);
        }
        self.restore(&mut input, &mut { out })
    }

    /// Expand an input of any format, or copy it.
    fn restore(&self, input: &mut dyn Read, out: &mut dyn Write) -> io::Result<Done> {
        let mut done = Done::Other;
        // Six bytes tell the format, and a small file fits in whole.
        let (mut start, mut n) = ([0; 4096], 0);
        while n < 6 {
            match input.read(&mut start[n..]) {
                Ok(0) => break,
                Ok(more) => n += more,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        let head = &start[..n.min(6)];
        let whole = (&start[..n]).chain(input);
        let copies = matches!(self.o.output, Output::Stdout) && self.o.force;
        let copies = self.o.pass_through.unwrap_or(copies) && self.o.mode != Mode::Test;
        // The decoder of our own format writes whole blocks.
        let ours = head.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]);
        let mut out = BufWriter::with_capacity(if ours { 0 } else { 8 << 10 }, out);
        match *head {
            [0x1f, 0x8b, _, _, ..] => {
                let mut work = bu_flate::Work::default();
                let mut whole = BufReader::new(whole);
                let stats =
                    bu_flate::decode(&mut whole, &mut out, bu_flate::Format::Gzip, &mut work)?;
                if stats.trailing {
                    out.flush()?;
                    return Err(io::Error::new(io::ErrorKind::InvalidData, Fault::Trailing));
                }
            }
            [0xfd, b'7', b'z', b'X', b'Z', 0] | [0x5d, 0, 0, ..] => {
                let options = bu_xz::Options::default();
                bu_xz::decode(whole, &mut out, options, &mut bu_xz::Meter::default())?;
            }
            [0x04, 0x22, 0x4d, 0x18, ..] => {
                let mut whole = BufReader::new(whole);
                let mut next = Vec::new();
                loop {
                    next.clear();
                    whole.by_ref().take(4).read_to_end(&mut next)?;
                    if next.is_empty() {
                        break;
                    }
                    if next != bu_lz4::MAGIC {
                        // Another format can follow, as in the reference.
                        out.flush()?;
                        return self.restore(&mut (&next[..]).chain(whole), out.get_mut());
                    }
                    bu_lz4::decode(&mut whole, &mut out)?;
                }
            }
            _ if copies && bu_zstd::is_plain(head) => {
                io::copy(&mut { whole }, &mut out)?;
                done = Done::Copy;
            }
            _ => {
                let limits = Limits {
                    window: self.o.window_limit(),
                    dictionary: self.dictionary.as_ref(),
                    check: self.o.check,
                };
                bu_zstd::decode_with(whole, &mut out, &limits)?;
                done = Done::Zstd;
            }
        }
        out.flush()?;
        Ok(done)
    }

    /// The reference's words for a failure, where a capture shows them.
    fn explain(&self, name: &[u8], e: &io::Error) -> Failure {
        if let Some(fault) = bu_lz4::fault_of(e) {
            use bu_lz4::Fault;
            let kind = match fault {
                Fault::Foreign => "unsupported format ",
                Fault::Truncated => "unfinished lz4 stream ",
                Fault::Version => "lz4 decompression error : ERROR_headerVersion_wrong ",
                Fault::Reserved => "lz4 decompression error : ERROR_reservedFlag_set ",
                Fault::BlockSize => "lz4 decompression error : ERROR_maxBlockSize_invalid ",
                Fault::HeaderSum => "lz4 decompression error : ERROR_headerChecksum_invalid ",
                Fault::BlockSum => "lz4 decompression error : ERROR_blockChecksum_invalid ",
                Fault::Sum => "lz4 decompression error : ERROR_contentChecksum_invalid ",
                Fault::Size => "lz4 decompression error : ERROR_frameSize_wrong ",
                Fault::Data => "lz4 decompression error : ERROR_decompressionFailed ",
            };
            return line(&[b"zstd: ", name, b": ", kind.as_bytes(), b"\n"]);
        }
        let decoding = |reason: &str| {
            let text = format!(" : Decoding error (36) : {reason} \n");
            line(&[name, text.as_bytes()])
        };
        match fault_of(e) {
            Some(Fault::Unsupported | Fault::Trailing) => {
                line(&[b"zstd: ", name, b": unsupported format \n"])
            }
            Some(Fault::Short) => line(&[b"zstd: ", name, b": unknown header \n"]),
            Some(Fault::Empty) => line(&[b"zstd: ", name, b": unexpected end of file \n"]),
            Some(Fault::Truncated) => line(&[name, b" : Read error (39) : premature end \n"]),
            Some(Fault::Checksum) => decoding("Restored data doesn't match checksum"),
            Some(Fault::Dictionary) => decoding("Dictionary mismatch"),
            Some(Fault::Corrupt) => decoding("Data corruption detected"),
            Some(Fault::Window { need, limit }) => {
                let log = 64 - need.saturating_sub(1).leading_zeros();
                let more = need.div_ceil(1 << 20);
                let text = format!(" : Window size larger than maximum : {need} > {limit} \n");
                let advice = format!(" : Use --long={log} or --memory={more}MB \n");
                line(&[
                    name,
                    b" : Decoding error (36) : Frame requires too much memory for decoding \n",
                    name,
                    text.as_bytes(),
                    name,
                    advice.as_bytes(),
                ])
            }
            Some(Fault::Size) => {
                Failure::Status(11, b"zstd: error 11 : Src size is incorrect \n".to_vec())
            }
            None => failed(name, e),
        }
    }
}
