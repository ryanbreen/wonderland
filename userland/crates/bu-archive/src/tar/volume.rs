//! GNU tar 1.35 §§9.6–9.7 and Tar Internals. Volume framing stays
//! below the archive decoder. It lists the first label and consumes
//! continuation headers before forwarding the next payload bytes.
use super::*;
use blocking::hint;
use bu_bytes::ByteSlice;
use bu_quote::locale;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{BufRead, Seek},
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::{MetadataExt, PermissionsExt},
    },
    process::Command,
};
use write::{emit, num, prefix, put, record};

const FATAL: &str = "tar: Error is not recoverable: exiting now";
const EXITING: &str = "Error is not recoverable: exiting now";
const NOT_TAR: &str = "This does not look like a tar archive";
const COMPRESSED: &str = "Cannot use multi-volume compressed archives";

#[derive(Default)]
pub(crate) struct Config {
    pub multi: bool,
    pub force_local: bool,
    pub label: Option<Vec<u8>>,
    pub counter: Option<Vec<u8>>,
    command: Option<Vec<u8>>,
    limit: u64,
    pub(crate) files: Vec<Vec<u8>>,
    body: RefCell<Option<Body>>,
    // Offset 0 can precede the member header, even inside a pax
    // extension. Check the decoded name and size before exposing the entry.
    expected: RefCell<Option<(Vec<u8>, u64)>>,
    output: RefCell<Option<Identity>>,
    /// How many global headers the archive has.
    globals: Cell<u64>,
    /// Whether a header is read next, and not what belongs to the last one.
    pub(super) header: Cell<bool>,
}

struct Body {
    name: Vec<u8>,
    start: u64,
    /// The bytes that earlier volumes hold.
    before: u64,
    size: u64,
}

pub(crate) struct Part<'a> {
    name: &'a [u8],
    offset: u64,
    left: u64,
}

/// Why a volume is not the next one, in the original's words.
fn refusal(text: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

/// A volume that has something else where the rest of a file must be.
fn elsewhere(name: &[u8]) -> io::Error {
    refusal(format!(
        "{} is not continued on this volume",
        locale(OsStr::from_bytes(name))
    ))
}

impl Body {
    fn part(&self, pos: u64) -> Option<Part<'_>> {
        let offset = pos.checked_sub(self.start)? + self.before;
        (offset < self.size).then(|| Part {
            name: &self.name,
            offset,
            left: self.size - offset,
        })
    }
}

pub(crate) fn local(name: &[u8]) -> Result<()> {
    if name
        .split(|&c| c == b'/')
        .next()
        .is_some_and(|s| s.contains(&b':'))
    {
        return Err(bad("remote archives (rmt) are not supported"));
    }
    Ok(())
}

fn usage(reason: &str) -> io::Error {
    io::Error::other(format!("{reason}\n{}", hint()))
}

impl Config {
    pub fn add_file(&mut self, name: &[u8]) -> bool {
        self.files.push(name.to_vec());
        self.files.len() > 1
    }

    pub fn length(&mut self, arg: &[u8]) -> Result<()> {
        // tar(1), Device selection and switching. Bare counts are KiB.
        self.limit = blocking::Blocking::bytes(arg, 1024, "tape length")?;
        self.multi = true;
        Ok(())
    }

    pub fn script(&mut self, command: Vec<u8>) {
        self.command = Some(command);
        self.multi = true;
    }

    pub fn validate(&self, o: &Options) -> Result<()> {
        // --force-local can follow -f, as in the colon-name capture.
        if !self.force_local {
            for file in &self.files {
                local(file)?;
            }
        }
        if !self.multi && self.files.len() > 1 {
            return Err(usage("Multiple archive files require '-M' option"));
        }
        if self.limit != 0 && self.limit < o.blocking.size as u64 {
            return Err(usage("Volume length cannot be less than record size"));
        }
        if self.multi
            && (o.compression.is_some()
                || o.op == b'c' && o.auto && filter::suffix(&o.archive).is_some())
        {
            return Err(usage(COMPRESSED));
        }
        if self.multi && matches!(o.op, b'r' | b'u' | b'A' | DELETE) {
            return Err(bad("editing a multi-volume archive is not supported"));
        }
        if o.op == b'c'
            && (self.multi || self.label.is_some())
            && matches!(o.format, Some(Format::V7 | Format::Ustar))
        {
            return Err(usage("GNU features wanted on incompatible archive format"));
        }
        if let Some(name) = &self.label {
            if o.op == b'c' && o.format != Some(Format::Pax) {
                // GNU tar 1.35 reserves a terminator and, with -M, space
                // for the volume suffix even on the first tape.
                let limit = if self.multi { 81 } else { 99 };
                if name.len() > limit {
                    return Err(usage(&format!(
                        "{}: Volume label is too long (limit is {limit} bytes)",
                        name.diagnostic()
                    )));
                }
            }
            if name.len() > PATH_LIMIT {
                return Err(bad("volume label too long"));
            }
        }
        Ok(())
    }

