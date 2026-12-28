use super::*;
use bu_sys::Entry;
use std::ops::Range;

/// What an undo step did, which the status line names.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Addition,
    Backspace,
    Delete,
    Cut,
    Zap,
    Paste,
    Break,
    Join,
    Replacement,
    Justification,
    Insertion,
    Indent,
    Unindent,
    Comment,
    Uncomment,
    Filter,
}
impl Kind {
    pub fn name(self) -> &'static str {
        use Kind::*;
        match self {
            Addition => "addition",
            Backspace | Delete => "deletion",
            Cut => "cut",
            Zap => "erasure",
            Paste => "paste",
            Break => "line break",
            Join => "line join",
            Replacement => "replacement",
            Justification => "justification",
            Insertion => "insertion",
            Indent => "indent",
            Unindent => "unindent",
            Comment => "comment",
            Uncomment => "uncomment",
            Filter => "filtering",
        }
    }
}
pub(super) struct Change {
    start: usize,
    before: Vec<u8>,
    after: Vec<u8>,
    /// The cursor before the change, and after it.
    cursor: usize,
    then: usize,
    kind: Kind,
    /// `after` ends with a newline that the text needed at its end.
    ended: bool,
}
/// How a file ends its lines.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Format {
    #[default]
    Unix,
    Dos,
    Mac,
}
/// What of a buffer a save writes, and what it does with the text there.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Part {
    #[default]
    All,
    Selection,
    Append,
    Prepend,
}
/// How a save reached the disk.
pub(super) enum Saved {
    /// A synced file beside the target replaced it.
    Replaced,
    /// A synced copy was made elsewhere, then the file was written in place.
    InPlace,
}
/// An in-place write failed after its copy was complete; the copy is kept.
#[derive(Debug)]
pub(super) struct Kept {
    pub error: io::Error,
    pub copy: PathBuf,
}
impl std::fmt::Display for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}
impl std::error::Error for Kept {}
/// Write `bytes` beside `target` and rename it over the target. An `Ok`
/// without a file means the directory refused the file, or the owner of an
/// existing target could not be restored, and the target is unchanged.
fn rename_into(
    target: &Path,
    bytes: &[u8],
    meta: Option<&fs::Metadata>,
) -> io::Result<Option<fs::File>> {
    use std::os::unix::fs::{fchown, MetadataExt, OpenOptionsExt};
    let refused = |e: &io::Error| meta.is_some() && e.kind() == io::ErrorKind::PermissionDenied;
    let mut name = target.as_os_str().to_owned();
    name.push(format!(".nano-write-{}", std::process::id()));
    let tmp = PathBuf::from(name);
    let mut file = match fs::File::options()
        .write(true)
        .create_new(true)
        .mode(if meta.is_some() { 0o600 } else { 0o666 })
        .open(&tmp)
    {
        Ok(file) => file,
        Err(e) if refused(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut owner_refused = false;
    let result = (|| {
        file.write_all(bytes)?;
        if let Some(m) = meta {
            let current = file.metadata()?;
            if (m.uid(), m.gid()) != (current.uid(), current.gid()) {
                if let Err(e) = fchown(&file, Some(m.uid()), Some(m.gid())) {
                    owner_refused = refused(&e);
                    return Err(e);
                }
            }
            file.set_permissions(m.permissions())?;
        }
        file.sync_all()?;
        if meta.is_some() {
            fs::rename(&tmp, target)
        } else {
            fs::hard_link(&tmp, target)
        }
    })();
    if result.is_err() || meta.is_none() {
        let _ = fs::remove_file(tmp);
    }
    match result {
        Ok(()) => Ok(Some(file)),
        Err(_) if owner_refused => Ok(None),
        Err(e) => Err(e),
    }
}
/// The in-place step of a save: write `bytes` over `out`, cut it to their
/// length, and sync it.
pub(super) fn overwrite(out: &mut fs::File, bytes: &[u8]) -> io::Result<()> {
    out.write_all(bytes)?;
    out.set_len(bytes.len() as u64)?;
    out.sync_all()
}
/// Overwrite `target` in place with `overwrite`, which keeps its owner, mode,
/// and links. The new text is written and synced to a private copy under
/// `copies` first, so the target is overwritten only once the text exists in
/// full elsewhere. The copy is removed only after `overwrite` has written and
/// synced the target. If the target cannot be opened, or `overwrite` fails,
/// the copy is kept and named in `Kept`; if the process dies inside
/// `overwrite`, the copy stays on disk.
pub(super) fn write_in_place(
    target: &Path,
    bytes: &[u8],
    copies: &Path,
    overwrite: impl FnOnce(&mut fs::File, &[u8]) -> io::Result<()>,
) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut made = None;
    for i in 0..1000 {
        let path = copies.join(format!("nano-copy-{}-{i}", std::process::id()));
        match fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => {
                made = Some((path, file));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let (copy, mut file) = made.ok_or(io::ErrorKind::AlreadyExists)?;
    if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&copy);
        return Err(e);
    }
    let mut out = match fs::File::options().write(true).open(target) {
        Ok(out) => out,
        Err(error) => return Err(io::Error::new(error.kind(), Kept { error, copy })),
    };
    match overwrite(&mut out, bytes) {
        Ok(()) => {
            let _ = fs::remove_file(&copy);
            Ok(out)
        }
        Err(error) => Err(io::Error::new(error.kind(), Kept { error, copy })),
    }
}
/// Hold a directory for what is made in it, and say which one it is.
fn directory(path: &Path) -> io::Result<(fs::File, (u64, u64))> {
    let dir = Entry {
        parent: None,
        name: path,
    }
    .pin_directory()?;
    let status = Entry {
        parent: Some(&dir),
        name: Path::new("."),
    }
    .status()?;
    Ok((dir, (status.st_dev, status.st_ino)))
}
/// What has the last part of a path in a directory.
fn entry<'a>(dir: &'a fs::File, path: &'a Path) -> Entry<'a> {
    Entry {
        parent: Some(dir),
        name: Path::new(path.file_name().unwrap_or_default()),
    }
}
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
/// The directory that a file was in when it was opened or saved: its path without symbolic
/// links, its device, and its inode.
pub(super) struct Home {
    path: PathBuf,
    id: (u64, u64),
}
impl Home {
    fn of(file: &Path) -> Option<Self> {
        let path = fs::canonicalize(parent(file)).ok()?;
        let (_, id) = directory(&path).ok()?;
        Some(Self { path, id })
    }
}
#[derive(Default)]
pub(super) struct Buffer {
    pub disk: Option<fs::Metadata>,
    pub home: Option<Home>,
    pub data: Vec<u8>,
    pub pos: usize,
    pub path: PathBuf,
    pub mark: Option<usize>,
    /// The mark was set by a shifted key, and goes with the next other move.
    pub soft: bool,
    pub format: Format,
    pub saved: Option<usize>,
    pub top: view::Spot,
    pub aim: Aim,
    pub undo: Vec<Change>,
    pub redo: Vec<Change>,
    pub anchors: Vec<usize>,
    pub syntax: Option<usize>,
    pub lock: Option<files::Lock>,
    /// The text always ends with a newline, unless it is empty.
    pub ends: bool,
    /// The status when the buffer is first shown, if not the size of the file.
    pub greeting: Option<Vec<u8>>,
}
/// Split off the line endings that files of other systems have: the first
/// one of a file gives its format.
pub(super) fn decode(data: &mut Vec<u8>) -> Format {
    let format = match data.iter().position(|c| matches!(c, 10 | 13)) {
        Some(i) if data[i] == 13 && data.get(i + 1) == Some(&10) => Format::Dos,
        Some(i) if data[i] == 13 => Format::Mac,
        _ => Format::Unix,
    };
    let mut to = 0;
    for i in 0..data.len() {
        let c = data[i];
        let ends = matches!(data.get(i + 1), Some(10) | None);
        if c == 13 && ends && !(format == Format::Mac && i + 1 == data.len()) {
            continue;
        }
        data[to] = if c == 13 && format == Format::Mac {
            10
        } else {
            c
        };
        to += 1;
    }
    data.truncate(to);
    format
}
/// The lines a text has, with one that lacks its newline.
pub(super) fn lines(data: &[u8]) -> usize {
    data.iter().filter(|&&c| c == 10).count() + usize::from(data.last().is_some_and(|&c| c != 10))
}
/// "N lines", and the format the text came from.
pub(super) fn size_note(data: &[u8], format: Format) -> String {
    let n = lines(data);
    format!(
        "{n} line{}{}",
        if n == 1 { "" } else { "s" },
        match format {
            Format::Unix => "",
            Format::Dos => " (converted from DOS format)",
            Format::Mac => " (converted from Mac format)",
        }
    )
}
impl Buffer {
    /// A buffer without a file, and with nothing to save.
    pub fn empty() -> Self {
        Self {
            saved: Some(0),
            ..Self::default()
        }
    }
    pub fn open(path: PathBuf, o: &Config) -> io::Result<Self> {
        let mut b = Self::empty();
        if path.as_os_str() == "-" {
            use std::os::fd::AsFd;
            if bu_sys::isatty(io::stdin().as_fd()) {
                bu_sys::eprintln!("Reading data from keyboard; type ^D or ^D^D to finish.");
            }
            let mut text = Vec::new();
            io::stdin().read_to_end(&mut text)?;
            return Ok(Self::piped(text, o));
        } else if !path.as_os_str().is_empty() {
            files::allowed(&path, o, true)?;
            if o.no_read {
                b.greeting = Some(vec![]);
            } else {
                files::is_device(&path)?;
                match fs::File::open(&path) {
                    Ok(mut f) => {
                        let meta = f.metadata()?;
                        if meta.is_dir() {
                            return Err(files::directory(&path));
                        }
                        b.greeting = files::read_only(&path, &meta).filter(|_| !o.view);
                        b.disk = Some(meta);
                        f.read_to_end(&mut b.data)?;
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        b.greeting = Some(match files::has_directory(&path) {
                            Ok(()) => "New File".into(),
                            Err(e) => files::read_failure(&e),
                        });
                    }
                    Err(e) => {
                        if e.kind() == io::ErrorKind::NotADirectory {
                            files::has_directory(&path)?
                        }
                        return Err(files::reading(&path, &e));
                    }
                }
            }
            b.home = Home::of(&path);
            b.path = path;
        }
        b.take_in(o);
        Ok(b)
    }
    /// A buffer with the text of standard input, which goes on at its end.
    pub fn piped(data: Vec<u8>, o: &Config) -> Self {
        let mut b = Self {
            // No file has this text yet.
            saved: data.is_empty().then_some(0),
            data,
            aim: Aim::Reveal,
            ..Self::default()
        };
        b.take_in(o);
        b.pos = b.data.len();
        b
    }
    fn take_in(&mut self, o: &Config) {
        let b = self;
        if !o.raw {
            b.format = decode(&mut b.data);
        }
        if b.greeting.is_none() {
            b.greeting = Some(format!("Read {}", size_note(&b.data, b.format)).into());
        }
        b.syntax = syntax::choose(o, &b.path, &b.data);
    }
    /// Give the text the newline at its end that it needs without -L.
    pub fn finish(&mut self, o: &Config) {
        self.ends = !o.noeol;
        if self.ends && self.data.last().is_some_and(|&c| c != 10) {
            self.data.push(10)
        }
    }
    pub fn dirty(&self) -> bool {
        self.saved != Some(self.undo.len())
    }
    /// Text as it goes to the file: with its line endings, and one at its end.
    pub fn encoded(&self, text: &[u8], o: &Config) -> Vec<u8> {
        let end: &[u8] = match self.format {
            Format::Dos => b"\r\n",
            Format::Mac => b"\r",
            Format::Unix => b"\n",
        };
        let mut bytes = Vec::with_capacity(text.len());
        for line in text.split_inclusive(|&c| c == 10) {
            let (body, whole) = line
                .strip_suffix(b"\n")
                .map_or((line, false), |b| (b, true));
            bytes.extend(body);
            if whole || !o.noeol {
                bytes.extend(end)
            }
        }
        bytes
    }
    /// Keep the text in a new file beside the buffer's own, or in `temporary` when that is
    /// refused, and say where. A restricted editor writes nowhere but beside a file of its own.
    pub fn recover(&self, o: &Config, temporary: &Path) -> Vec<u8> {
        if o.restricted && self.path.as_os_str().is_empty() {
            return vec![];
        }
        let mut path = self.path.clone();
        if path.as_os_str().is_empty() {
            path.push(format!("nano.{}", std::process::id()))
        }
        let elsewhere = temporary.join(path.file_name().unwrap_or_default());
        let mut said = vec![];
        for (place, beside) in [(path, true), (elsewhere, false)] {
            if o.restricted && !beside {
                break;
            }
            let (path, dir) = if beside {
                self.beside(place)
            } else {
                let dir = directory(parent(&place)).map(|(dir, _)| dir);
                (place, dir)
            };
            let mut name = path.into_os_string();
            name.push(".save");
            let path = PathBuf::from(name);
            match dir.and_then(|dir| self.keep(&dir, &path, o, beside)) {
                Ok(name) => {
                    let name = view::visible(name.as_bytes());
                    said.extend([b"\nBuffer written to ", &name[..], b"\n"].concat());
                    break;
                }
                Err(e) => {
                    let line = view::visible(&editor::save_failure(&path, &e));
                    said.extend([b"\n", &line[..], b"\n"].concat())
                }
            }
        }
        said
    }
    /// The directory of the file, and a path of the file that leads there. Its name can lead to
    /// another directory by now, which can be open to others, and then the text is not for that.
    fn beside(&self, path: PathBuf) -> (PathBuf, io::Result<fs::File>) {
        let Some(home) = &self.home else {
            // There was no such directory, or this text has no file.
            let dir = directory(parent(&path));
            return (path, dir.map(|(dir, _)| dir));
        };
        let first = home.path.join(path.file_name().unwrap_or_default());
        for path in [&path, &first] {
            if let Ok((dir, id)) = directory(parent(path)) {
                if id == home.id {
                    return (path.clone(), Ok(dir));
                }
            }
        }
        (path, Err(io::Error::other("The directory was moved")))
    }
    /// Write the text to a new file with this name, or with a number after it, in the directory
    /// that is held. Only this account can read it. Those who can read the file can read it too
    /// if it is `beside` the file: another directory can be open to everybody, and the file's
    /// own one may be what protects it.
    fn keep(&self, dir: &fs::File, path: &Path, o: &Config, beside: bool) -> io::Result<OsString> {
        use std::os::unix::fs::{fchown, MetadataExt, PermissionsExt};
        // The file as it is now: another account may have shut it. A symbolic link has another
        // number than the file that it leads to.
        let now = entry(dir, &self.path).status().ok();
        let is_old = |now: &bu_sys::Status| {
            let id = self.disk.as_ref().map(|old| (old.dev(), old.ino()));
            beside && self.home.is_some() && id == Some((now.st_dev, now.st_ino))
        };
        let old = now.filter(is_old);
        for i in 0..1000 {
            let mut name = path.as_os_str().to_owned();
            if i > 0 {
                name.push(format!(".{i}"))
            }
            let place = entry(dir, Path::new(&name));
            let mut file = match place.create_new(0o600) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            let written = file
                .write_all(&self.encoded(&self.data, o))
                .and_then(|()| file.sync_all());
            if let Err(e) = written {
                // A part of the text would pass for all of it.
                let _ = place.remove(false);
                return Err(e);
            }
            // The owner, the group, and the mode of the file, as far as this account may.
            if let Some(old) = &old {
                let _ = fchown(&file, Some(old.st_uid), Some(old.st_gid));
                let new = file.metadata()?;
                if (new.uid(), new.gid()) == (old.st_uid, old.st_gid) {
                    let mode = fs::Permissions::from_mode(old.st_mode & 0o7777);
                    let _ = file.set_permissions(mode);
                }
            }
            return Ok(name);
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }
    pub fn changed(&self, path: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let stamp = |m: &fs::Metadata| {
            (
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
            )
        };
        self.path == path
            && self.disk.as_ref().map(stamp) != fs::metadata(path).ok().as_ref().map(stamp)
    }
    pub fn save(&mut self, path: &Path, o: &Config) -> io::Result<Saved> {
        self.save_by(path, o, bu_sys::user_ids().1, &env::temp_dir())
    }
    /// Write a part of the text, or add it to another file. The buffer keeps
    /// its name and its changes.
    pub fn save_part(&self, path: &Path, part: Part, o: &Config) -> io::Result<usize> {
        let old = match part {
            Part::Append | Part::Prepend => match fs::read(path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
                other => other?,
            },
            _ => vec![],
        };
        let text = &self.data[self.region().unwrap_or(0..self.data.len())];
        let mut bytes = self.encoded(text, o);
        if part == Part::Prepend {
            bytes.extend(&old)
        } else {
            bytes.splice(0..0, old);
        }
        store(
            path,
            &bytes,
            o,
            bu_sys::user_ids().1,
            &env::temp_dir(),
            overwrite,
        )?;
        Ok(lines(text))
    }
    /// The marked text, or the cursor's line, or the rest of that line. The
    /// newline goes with a whole line, and alone at the end of one.
    pub fn cut_range(&self, whole: bool) -> Range<usize> {
        self.region().unwrap_or_else(|| {
            let start = if whole { self.start() } else { self.pos };
            let end = self.end();
            if !whole && start < end {
                start..end
            } else {
                start..(end + 1).min(self.data.len())
            }
        })
    }
    /// The marked text.
    pub fn region(&self) -> Option<Range<usize>> {
        self.mark.map(|m| m.min(self.pos)..m.max(self.pos))
    }
    /// Save as the account `euid`, making any in-place copy under `copies`.
    pub(super) fn save_by(
        &mut self,
        path: &Path,
        o: &Config,
        euid: u32,
        copies: &Path,
    ) -> io::Result<Saved> {
        self.save_with(path, o, euid, copies, overwrite)
    }
    /// `save_by`, with `overwrite` doing any in-place write.
    pub(super) fn save_with(
        &mut self,
        path: &Path,
        o: &Config,
        euid: u32,
        copies: &Path,
        overwrite: impl FnOnce(&mut fs::File, &[u8]) -> io::Result<()>,
    ) -> io::Result<Saved> {
        if o.view || o.restricted && !self.path.as_os_str().is_empty() && self.path != path {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if o.restricted && self.path.as_os_str().is_empty() && path.try_exists()? {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let bytes = self.encoded(&self.data, o);
        let (meta, method) = store(path, &bytes, o, euid, copies, overwrite)?;
        self.disk = Some(meta);
        self.home = Home::of(path);
        self.path = path.to_owned();
        self.saved = Some(self.undo.len());
        Ok(method)
    }
    /// Drop a mark that was set by moving with Shift.
    pub fn unshift(&mut self) {
        if std::mem::take(&mut self.soft) {
            self.mark = None
        }
    }
    /// Keep the mark and the anchors on their characters.
    fn shift(&mut self, range: &Range<usize>, added: usize) {
        let moved = |at: usize| {
            if at >= range.end && at > range.start {
                at - range.len() + added
            } else {
                at.min(range.start)
            }
        };
        self.mark = self.mark.map(moved);
        let line = |data: &[u8], at: usize| {
            data[..at]
                .iter()
                .rposition(|&c| c == 10)
                .map_or(0, |i| i + 1)
        };
        for a in &mut self.anchors {
            *a = line(&self.data, moved(*a).min(self.data.len()))
        }
        self.anchors.sort_unstable();
        self.anchors.dedup();
    }
    /// Put `text` in place of a range, and the cursor after it, as one step
    /// to undo. A change that goes on with the last one joins its step.
    pub fn change(&mut self, range: Range<usize>, text: &[u8], kind: Kind, goes_on: bool) {
        if self.saved.is_some_and(|s| s > self.undo.len()) {
            self.saved = None
        }
        let start = range.start;
        let then = start + text.len();
        let before: Vec<u8> = self
            .data
            .splice(range.clone(), text.iter().copied())
            .collect();
        let ended = self.ends && self.data.last().is_some_and(|&c| c != 10);
        if ended {
            self.data.push(10)
        }
        self.shift(&range, text.len());
        self.redo.clear();
        let cursor = std::mem::replace(&mut self.pos, then);
        if goes_on && self.saved != Some(self.undo.len()) {
            if let Some(last) = self.undo.last_mut().filter(|c| c.kind == kind) {
                let end = last.after.len() - usize::from(last.ended);
                if before.is_empty() && start == last.start + end && !ended {
                    last.after.splice(end..end, text.iter().copied());
                    last.then = then;
                    return;
                }
                if text.is_empty() && last.after.is_empty() {
                    if start == last.start {
                        last.before.extend(before);
                        return;
                    }
                    if range.end == last.start {
                        last.before.splice(0..0, before);
                        (last.start, last.then) = (start, then);
                        return;
                    }
                }
            }
        }
        let mut after = text.to_vec();
        if ended {
            after.push(10)
        }
        self.undo.push(Change {
            start,
            before,
            after,
            cursor,
            then,
            kind,
            ended,
        });
    }
    /// Move the cursor, now and when the last change is done again.
    pub fn rest_at(&mut self, pos: usize) {
        self.pos = pos;
        if let Some(c) = self.undo.last_mut() {
            c.then = pos
        }
    }
    pub fn insert(&mut self, text: &[u8]) {
        self.change(self.pos..self.pos, text, Kind::Paste, false);
        self.aim = Aim::Reveal
    }
    /// Undo or redo one step; what it was.
    pub fn undo(&mut self, redo: bool) -> Option<Kind> {
        let c = if redo { &mut self.redo } else { &mut self.undo }.pop()?;
        let (old, new) = if redo {
            (&c.before, &c.after)
        } else {
            (&c.after, &c.before)
        };
        let range = c.start..c.start + old.len();
        self.data.splice(range.clone(), new.iter().copied());
        self.shift(&range, new.len());
        self.pos = match (redo, c.kind) {
            (true, Kind::Replacement) => c.start,
            (true, _) => c.then,
            (false, _) => c.cursor,
        };
        self.mark = None;
        let kind = c.kind;
        if redo { &mut self.undo } else { &mut self.redo }.push(c);
        Some(kind)
    }
    pub fn prev(&self) -> usize {
        self.pos
            - self.data[..self.pos]
                .units()
                .next_back()
                .map_or(0, |u| u.width())
    }
    pub fn next(&self) -> usize {
        self.pos
            + self.data[self.pos..]
                .units()
                .next()
                .map_or(0, |u| u.width())
    }
    pub fn start(&self) -> usize {
        self.data[..self.pos]
            .iter()
            .rposition(|&c| c == 10)
            .map_or(0, |i| i + 1)
    }
    pub fn end(&self) -> usize {
        self.data[self.pos..]
            .iter()
            .position(|&c| c == 10)
            .map_or(self.data.len(), |i| i + self.pos)
    }
    /// Go to a line and column counted from 1, or from the end if negative.
    /// Line 0 is the cursor's own.
    pub fn go(&mut self, line: isize, col: isize) {
        let mut starts = vec![0];
        starts.extend(
            (0..self.data.len())
                .filter(|&i| self.data[i] == 10)
                .map(|i| i + 1),
        );
        let here = starts.partition_point(|&s| s <= self.pos) - 1;
        let row = match line {
            0 => here,
            1.. => (line as usize - 1).min(starts.len() - 1),
            _ => starts.len().saturating_sub(line.unsigned_abs()),
        };
        self.pos = starts[row];
        let line = &self.data[self.pos..self.end()];
        let col = match col {
            0.. => (col as usize).saturating_sub(1),
            _ => (line.units().count() + 1).saturating_sub(col.unsigned_abs()),
        };
        self.pos += line.units().take(col).map(|u| u.width()).sum::<usize>();
        self.aim = Aim::Center;
    }
    /// The next match from a position on, or the last one before it. The empty
    /// line after the last newline is not a part of the text to search.
    pub fn seek(
        &self,
        pattern: &[u8],
        regex: bool,
        case: bool,
        from: usize,
        backward: bool,
    ) -> Result<Option<Range<usize>>, Vec<u8>> {
        if pattern.is_empty() {
            return Ok(None);
        }
        let compiled = if regex {
            Some(syntax::regex(pattern, !case).map_err(|e| {
                [&b"Bad regex \""[..], pattern, format!("\": {e}").as_bytes()].concat()
            })?)
        } else {
            None
        };
        let end = self.data.len();
        let beyond = self.data.last().is_none_or(|&c| c == 10);
        let find = |i: usize| match &compiled {
            Some(r) => r
                .find_at_bytes(&self.data, i)
                .ok()
                .flatten()
                .filter(|r| !(beyond && r.start == end)),
            None => self.data[i..]
                .windows(pattern.len())
                .position(|w| {
                    if case {
                        w == pattern
                    } else {
                        w.eq_ignore_ascii_case(pattern)
                    }
                })
                .map(|n| i + n..i + n + pattern.len()),
        };
        if !backward {
            return Ok(find(from));
        }
        let mut last = None;
        let mut at = 0;
        while let Some(r) = find(at).filter(|r| r.start < from) {
            at = r.start + self.data[r.start..].units().next().map_or(1, |u| u.width());
            last = Some(r);
            if at > self.data.len() {
                break;
            }
        }
        Ok(last)
    }
    fn word(&self, at: usize, o: &Config) -> bool {
        let Some(u) = self.data[at..].units().next() else {
            return false;
        };
        let bytes = &self.data[at..at + u.width()];
        let punctuation = |c: char| !c.is_whitespace() && !c.is_control();
        u.scalar()
            .is_some_and(|c| c.is_alphanumeric() || o.word_bounds && punctuation(c))
            || o.word_chars
                .units()
                .scan(0, |i, w| {
                    *i += w.width();
                    Some(&o.word_chars[*i - w.width()..*i])
                })
                .any(|w| w == bytes)
    }
    /// The start of the next word, or the end of this one.
    pub fn next_word(&self, o: &Config) -> usize {
        let mut at = self.pos;
        let width = |at: usize| self.data[at..].units().next().map_or(0, |u| u.width());
        let skip = |mut at: usize, word: bool| {
            while at < self.data.len() && self.word(at, o) == word {
                at += width(at)
            }
            at
        };
        for word in if o.after_ends {
            [false, true]
        } else {
            [true, false]
        } {
            at = skip(at, word)
        }
        at
    }
    pub fn previous_word(&self, o: &Config) -> usize {
        let mut at = self.pos;
        for word in [false, true] {
            while at > 0 {
                let before = at - self.data[..at].units().next_back().map_or(0, |u| u.width());
                if self.word(before, o) != word {
                    break;
                }
                at = before
            }
        }
        at
    }
}
/// Write a file whole: beside it and renamed, or in place when that would
/// change its owner or part its links. The old text goes to a backup first
/// when there is to be one.
fn store(
    path: &Path,
    bytes: &[u8],
    o: &Config,
    euid: u32,
    copies: &Path,
    overwrite: impl FnOnce(&mut fs::File, &[u8]) -> io::Result<()>,
) -> io::Result<(fs::Metadata, Saved)> {
    use std::os::unix::fs::MetadataExt;
    let existing = path.try_exists()?;
    if existing && o.backup && !o.restricted {
        files::back_up(path, o)?
    }
    let target = if existing {
        fs::canonicalize(path)?
    } else {
        path.to_owned()
    };
    let meta = if existing {
        let meta = fs::metadata(&target)?;
        if meta.is_dir() {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        if !meta.is_file() {
            return Err(io::Error::other("not a regular file"));
        }
        // Replacing a directory entry must still require file write access.
        fs::File::options().write(true).open(&target)?;
        Some(meta)
    } else {
        None
    };
    // A rename would give another account's file to this one, and would
    // split a file with several links, so those files are written in place.
    let rename = meta
        .as_ref()
        .is_none_or(|m| (euid == 0 || m.uid() == euid) && m.nlink() == 1);
    let (file, method) = match rename.then(|| rename_into(&target, bytes, meta.as_ref())) {
        Some(Ok(Some(file))) => (file, Saved::Replaced),
        Some(Err(e)) => return Err(e),
        None | Some(Ok(None)) => (
            write_in_place(&target, bytes, copies, overwrite)?,
            Saved::InPlace,
        ),
    };
    Ok((file.metadata()?, method))
}
