//! The volumes that a session opens and closes, and where its requests come from.
use super::super::super::check::{check, Editor, Event, Mode, Request};
use super::super::super::dump::Choice;
use super::super::super::sign;
use super::look::known_features;
use super::*;
use std::io::IsTerminal;

/// Which volume to open, and how.
#[derive(Clone, Default)]
pub(super) struct Opening {
    pub path: OsString,
    /// The device that the blocks come from which an image of the metadata has not.
    data: Option<OsString>,
    /// This is such an image, as e2image writes it.
    image: bool,
    choice: Choice,
    pub write: bool,
    /// Leave out the bitmaps, which nothing can be changed without.
    pub bare: bool,
    unchecked: bool,
    /// Take features that are not known.
    any: bool,
    log: Option<OsString>,
}
/// A volume that is open.
struct Opened {
    file: File,
    disk: Disk,
    /// Other hosts were told to leave it alone.
    held: bool,
    writable: bool,
}
/// What a request leaves for the session as a whole.
#[derive(Default)]
pub(super) enum Step {
    #[default]
    Next,
    Quit,
    Open(Opening),
    Close,
    /// Write what is in the journal to its places, and go on with the volume.
    Replay,
}

impl Opening {
    /// Take one option of the program, or of a request that opens a volume.
    fn set(&mut self, name: char, text: &[u8]) -> Result<()> {
        let value = || Some(OsStr::from_bytes(text).to_os_string());
        let number = |what: &str| {
            natural(text)
                .map(|n| Some(n as usize).filter(|&n| n != 0))
                .ok_or_else(|| Error::other(format!("Bad {what} - {}", show(text))))
        };
        match name {
            's' => self.choice.superblock = number("superblock block number")?,
            'b' => self.choice.size = number("block size")?,
            'd' => self.data = value(),
            'z' => self.log = value(),
            'c' => self.bare = true,
            'i' => self.image = true,
            'w' => self.write = true,
            'n' => self.unchecked = true,
            'f' => self.any = true,
            // Nothing is read here past what the system keeps, and who writes has the device alone.
            _ => {}
        }
        Ok(())
    }
    /// What the program was asked to open.
    pub(super) fn of(p: &Parsed<'_>) -> Result<Option<Self>> {
        let mut how = Self::default();
        for option in &p.options {
            let name = option.name.chars().next().unwrap_or_default();
            if !matches!(name, 'f' | 'R') {
                let text = option.value.map(OsStrExt::as_bytes).unwrap_or_default();
                how.set(name, text)
                    .map_err(|e| reported(format!("debugfs: {e}\n").into_bytes(), 1))?;
            }
        }
        Ok(p.operands.first().map(|path| Self {
            path: path.to_os_string(),
            ..how
        }))
    }
    fn how(&self) -> How {
        How {
            unchecked: self.unchecked,
            any: self.any,
            ..How::default()
        }
    }
    /// What went wrong when it was opened, as bytes, since the name can be of any.
    fn wrong(&self, text: &str) -> Error {
        let mut line = self.path.as_bytes().to_vec();
        line.extend_from_slice(text.as_bytes());
        reported(line, 1)
    }
    /// Read the volume. One whose superblock has a wrong checksum is read without checksums, and
    /// otherwise every bitmap has to be sound, unless they are left out.
    fn read(&self, f: &mut File, out: &mut impl Write) -> Result<Disk> {
        let mut how = self.how();
        let read = |f: &mut File, how| {
            if self.image {
                Disk::saved(f, how)
            } else {
                self.choice.open(f, how)
            }
        };
        let mut opened = read(f, how);
        if opened.as_ref().is_err_and(|e| Fault::of(e) == Some(SUM)) {
            writeln!(out, "Checksum errors in superblock!  Retrying...")?;
            how.unchecked = true;
            opened = read(f, how);
        }
        let mut disk = opened
            .and_then(|disk| disk.complete(f).map(|_| disk))
            .map_err(|e| open_failure("debugfs", (&self.path, Some(f)), e, out))?;
        if let Some(saved) = &mut disk.saved {
            if self.choice.size.is_some_and(|size| size != disk.size) {
                return Err(open_failure(
                    "debugfs",
                    (&self.path, None),
                    UNEXPECTED.into(),
                    out,
                ));
            }
            if let Some(path) = &self.data {
                let data =
                    File::open(path).map_err(|e| open_failure("debugfs", (path, None), e, out))?;
                saved.data = Some(data.into());
            }
        }
        if self.bare {
            return Ok(disk);
        }
        for g in 0..disk.count {
            let group = disk.group(f, g)?;
            // A volume that init_filesys made has no bitmaps yet.
            if group.block_map | group.inode_map | group.table == 0 {
                continue;
            }
            if let Err(e) = disk
                .block_map(f, g, &group)
                .and_then(|_| disk.inode_map(f, g, &group))
            {
                let text = format!(": {} while reading allocation bitmaps\n", reason(&e));
                return Err(self.wrong(&text));
            }
        }
        Ok(disk)
    }
    fn open(&self, out: &mut impl Write) -> Result<Opened> {
        if self.choice.superblock.is_some() && self.choice.size.is_none() {
            return Err(self
                .wrong(": if you specify the superblock, you must also specify the block size\n"));
        }
        if self.data.is_some() && !self.image {
            return Err(self.wrong(": The -d option is only valid when reading an e2image file\n"));
        }
        let writable = self.write && !self.bare;
        let opened = if writable {
            bu_probe::image(Path::new(&self.path), true).and_then(crate::writable)
        } else {
            File::open(&self.path)
        };
        let mut file = opened.map_err(|e| open_failure("debugfs", (&self.path, None), e, out))?;
        let mut disk = self.read(&mut file, out)?;
        let held = writable
            && !self.image
            && sign::take(&mut file, &disk, &self.path)
                .map_err(|e| open_failure("debugfs", (&self.path, None), e, out))?;
        if held {
            // Another host can have changed it until now.
            disk = match self.read(&mut file, out) {
                Ok(disk) => disk,
                Err(e) => return sign::release(&mut file, &self.path).and(Err(e)),
            };
        }
        Ok(Opened {
            file,
            disk,
            held,
            writable,
        })
    }
}
/// Print a failure that is no reason to end the session. Standard output that is closed is one.
fn tell(e: Error) -> Result<()> {
    let inner = e.get_ref();
    if inner.is_some_and(|e| e.is::<Closed>()) {
        return Err(e);
    }
    let mut err = bu_sys::messages();
    match inner.and_then(|e| e.downcast_ref::<Reported>()) {
        Some(known) => err.write_all(&known.text),
        None => writeln!(err, "debugfs: {}", reason(&e)),
    }
}