    pub fn member(&self, start: u64, e: &Entry) -> Result<()> {
        if let Some((name, size)) = self.expected.take() {
            let actual = if e.tar_format == "gnu" {
                &e.name[..e.name.len().min(100)]
            } else {
                &e.name
            };
            if name != actual || size != e.stored {
                return Err(elsewhere(&e.name));
            }
        }
        self.payload(start, &e.name, e.offset + e.stored);
        if let Some(body) = &mut *self.body.borrow_mut() {
            body.before = e.offset;
        }
        Ok(())
    }

    pub fn payload(&self, start: u64, name: &[u8], size: u64) {
        if self.multi && size > 0 {
            self.body.replace(Some(Body {
                name: name.to_vec(),
                start,
                before: 0,
                size,
            }));
        }
    }

    pub fn is_output(&self, id: Identity) -> bool {
        self.multi && *self.output.borrow() == Some(id)
    }

    pub fn check(&self, label: Option<&[u8]>) -> Result<()> {
        self.fits(label)
            .map_err(|err| io::Error::other(format!("{err}\n{FATAL}")))
    }

    /// Compare a volume's label with the one that is asked for.
    fn fits(&self, label: Option<&[u8]>) -> Result<()> {
        let Some(pattern) = &self.label else {
            return Ok(());
        };
        let Some(name) = label else {
            return Err(refusal(format!(
                "Archive not labeled to match ‘{}’",
                pattern.diagnostic()
            )));
        };
        if bu_walk::matches_bytes(pattern, name, false)
            || self.multi
                && bu_walk::matches_bytes(
                    &[pattern.as_slice(), b" Volume [1-9]*"].concat(),
                    name,
                    false,
                )
        {
            return Ok(());
        }
        Err(refusal(format!(
            "Volume {} does not match ‘{}’",
            locale(OsStr::from_bytes(name)),
            pattern.diagnostic()
        )))
    }
}

pub(super) fn first(o: &Options, h: &Block, label: Option<&[u8]>) -> Result<()> {
    o.volume.check(label)?;
    if let Some(name) = label {
        if (o.op == b't' || matches!(o.op, b'x' | b'd') && o.verbose) && o.files.is_empty() {
            // GNU tar writes a label without a mode, and others can give it one.
            let mode = if h[156] == b'V' { &h[100..108] } else { b"0" };
            let entry = Entry {
                mode: value(mode)? as u32 & 0o7777,
                mtime: (value(&h[136..148])?, 0),
                ..Entry::default()
            };
            display::describe(o, &entry, 0, name, true)?;
        }
    }
    Ok(())
}

fn part_name(name: &[u8], ordinal: u64) -> Vec<u8> {
    let mut fields = name.rsplitn(2, |&c| c == b'/');
    let leaf = fields.next().unwrap_or_default();
    [
        fields.next().unwrap_or(b"."),
        b"/GNUFileParts/",
        leaf,
        format!(".{ordinal}").as_bytes(),
    ]
    .concat()
}

// The volume-list and volume-write captures fix the old GNU V and M
// layouts. Leave unused fields (including magic) NUL-filled.
// The offset occupies the old GNU field after atime and ctime.
pub(crate) fn header(
    w: &mut impl Write,
    o: &Options,
    ordinal: u64,
    part: Option<Part<'_>>,
) -> Result<()> {
    let label = o.volume.label.as_ref().map(|text| {
        let mut name = text.clone();
        if o.volume.multi {
            name.extend_from_slice(format!(" Volume {ordinal}").as_bytes());
        }
        name
    });
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    if o.format == Some(Format::Pax) {
        let globals = &o.volume.globals;
        if ordinal == 1 {
            globals.set(o.metadata.pax.start(w, label.as_deref(), now)?);
            return Ok(());
        }
        // GNU tar, pax global header and GNUFileParts names, as seen in
        // the pax volume capture described in the suite README.
        let mut p = Vec::new();
        if let Some(name) = label {
            record(&mut p, "GNU.volume.label", &name)?;
        }
        if let Some(ref body) = part {
            record(&mut p, "GNU.volume.filename", body.name)?;
            record(&mut p, "GNU.volume.size", body.left.to_string().as_bytes())?;
            record(
                &mut p,
                "GNU.volume.offset",
                body.offset.to_string().as_bytes(),
            )?;
        }
        if !p.is_empty() {
            globals.set(globals.get() + 1);
            let name = o.metadata.pax.global_label(globals.get())?;
            prefix(w, &name, b'g', &p, now)?;
        }
        if let Some(body) = part {
            let e = Entry {
                name: part_name(body.name, ordinal),
                mode: FILE | 0o644,
                stored: body.left,
                // The part belongs to user and group 0, whose names it has like any member.
                user: owner(o, bu_sys::owner_name(0)),
                group: owner(o, bu_sys::group_name(0)),
                // test_pax_parts: apply the same time filters as for members.
                times: Some([(0, 0); 2]),
                ..Entry::default()
            };
            write::header(w, Format::Pax, &e, &o.metadata)?;
        }
    } else {
        if let Some(name) = label {
            if name.len() > 100 {
                return Err(bad("volume label too long"));
            }
            let mut h = [0; 512];
            h[156] = b'V';
            put(&mut h[..100], &name);
            num(&mut h[136..148], now, true)?;
            emit(w, &mut h)?;
        }
        if let Some(body) = part {
            let mut h = [0; 512];
            h[156] = b'M';
            put(&mut h[..100], body.name);
            num(&mut h[124..136], number(body.left)?, true)?;
            num(&mut h[369..381], number(body.offset)?, true)?;
            emit(w, &mut h)?;
        }
    }
    Ok(())
}

fn owner(o: &Options, name: Option<std::ffi::OsString>) -> Vec<u8> {
    let name = name.filter(|_| !o.numeric).unwrap_or_default();
    name.as_bytes().to_vec()
}

/// What tells one volume from another: its start, which file it is, and when that changed.
#[derive(Default, PartialEq)]
struct Look {
    start: Vec<u8>,
    file: [i64; 7],
}

// The label ordinal starts at one even when --volno-file seeds a
// different number for the prompt and TAR_VOLUME (GNU tar §9.6).
struct Media<'a> {
    o: &'a Options,
    name: Vec<u8>,
    /// The names of -f. One that the user or the script gives takes the place of the one
    /// that it was asked for.
    names: Vec<Vec<u8>>,
    /// The volume that is being read.
    look: Look,
    /// The volume before that.
    before: Look,
    /// The volumes that were refused in the place of this one, each with its start, or the
    /// reason why it could not be opened.
    tried: Vec<(Vec<u8>, Vec<u8>)>,
    /// The place in the list of names. Unlike the volume's number, it goes on after a
    /// volume that is not the right one.
    turn: usize,
    ordinal: u64,
    number: u64,
    counter: Option<File>,
    pos: u64,
    format: &'static str,
}