/// Run a session, and return the exit status: the number of requests in a script or an
/// argument that do not exist here.
pub(in crate::admin::repair) fn run(p: &Parsed<'_>, out: &mut impl Write) -> Result<u8> {
    let mut wanted = Opening::of(p)?;
    let stdin: Box<dyn Read> = Box::new(io::stdin());
    let mut session = Session::new(Box::new(io::BufReader::new(stdin)));
    match (value(p, "R"), value(p, "f")) {
        (Some(line), _) => {
            session.lines = Lines::One(line.as_bytes().to_vec());
        }
        (_, Some(script)) if script == "-" => session.lines = Lines::Echoed,
        (_, Some(script)) => {
            let file = File::open(script).map_err(|e| {
                let mut text = script.as_bytes().to_vec();
                text.extend_from_slice(format!(": {}\n", bu_diag::file_error(&e)).as_bytes());
                reported(text, 1)
            })?;
            session.lines = Lines::Script(io::BufReader::new(file));
        }
        _ => {}
    }
    let mut failed = false;
    loop {
        let opened = match wanted.take() {
            Some(how) => match how.open(out) {
                Ok(opened) => Some((how, opened)),
                Err(e) => {
                    out.flush()?;
                    tell(e)?;
                    None
                }
            },
            None => None,
        };
        let step = match opened {
            None => {
                session.work(None, out)?;
                std::mem::take(&mut session.step)
            }
            Some((how, opened)) => {
                let done = session.visit(&how, opened, out);
                let step = std::mem::take(&mut session.step);
                session.leave();
                match done {
                    Err(e) if matches!(step, Step::Quit) => return Err(e),
                    Err(e) => {
                        out.flush()?;
                        tell(e)?;
                        failed = true;
                    }
                    Ok(()) if matches!(step, Step::Replay) => wanted = Some(how),
                    Ok(()) => {}
                }
                step
            }
        };
        match step {
            Step::Quit => break,
            Step::Open(how) => wanted = Some(how),
            _ => {}
        }
    }
    Ok(match (session.lines, failed) {
        (_, true) => 1,
        (Lines::Asked, _) => 0,
        _ => u8::try_from(session.unknown).unwrap_or(u8::MAX),
    })
}
/// Where the requests of a session come from.
pub(super) enum Lines {
    /// Standard input, with a word that asks for each one.
    Asked,
    /// The same, with each line written out.
    Echoed,
    Script(io::BufReader<File>),
    One(Vec<u8>),
    Ended,
}