impl<'a> Media<'a> {
    fn new(o: &'a Options) -> Result<Self> {
        let mut number = 1;
        // Keep the descriptor through extraction. A member cannot redirect
        // the final update by replacing a path component with a link.
        let counter = if let Some(name) = &o.volume.counter {
            if o.volume.files.contains(name) {
                return Err(bad("volume number file is an archive"));
            }
            let mut options = OpenOptions::new();
            options.read(true).write(true);
            let mut f = match options.open(path(name)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    let file = options.create_new(true).open(path(name))?;
                    // volume-restore: -xp creates a new counter with
                    // unmasked file permissions. Leave existing modes alone.
                    if o.op == b'x' && o.preserve {
                        file.set_permissions(std::fs::Permissions::from_mode(0o666))?;
                    }
                    file
                }
                result => result?,
            };
            let mut data = Vec::new();
            // A decimal u64 occupies at most 20 digits plus a newline.
            (&mut f).take(22).read_to_end(&mut data)?;
            if !data.is_empty() {
                if data.len() > 21 {
                    return Err(bad("invalid volume number"));
                }
                number = digits(data.trim_ascii(), 10)?;
            }
            Some(f)
        } else {
            None
        };
        Ok(Self {
            o,
            name: o.archive.clone(),
            names: if o.volume.files.is_empty() {
                vec![o.archive.clone()]
            } else {
                o.volume.files.clone()
            },
            tried: Vec::new(),
            look: Look::default(),
            before: Look::default(),
            turn: 0,
            ordinal: 1,
            number,
            counter,
            pos: 0,
            format: if o.format == Some(Format::Pax) {
                "posix"
            } else {
                "gnu"
            },
        })
    }

    fn save(&mut self) -> Result<()> {
        if let Some(f) = &mut self.counter {
            f.rewind()?;
            f.set_len(0)?;
            writeln!(f, "{}", self.number)?;
        }
        Ok(())
    }

    fn prepare_output(&self, f: &File) -> Result<Identity> {
        let m = f.metadata()?;
        let id = (m.dev(), m.ino());
        if let Some(counter) = &self.counter {
            let n = counter.metadata()?;
            if id == (n.dev(), n.ino()) {
                return Err(bad("volume number file is an archive"));
            }
        }
        if m.is_file() {
            f.set_len(0)?;
        }
        Ok(id)
    }

    fn change(&mut self) -> Result<()> {
        self.ordinal = self
            .ordinal
            .checked_add(1)
            .ok_or_else(|| bad("too many volumes"))?;
        self.number = self
            .number
            .checked_add(1)
            .ok_or_else(|| bad("volume number overflow"))?;
        self.tried.clear();
        self.before = std::mem::take(&mut self.look);
        self.choose(false)
    }

    /// Take the next name for this volume from the list. From its end on, each name has had
    /// a volume, so ask the script or the user every time. With `again` the last name could
    /// not be opened: ask at once.
    fn choose(&mut self, again: bool) -> Result<()> {
        self.turn += usize::from(!again);
        let index = self.turn % self.names.len();
        self.name.clone_from(&self.names[index]);
        if again || self.turn >= self.names.len() {
            if let Some(command) = &self.o.volume.command {
                self.save()?;
                self.script(command)?;
            } else {
                self.prompt()?;
            }
            self.names[index].clone_from(&self.name);
        }
        // The descriptor went away with the volume before.
        if self.name == b"-" {
            let action = if self.o.op == b'c' { "write" } else { "open" };
            let reason = format!("-: Cannot {action}: Bad file descriptor\n{FATAL}");
            return Err(io::Error::other(reason));
        }
        if !self.o.volume.force_local {
            local(&self.name)?;
        }
        Ok(())
    }

    /// Say why the volume cannot be used, and choose another for the same number.
    fn refuse(&mut self, err: &io::Error, unopened: bool) -> Result<()> {
        let reason = bu_diag::file_error(err);
        let start = std::mem::take(&mut self.look).start;
        let start = if unopened { reason.clone().into_bytes() } else { start };
        // A script could give a volume that was refused for ever.
        let tried = (self.name.clone(), start);
        if self.o.volume.command.is_some() && self.tried.contains(&tried) {
            return Err(bad(EXITING));
        }
        self.tried.push(tried);
        if unopened {
            let name = reporting::tar_name(&self.name);
            let end = format!(": Warning: Cannot open: {reason}\n");
            report(&[b"tar: ", &name, end.as_bytes()]);
        } else if err.raw_os_error().is_some() {
            let name = reporting::tar_name(&self.name);
            let end = format!(": Cannot read: {reason}\n");
            report(&[b"tar: ", &name, end.as_bytes()]);
        } else if err.kind() == io::ErrorKind::UnexpectedEof {
            bu_sys::eprintln!("tar: {NOT_TAR}");
        } else {
            bu_sys::eprintln!("tar: {}", bu_quote::marks(&reason));
        }
        self.choose(unopened)
    }

    fn prompt(&mut self) -> Result<()> {
        let mut input: Box<dyn BufRead> =
            if self.o.display.stdin_used || self.o.op != b'c' && self.o.archive == b"-" {
                Box::new(io::BufReader::new(File::open("/dev/tty")?))
            } else {
                Box::new(io::stdin().lock())
            };
        loop {
            let name = format!("‘{}’", self.name.diagnostic());
            bu_sys::eprint!(
                "\x07Prepare volume #{} for {} and hit return: ",
                self.number,
                bu_quote::marks(&name)
            );
            io::stderr().flush()?;
            let mut reply = Vec::new();
            if (&mut input)
                .take(PATH_LIMIT as u64 + 3)
                .read_until(b'\n', &mut reply)?
                == 0
            {
                return Err(self.abandon("EOF where user reply was expected"));
            }
            let reply = reply.strip_suffix(b"\n").unwrap_or(&reply);
            // The first letter alone counts.
            match reply {
                [] | [b'y' | b'Y', ..] => return Ok(()),
                [b'q' | b'Q', ..] => return Err(self.abandon("No new volume; exiting.\n")),
                [b'n' | b'N', rest @ ..] => match rest.trim_ascii_start() {
                    b"" => bu_sys::eprintln!("File name not specified. Try again."),
                    name => {
                        self.name = name.to_vec();
                        return Ok(());
                    }
                },
                [b'?', ..] => bu_sys::eprint!(
                    " n name        Give a new file name for the next (and subsequent) volume(s)\n \
                     q             Abort tar\n \
                     y or newline  Continue operation\n{} \
                     ?             Print this list\n",
                    if self.o.restrict {
                        ""
                    } else {
                        " !             Spawn a subshell\n"
                    }
                ),
                [b'!', ..] if !self.o.restrict => {
                    Command::new(std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()))
                        .status()?;
                }
                _ => bu_sys::eprintln!("Invalid input. Type ? for help."),
            }
        }
    }

    /// The error for the lack of a volume. An archive that is being written is cut short.
    fn abandon(&self, reason: &str) -> io::Error {
        let cut = if self.o.op == b'c' {
            "\ntar: WARNING: Archive is incomplete"
        } else {
            ""
        };
        io::Error::other(format!("{reason}{cut}\n{FATAL}"))
    }

    fn script(&mut self, command: &[u8]) -> Result<()> {
        let (r, w) = io::pipe()?;
        let fd = w.as_raw_fd();
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(OsStr::from_bytes(command))
            .env("TAR_VERSION", self.o.version)
            .env("TAR_ARCHIVE", OsStr::from_bytes(&self.name))
            .env("TAR_VOLUME", self.number.to_string())
            .env(
                "TAR_BLOCKING_FACTOR",
                (self.o.blocking.size / 512).to_string(),
            )
            .env("TAR_SUBCOMMAND", format!("-{}", self.o.op as char))
            .env("TAR_FORMAT", self.format)
            .env("TAR_FD", fd.to_string());
        // The parent drops its copy after spawn so a silent script gives EOF.
        bu_sys::launch::share_descriptor(&mut cmd, w.as_fd());
        let mut child = cmd.spawn()?;
        drop(w);
        let mut name = Vec::new();
        let result = io::BufReader::new(r)
            .take(PATH_LIMIT as u64 + 2)
            .read_until(b'\n', &mut name);
        let status = child.wait()?;
        result?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "‘{}’ command failed\n{FATAL}",
                command.diagnostic()
            )));
        }
        if name.last() == Some(&b'\n') {
            name.pop();
        }
        if name.len() > PATH_LIMIT {
            return Err(bad("archive name too long"));
        }
        if !name.is_empty() {
            self.name = name;
        }
        Ok(())
    }
}

struct Writer<'a> {
    media: Media<'a>,
    file: Option<File>,
    used: u64,
    capacity: u64,
    /// Why the archive can't go on.
    failed: Option<String>,
}

impl Writer<'_> {
    fn next(&mut self) -> Result<()> {
        self.flush()?;
        drop(self.file.take());
        self.media.change()?;
        let o = self.media.o;
        let mut prefix = Vec::new();
        let body = o.volume.body.borrow();
        let part = body.as_ref().and_then(|b| b.part(self.media.pos));
        header(&mut prefix, o, self.media.ordinal, part)?;
        self.used = prefix.len() as u64;
        if self.used >= self.capacity {
            return Err(bad("volume too small for continuation and data"));
        }
        loop {
            o.backup.archive(o, path(&self.media.name))?;
            match output(path(&self.media.name)) {
                Ok(mut f) => {
                    let id = self.media.prepare_output(&f)?;
                    o.volume.output.replace(Some(id));
                    f.write_all(&prefix)?;
                    self.file = Some(f);
                    return Ok(());
                }
                Err(err) => self.media.refuse(&err, true)?,
            }
        }
    }

    fn send(&mut self, buf: &[u8]) -> Result<usize> {
        let n = buf.len().min((self.capacity - self.used) as usize);
        match self.file.as_mut() {
            Some(file) => file.write(&buf[..n]),
            None => Stdout::archive(true).write(&buf[..n]),
        }
    }

    fn push(&mut self, buf: &[u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.used == self.capacity {
            self.next()?;
        }
        let n = match self.send(buf) {
            // GNU tar, End of Tape. Only switch at a complete block.
            Err(e)
                if e.kind() == io::ErrorKind::StorageFull
                    && self.used != 0
                    && self.used.is_multiple_of(512) =>
            {
                self.next()?;
                self.send(buf)?
            }
            result => result?,
        };
        self.used += n as u64;
        self.media.pos += n as u64;
        Ok(n)
    }
}