impl Session {
    pub(super) fn new(answers: Box<dyn BufRead>) -> Self {
        Self {
            here: Here { root: 2, dir: 2 },
            path: OsString::new(),
            open: false,
            writable: false,
            asked_write: false,
            bitmaps: false,
            unknown: 0,
            lines: Lines::Asked,
            answers,
            step: Step::Next,
            journal: None,
            journal_at: None,
        }
    }
    fn leave(&mut self) {
        self.here = Here { root: 2, dir: 2 };
        (self.open, self.writable, self.bitmaps) = (false, false, false);
        self.path.clear();
        self.journal = None;
    }
    /// Work on a volume until a request closes it, and write what was changed.
    fn visit(&mut self, how: &Opening, opened: Opened, out: &mut impl Write) -> Result<()> {
        let Opened {
            mut file,
            disk,
            held,
            writable,
        } = opened;
        self.path = how.path.clone();
        (self.open, self.asked_write) = (true, how.write);
        (self.writable, self.bitmaps) = (writable, !how.bare);
        let mut done = self.edit_volume(how, (&mut file, disk), out);
        if held {
            let released = sign::release(&mut file, &how.path);
            done = done.and(released);
        }
        done
    }
    fn edit_volume(
        &mut self,
        how: &Opening,
        (f, disk): (&mut File, Disk),
        out: &mut impl Write,
    ) -> Result<()> {
        let mut log = None;
        if let Some(path) = how.log.as_ref().filter(|_| self.writable) {
            log = Some(Undo::begin("debugfs", path, &how.path, out)?);
        }
        let mut done = self.changes((f, disk), log.as_mut(), out);
        if done.is_ok() && matches!(self.step, Step::Replay) {
            let request = Request {
                replay: true,
                log: log.as_mut(),
                name: how.path.clone(),
                journal: self.journal_at.take(),
                ..Request::new(Mode::Yes, now()?)
            };
            let mut told = String::new();
            let checked = check(f, request, |_, event| {
                if let Event::Told(text) = event {
                    told = text.into();
                }
                Ok(true)
            });
            done = checked.and_then(|report| match report.halted {
                Some(_) => {
                    let text = format!("journal_run: {told} while recovering journal\n");
                    Err(reported(text.into_bytes(), 1))
                }
                None => Ok(()),
            });
        }
        let kept = log.map_or(Ok(()), |log| log.finish(f));
        done.and(kept)
    }
    /// Carry out requests, and write what they changed.
    fn changes(
        &mut self,
        (f, disk): (&mut File, Disk),
        log: Option<&mut Undo>,
        out: &mut impl Write,
    ) -> Result<()> {
        let mut ed = Editor::new(f, disk, self.writable, log)?;
        self.work(Some(&mut ed), out)?;
        if self.writable {
            ed.finish()?;
        }
        Ok(())
    }
    /// The next request, if there is one more.
    fn next_line(&mut self, out: &mut impl Write) -> Result<Option<Vec<u8>>> {
        let mut line = Vec::new();
        loop {
            let read = match &mut self.lines {
                Lines::Ended => return Ok(None),
                Lines::One(line) => {
                    let line = std::mem::take(line);
                    self.lines = Lines::Ended;
                    return Ok(Some(line));
                }
                Lines::Asked => {
                    write!(out, "debugfs:  ")?;
                    out.flush()?;
                    let n = self.answers.read_until(b'\n', &mut line)?;
                    if n > 0 && !io::stdin().is_terminal() {
                        // A terminal shows what is typed.
                        out.write_all(&line)?;
                        if !line.ends_with(b"\n") {
                            writeln!(out)?;
                        }
                    }
                    return Ok((n > 0).then_some(line));
                }
                Lines::Echoed => self.answers.read_until(b'\n', &mut line)?,
                Lines::Script(script) => script.read_until(b'\n', &mut line)?,
            };
            if read == 0 {
                return Ok(None);
            }
            let comment = line.starts_with(b"#");
            if !comment {
                write!(out, "debugfs: ")?;
            }
            out.write_all(&line)?;
            if !line.ends_with(b"\n") {
                writeln!(out)?;
            }
            if !comment {
                return Ok(Some(line));
            }
            line.clear();
        }
    }
    /// Carry out requests until one of them is for the session as a whole.
    fn work(&mut self, mut ed: Option<&mut Editor>, out: &mut impl Write) -> Result<()> {
        loop {
            let Some(line) = self
                .next_line(out)
                .inspect_err(|_| self.step = Step::Quit)?
            else {
                self.step = Step::Quit;
                return Ok(());
            };
            let done = self.line(ed.as_deref_mut(), &line, out);
            // Who reads what this writes is gone.
            done.inspect_err(|_| self.step = Step::Quit)?;
            match self.step {
                Step::Next => {}
                // A script goes on to its end, as the original's does.
                Step::Quit if !matches!(self.lines, Lines::Asked) => self.step = Step::Next,
                _ => return Ok(()),
            }
        }
    }
    /// Carry out a request that needs no open volume, if it is one of these.
    pub(super) fn alone(
        &mut self,
        (name, cmd): (&str, &str),
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<bool> {
        let still = |path: &OsStr| {
            let path = show(path.as_bytes());
            refuse(format!(
                "Filesystem {path} is still open.  Close it first.\n"
            ))
        };
        match name {
            "quit" => self.step = Step::Quit,
            "list_requests" => {
                for (names, form, text) in REQUESTS {
                    writeln!(out, "{form}\n    {text} ({names}).")?;
                }
            }
            "show_debugfs_params" => {
                if self.open {
                    let mode = if self.asked_write { "write" } else { "only" };
                    writeln!(out, "Open mode: read-{mode}")?;
                }
                write!(out, "Filesystem in use: ")?;
                out.write_all(if self.open {
                    self.path.as_bytes()
                } else {
                    b"--none--"
                })?;
                writeln!(out)?;
            }
            "open_filesys" => {
                let (set, values, operands) = letters(cmd, "cifeDw", "sbdz", rest, false)?;
                let &[path] = operands.as_slice() else {
                    return Err(usage());
                };
                if self.open {
                    return still(&self.path);
                }
                let mut how = Opening {
                    path: OsStr::from_bytes(path).to_os_string(),
                    ..Opening::default()
                };
                set.chars().try_for_each(|c| how.set(c, b""))?;
                values.iter().try_for_each(|(c, text)| how.set(*c, text))?;
                self.step = Step::Open(how);
            }
            "close_filesys" => {
                let (_, _, operands) = letters(cmd, "a", "", rest, false)?;
                if !operands.is_empty() {
                    return Err(usage());
                }
                if !self.open {
                    return refuse("Filesystem not open");
                }
                self.step = Step::Close;
            }
            "init_filesys" => {
                let &[path, blocks] = rest else {
                    return Err(usage());
                };
                if self.open {
                    return still(&self.path);
                }
                let Some(blocks) = natural(blocks).filter(|&n| n < 1 << 32) else {
                    return refuse(format!("Bad blocks count - {}", show(blocks)));
                };
                let path = OsStr::from_bytes(path);
                begin(path, blocks as usize).map_err(|e| {
                    let mut text = path.as_bytes().to_vec();
                    let why = format!(": {} while initializing filesystem\n", reason(&e));
                    text.extend_from_slice(why.as_bytes());
                    reported(text, 1)
                })?;
                self.step = Step::Open(Opening {
                    path: path.to_os_string(),
                    write: true,
                    ..Opening::default()
                });
            }
            "lcd" => {
                let &[path] = rest else {
                    return Err(usage());
                };
                env::set_current_dir(OsStr::from_bytes(path)).map_err(|e| {
                    during(
                        &e,
                        &format!("trying to change native directory to {}", show(path)),
                    )
                })?;
            }
            "set_current_time" => {
                let &[text] = rest else {
                    return Err(usage());
                };
                let time = change::time("", text)
                    .ok()
                    .and_then(|t| usize::try_from(t).ok())
                    .ok_or_else(|| {
                        let text = show(text);
                        Error::other(format!("Couldn't parse argument as a time: {text}\n"))
                    })?;
                let shown = super::super::super::header::date(&zone(), time)?;
                super::super::super::set_now(time);
                writeln!(out, "Setting current time to {shown}\n")?;
            }
            "supported_features" => known_features(rest, out)?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}
/// Write the superblock and the descriptors of a volume that has nothing else: no bitmaps, no
/// inodes, and no features. The figures are the least that a volume of revision 0 has.
fn begin(path: &OsStr, blocks: usize) -> Result<()> {
    const SIZE: usize = 1024;
    let mut f = bu_probe::image(Path::new(path), true).and_then(crate::writable)?;
    let count = blocks.saturating_sub(1).div_ceil(8 * SIZE);
    if count == 0 {
        return Err(CORRUPT.into());
    }
    let ipg = (blocks / 4)
        .div_ceil(count)
        .next_multiple_of(8)
        .clamp(16, 8 * SIZE);
    let table = ipg * 128 / SIZE;
    let list = (32 * count).div_ceil(SIZE);
    let time = now()?;
    let mut sb = vec![0; SIZE];
    let mut table_of = vec![0; list * SIZE];
    let mut free = 0;
    for (g, d) in table_of.chunks_exact_mut(32).take(count).enumerate() {
        let len = (blocks - 1 - 8 * SIZE * g).min(8 * SIZE);
        let left = len.saturating_sub(1 + list + 2 + table);
        put(d, 12, left);
        put(d, 14, ipg);
        free += left;
    }
    for (at, value) in [
        (0, ipg * count),
        (4, blocks),
        (12, free),
        (16, ipg * count),
        (20, 1),
        (32, 8 * SIZE),
        (36, 8 * SIZE),
        (40, ipg),
        (64, time),
        (0x108, time),
        (0x160, 2),
    ] {
        put32(&mut sb, at, value);
    }
    put(&mut sb, 56, 0xef53);
    put(&mut sb, 58, 1);
    put(&mut sb, 60, 1);
    write(&mut f, 1024, &sb)?;
    write(&mut f, 2048, &table_of)?;
    settle(&mut f)
}