impl Write for Writer<'_> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        // BufWriter may flush again on drop. Latch failures so dropping
        // the writer cannot run a rejected script a second time. The caller may
        // have taken the first failure for one of the file that it reads.
        if let Some(reason) = &self.failed {
            return Err(io::Error::other(reason.clone()));
        }
        let result = self.push(buf);
        let failure = result.as_ref().err();
        let failure = failure.filter(|e| e.kind() != io::ErrorKind::Interrupted);
        self.failed = failure.map(io::Error::to_string);
        result
    }
    fn flush(&mut self) -> Result<()> {
        match self.file.as_mut() {
            Some(f) => f.flush(),
            None => Stdout::archive(true).flush(),
        }
    }
}

// Verify the counter and archive identities before truncating either.
pub(crate) fn output(name: &Path) -> Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(name)
}

pub(crate) fn write(
    o: &Options,
    file: Option<File>,
    produce: impl FnOnce(&mut dyn Write) -> Result<()>,
) -> Result<()> {
    let record = o.blocking.size as u64;
    // GNU tar switches before starting a record after reaching -L.
    let capacity = if o.volume.limit == 0 {
        u64::MAX
    } else {
        o.volume
            .limit
            .checked_next_multiple_of(record)
            .ok_or_else(|| bad("volume size overflow"))?
    };
    let mut writer = Writer {
        media: Media::new(o)?,
        file,
        used: 0,
        capacity,
        failed: None,
    };
    if let Some(file) = &writer.file {
        writer.media.prepare_output(file)?;
    }
    produce(&mut writer)?;
    let remaining = pad(writer.used, record);
    zeros(&mut writer, remaining)?;
    writer.flush()?;
    writer.media.save()
}

struct Reader<'a> {
    media: Media<'a>,
    source: Source,
    replay: io::Cursor<Vec<u8>>,
    /// How long the volumes were that have been read, and their checksums, when a script gives them.
    read: BTreeSet<(u64, u64)>,
}

/// A volume that is read, with what tells its data from that of others.
struct Source {
    file: Box<dyn Read>,
    sum: Option<(u64, u64)>,
}
impl Source {
    fn none() -> Self {
        Self {
            file: Box::new(io::empty()),
            sum: None,
        }
    }
}
impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let n = self.file.read(buf)?;
        if let Some((len, sum)) = &mut self.sum {
            *len += n as u64;
            *sum = bu_crc::crc64(*sum, &buf[..n]);
        }
        Ok(n)
    }
}

/// Open a volume, and look at it if a script chose it.
fn open(o: &Options, name: &[u8]) -> Result<(Source, Look)> {
    let mut look = Look::default();
    let sum = o.volume.command.is_some().then_some((0, 0));
    // Who writes to a pipe can wait for an answer, and no pipe gives the same data twice.
    let mut pipe = true;
    let mut file: Box<dyn Read> = if name == b"-" {
        Box::new(io::stdin())
    } else {
        let file = File::open(path(name))?;
        let m = file.metadata()?;
        pipe = !m.is_file() && matches!(m.mode() & TYPE, FIFO | SOCKET);
        let (dev, ino) = (m.dev() as i64, m.ino() as i64);
        look.file = if m.is_file() {
            let (size, m_time, c_time) = (m.size() as i64, m.mtime(), m.ctime());
            [dev, ino, size, m_time, m.mtime_nsec(), c_time, m.ctime_nsec()]
        } else {
            // In the same drive there can be another tape.
            [dev, ino, 0, 0, 0, 0, 0]
        };
        Box::new(file)
    };
    if sum.is_some() && !pipe {
        // The first block alone can be the same in two volumes, as the header of a long name is.
        let size = o.blocking.size.clamp(20 * 512, 1 << 20);
        look.start.reserve(size);
        // An error comes again when the volume is read.
        let _ = file.by_ref().take(size as u64).read_to_end(&mut look.start);
        file = Box::new(io::Cursor::new(look.start.clone()).chain(file));
    }
    Ok((Source { file, sum }, look))
}

impl Reader<'_> {
    fn next(&mut self) -> Result<()> {
        // The volume is closed before the script or the user puts another in its place.
        let last = std::mem::replace(&mut self.source, Source::none()).sum;
        self.media.change()?;
        // A script could go on to copy the same volumes into place for ever.
        if last.is_some_and(|sum| !self.read.insert(sum)) {
            return Err(bad(EXITING));
        }
        loop {
            let (err, unopened) = match open(self.media.o, &self.media.name) {
                Err(err) => (err, true),
                Ok((source, look)) => {
                    // A script could give the volume that was just read for ever. One that has
                    // not been looked at, in a pipe, is known by its data once it has been read.
                    let known = !look.start.is_empty();
                    if known && look == self.media.before {
                        return Err(bad(EXITING));
                    }
                    self.source = source;
                    self.media.look = look;
                    match self.enter() {
                        Ok(()) => return Ok(()),
                        Err(err) => {
                            // Two volumes that are refused can come through one pipe.
                            let read = self.source.sum.filter(|_| self.media.look.start.is_empty());
                            if let Some((len, sum)) = read {
                                self.media.look.start = [len, sum].map(u64::to_ne_bytes).concat();
                            }
                            (err, false)
                        }
                    }
                }
            };
            self.source = Source::none();
            self.media.refuse(&err, unopened)?;
        }
    }

    /// Read the headers of a volume up to the data that goes on from the last one. An
    /// error means that this is not the next volume, and leaves everything as it was.
    fn enter(&mut self) -> Result<()> {
        let mut h = block(&mut self.source)?;
        let config = &self.media.o.volume;
        let body = config.body.borrow();
        let part = body.as_ref().and_then(|b| b.part(self.media.pos));
        let mut pax = Pax::default();
        let mut replay = Vec::new();
        if h[156] == b'V' && valid(&h) {
            config.fits(Some(field(&h[..100])))?;
            h = block(&mut self.source)?;
        } else if h[156] == b'g' && valid(&h) {
            // Retain the full global record between members so ordinary
            // pax defaults are applied by the archive decoder.
            let size = unsigned(&h[124..136])?;
            let raw = bytes(&mut self.source, size + pad(size, 512), EXT_LIMIT)?;
            pax.parse(&raw[..size as usize], None, None)?;
            config.fits(pax.label.as_deref())?;
            if part.is_none() && pax.volume_name.is_none() {
                if pax.volume_offset.is_some() || pax.volume_size.is_some() {
                    return Err(bad("unexpected pax continuation"));
                }
                replay.extend_from_slice(&h);
                replay.extend_from_slice(&raw);
                self.replay = io::Cursor::new(replay);
                return Ok(());
            }
            h = block(&mut self.source)?;
        } else {
            config.fits(None)?;
        }
        // Between members the volume can start with a block of a long name, which can have
        // any byte in the place of the type.
        let continued = h[156] == b'M' && valid(&h);
        let damaged = part.is_some() || h[156] == b'M' && config.header.get();
        if damaged && !valid(&h) && h != [0; 512] {
            return Err(bad(NOT_TAR));
        }
        if part.is_some() || pax.volume_name.is_some() || continued {
            let expected = part.as_ref().map_or(field(&h[..100]), |part| part.name);
            let expected = expected.to_vec();
            let wrong = || elsewhere(&expected);
            let (name, offset, left) = if let Some(name) = pax.volume_name.as_deref() {
                // GNUFileParts is a regular file header. Long names and
                // large sizes can have a local pax extension.
                let mut local = Pax::default();
                if h[156] == b'x' && valid(&h) {
                    let size = unsigned(&h[124..136])?;
                    local.parse(&bytes(&mut self.source, size, EXT_LIMIT)?, None, None)?;
                    skip(&mut self.source, pad(size, 512))?;
                    h = block(&mut self.source)?;
                }
                let left = pax.volume_size.ok_or_else(wrong)?;
                if !valid(&h)
                    || !matches!(h[156], 0 | b'0')
                    || local.size.unwrap_or(unsigned(&h[124..136])?) != left
                    || part.is_none()
                        && local.path.as_deref().unwrap_or(field(&h[..100]))
                            != part_name(name, self.media.ordinal)
                {
                    return Err(wrong());
                }
                (name, pax.volume_offset.ok_or_else(wrong)?, left)
            } else if h[156] == b'M' {
                (
                    field(&h[..100]),
                    unsigned(&h[369..381])?,
                    unsigned(&h[124..136])?,
                )
            } else {
                return Err(wrong());
            };
            if let Some(part) = part {
                let actual = if pax.volume_name.is_some() {
                    part.name
                } else {
                    &part.name[..part.name.len().min(100)]
                };
                if name != actual {
                    return Err(wrong());
                }
                let size = part.offset + part.left;
                if left.checked_add(offset) != Some(size) {
                    let name = locale(OsStr::from_bytes(name));
                    return Err(refusal(format!(
                        "{name} is the wrong size ({size} != {left} + {offset})"
                    )));
                }
                if offset != part.offset {
                    return Err(refusal(format!(
                        "This volume is out of sequence ({size} - {} != {offset})",
                        part.left
                    )));
                }
            } else {
                if offset != 0 || config.expected.borrow().is_some() {
                    return Err(refusal(format!(
                        "This volume is out of sequence (0 - 0 != {offset})"
                    )));
                }
                config.expected.replace(Some((name.to_vec(), left)));
            }
        } else {
            replay.extend_from_slice(&h);
            self.replay = io::Cursor::new(replay);
        }
        Ok(())
    }
}

impl Read for Reader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut n = self.replay.read(buf)?;
        if n == 0 {
            n = self.source.read(buf)?;
            if n == 0 {
                if self.media.pos == 0 {
                    return Ok(0);
                }
                if !self.media.pos.is_multiple_of(512) {
                    return Err(bad("short block at volume boundary"));
                }
                self.next()?;
                n = self.replay.read(buf)?;
                if n == 0 {
                    n = self.source.read(buf)?
                }
                if n == 0 {
                    return Err(bad("empty continuation volume"));
                }
            }
        }
        self.media.pos += n as u64;
        Ok(n)
    }
}

pub(crate) fn read(o: &Options, consume: impl FnOnce(&mut dyn Read) -> Result<()>) -> Result<()> {
    let mut media = Media::new(o)?;
    let opened = open(o, &media.name);
    let (mut source, look) = opened.map_err(|err| display::open_error(&media.name, err))?;
    let h = block(&mut source)?;
    if filter::detect(&h, b"").is_some() {
        return Err(usage(COMPRESSED));
    }
    if matches!(h[156], b'g' | b'x') {
        media.format = "posix"
    }
    media.look = look;
    let mut r = Reader {
        media,
        source,
        replay: io::Cursor::new(h.to_vec()),
        read: BTreeSet::new(),
    };
    consume(&mut r)?;
    if o.volume.expected.borrow().is_some() {
        return Err(bad("missing member after multi-volume continuation"));
    }
    r.media.save()
}
