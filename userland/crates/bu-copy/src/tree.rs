use super::*;
use bu_walk::{walk, Disk, Event, FileSystem, Node};
use std::cell::Cell;
use std::cell::RefCell;
use std::os::unix::ffi::OsStrExt;
use target::Target;

pub(super) fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

// bu-walk reports events through a callback. After failure, prevent it from
// descending further (especially into an output reached through -L).
#[derive(Default)]
struct Traversal {
    failed: Cell<bool>,
    stop: Option<fn() -> bool>,
    /// What the event that comes next is about.
    seen: RefCell<Option<Metadata>>,
    /// Open each regular file rather than look at its name first and open that after.
    opens: bool,
    input: Cell<Option<File>>,
    /// How many directories of the source stay open.
    most: usize,
    levels: RefCell<Vec<Level>>,
}
/// A directory of the source.
struct Level {
    /// The names in it are found from here, if it is one of the innermost.
    dir: Option<File>,
    /// Whether each file that the walk has yet to come to is called a regular one.
    regular: std::vec::IntoIter<bool>,
}
impl Traversal {
    fn seen(&self) -> Metadata {
        self.seen.take().expect("an event follows a stat")
    }
    fn stopped(&self) -> bool {
        self.stop.is_some_and(|stop| stop())
    }
    fn over(&self) -> bool {
        self.failed.get() || self.stopped()
    }
    /// The next file of the walk, if its directory calls it a regular file and it is one.
    /// What is known of it is what the open file says, so nothing comes in between.
    fn open_next(&self, path: &Path) -> Option<(File, Metadata)> {
        let mut levels = self.levels.borrow_mut();
        let regular = loop {
            match levels.last_mut()?.regular.next() {
                Some(regular) => break regular,
                None => levels.pop(),
            };
        };
        let dir = levels.last().and_then(|level| level.dir.as_ref());
        if !regular || !self.opens {
            return None;
        }
        let file = backup::place(dir, path).open_read(false, false).ok()?;
        let m = file.metadata().ok().filter(|m| m.is_file())?;
        Some((file, m))
    }
}
impl FileSystem for Traversal {
    fn stat(&self, path: &Path, follow: bool) -> io::Result<Node> {
        let over = self.over();
        let next = self.open_next(path).filter(|_| !over);
        self.input.set(None);
        if over {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let m = match (next, follow) {
            (Some((file, m)), _) => {
                self.input.set(Some(file));
                m
            }
            (None, true) => fs::metadata(path)?,
            (None, false) => fs::symlink_metadata(path)?,
        };
        let node = Node {
            dev: m.dev(),
            ino: m.ino(),
            directory: m.is_dir(),
            symlink: m.is_symlink(),
        };
        self.seen.replace(Some(m));
        Ok(node)
    }
    fn children(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        if self.over() {
            return Ok(Vec::new());
        }
        let dir = whole(path).open_read(true, true)?;
        let mut children = bu_sys::children(&dir)?;
        // As the walk has them.
        children.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        let is_regular = |child: &bu_sys::Child| child.kind == bu_sys::S_IFREG;
        let regular: Vec<bool> = children.iter().map(is_regular).collect();
        if !children.is_empty() {
            let mut levels = self.levels.borrow_mut();
            if let Some(far) = levels.len().checked_sub(self.most) {
                levels[far].dir = None;
            }
            levels.push(Level {
                dir: Some(dir),
                regular: regular.into_iter(),
            });
        }
        let names = children.into_iter().map(|child| path.join(child.name));
        Ok(names.collect())
    }
}

/// A directory of the copy whose contents are on their way.
struct Frame {
    source: Metadata,
    /// The mode for when it is complete, if it is new.
    restore: Option<u32>,
    id: Id,
    dir: Option<Rc<Held>>,
    new: Option<Rc<New>>,
    /// Something else has its name, so nothing more goes into it.
    lost: bool,
}
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

impl Engine {
    /// A tree may have itself as its copy if none of its files would be written.
    fn onto_itself(&self, m: &Metadata) -> bool {
        m.is_dir()
            && (self.options.operation == Operation::HardLink
                || matches!(
                    self.options.overwrite,
                    Overwrite::NoClobber | Overwrite::Refuse
                ))
    }

    // Resolve aliases before creating anything, including a move's staging area.
    // A copy into itself is possible, because it leaves out what it creates.
    pub(super) fn check_destination(
        &self,
        src: &Path,
        m: &Metadata,
        dst: &Path,
        moving: bool,
    ) -> io::Result<()> {
        let old = lookup(dst).map_err(cannot(&self.name(dst), failure::stat))?;
        if old
            .as_ref()
            .is_some_and(|there| self.respells(src, dst, m, there))
        {
            return Ok(());
        }
        if old.as_ref().map(id) == Some(id(m)) && !self.onto_itself(m) {
            return Err(same_file(src, &self.name(dst)));
        }
        if !moving || old.is_some_and(|old| !old.is_dir()) {
            return Ok(());
        }
        let (from, to) = (bu_quote::diagnostic(src), self.shown(dst));
        let last = src.as_os_str().as_encoded_bytes().rsplit(|&b| b == b'/');
        if matches!(last.clone().next(), Some(b"." | b"..")) {
            let busy = io::ErrorKind::ResourceBusy.into();
            return Err(failed(busy, || tr!("cannot move %s to %s", from, to)));
        }
        // A missing parent is an error of the move itself.
        let Ok(above) = fs::canonicalize(parent(dst)) else {
            return Ok(());
        };
        for path in above.ancestors() {
            if id(&fs::metadata(path)?) == id(m) {
                let text = tr!("cannot move %s to a subdirectory of itself, %s", from, to);
                return Err(said(io::ErrorKind::InvalidInput, text));
            }
        }
        Ok(())
    }

    /// Turn to the directory of `frame`, where `out` goes next.
    fn resume(&mut self, frame: &mut Frame, out: &Path) -> io::Result<()> {
        if frame.lost {
            // That was said for the first name in it.
            return Err(said(io::ErrorKind::NotFound, Message::default()));
        }
        if frame.dir.is_none() {
            // The way there is as long as the path, so look at what it is.
            self.dir = None;
            let how = match frame.restore {
                Some(_) => Enter::New,
                None => Enter::Old { follow: true },
            };
            match self.enter(parent(out), how, frame.id) {
                Ok(dir) => frame.dir = Some(dir),
                // Without a handle nothing in it can be reached safely.
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    return Err(cannot(out, failure::stat)(e))
                }
                Err(e) => {
                    frame.lost = true;
                    return Err(self.unreached(parent(out), e));
                }
            }
        }
        self.dir = frame.dir.clone();
        self.new = frame.new.clone();
        self.inside = Some(frame.id);
        Ok(())
    }

    pub(super) fn tree(
        &mut self,
        src: &Path,
        dst: &Path,
        confirm: Option<&mut Prompt<'_>>,
    ) -> io::Result<()> {
        // A private move payload never prompts and must abort on first error.
        let staging = confirm.is_none();
        let mut no_prompt = |_: &Existing<'_>| unreachable!();
        let confirm = confirm.unwrap_or(&mut no_prompt);
        let mut stack: Vec<Frame> = Vec::new();
        // How many directories of the copy stay open, the innermost ones of a tree. The
        // others are opened again for what comes after the directories in them.
        let open = bu_sys::shell::most_open();
        let above = self.dir.clone();
        // What this copy has created. It can lie inside the source.
        let mut created = HashSet::new();
        let mut inside = false;
        let traversal = Traversal {
            stop: self.options.stop,
            // Another kind of copy can need no more than a look.
            opens: self.options.operation == Operation::Copy
                && self.options.follow == Follow::Physical
                && self.options.overwrite == Overwrite::Replace
                && matches!(self.options.backup, Backup::None)
                && !self.options.update,
            most: match self.options.parents {
                // The parents take the other half.
                true => (open / 2).max(1),
                false => open,
            },
            ..Traversal::default()
        };
        let mut failure = None;
        let mut diagnostics = Message::default();
        let options = bu_walk::Options {
            follow: self.options.follow,
            one_file_system: self.options.one_file_system,
            ..Default::default()
        };
        let caught = self.caught.clone();
        let mut out = PathBuf::new();
        let mut visit = |path: &Path, event: io::Result<Event>| -> io::Result<()> {
            // The walk adds names to the end of SRC.
            let bytes = path.as_os_str().as_bytes();
            let rest = bytes.strip_prefix(src.as_os_str().as_bytes());
            let mut rest = rest.ok_or_else(|| invalid("walk left source tree"))?;
            while let [b'/', after @ ..] = rest {
                rest = after;
            }
            out.as_mut_os_string().clear();
            out.push(dst);
            if bytes.len() != src.as_os_str().len() {
                out.push(OsStr::from_bytes(rest));
            }
            let event = event.map_err(|e| {
                let directory = fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
                cannot(path, if directory { failure::access } else { failure::stat })(e)
            })?;
            if let Some(frame) = stack.last_mut().filter(|_| event != Event::Leave) {
                self.resume(frame, &out)?;
            }
            match event {
                Event::Enter => {
                    let m = traversal.seen();
                    if created.contains(&id(&m)) {
                        // Say it once, and leave the directory out.
                        let text = match std::mem::replace(&mut inside, true) {
                            true => Message::default(),
                            false => tr!(
                                "cannot copy a directory, %s, into itself, %s",
                                bu_quote::diagnostic(src),
                                bu_quote::diagnostic(dst)
                            ),
                        };
                        return Err(said(io::ErrorKind::InvalidInput, text));
                    }
                    let mut existing = lookup(&out).map_err(cannot(&out, failure::stat))?;
                    if existing.is_some() {
                        self.check_made(path, &out, false)?;
                    }
                    let mut backup = None;
                    let follow = self.options.keep_directory_symlink
                        && !self.options.remove_destination
                        && matches!(self.options.backup, Backup::None)
                        && existing.as_ref().is_some_and(|old| old.is_symlink());
                    if follow {
                        let there = fs::metadata(&out).map_err(|_| {
                            let refused = io::ErrorKind::AlreadyExists.into();
                            self.cannot_create(path, &out, &m, refused)
                        })?;
                        let own = |old| self.made_links.contains(&id(old));
                        if there.is_dir() && existing.as_ref().is_some_and(own) {
                            return Err(through_own(path, &out));
                        }
                        existing = Some(there);
                    }
                    if let Some(old) = existing.as_ref().filter(|old| !old.is_dir()) {
                        // A backup makes room for a directory.
                        if let Some(saved) = self.backup_name(&out)? {
                            if path == src
                                && !matches!(self.options.backup, Backup::Numbered)
                                && matches!(self.found(&out)?, Some((Kind::Operand, _)))
                            {
                                return Err(just_created(path, &out));
                            }
                            let mut taken = self.check_backup(path, &out, &m, old, &saved, true)?;
                            // The backup of last time does not come back, so
                            // find an unreadable source now.
                            fs::read_dir(path).map_err(cannot(path, failure::access))?;
                            let question = Existing {
                                name: &out,
                                status: old,
                                protected: false,
                            };
                            if self.options.overwrite == Overwrite::Interactive
                                && !confirm(&question)?
                            {
                                // Leave the directory out, as a rejected one.
                                traversal.failed.set(true);
                                return Ok(());
                            }
                            let mut saved = saved;
                            loop {
                                match self.set_aside(&out, &saved, taken) {
                                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                                        saved = self.backup_name(&out)?.unwrap_or(saved);
                                        taken = false;
                                    }
                                    moved => break moved.map_err(cannot(&out, failure::back_up))?,
                                }
                            }
                            self.made.set(None);
                            existing = None;
                            backup = Some(saved);
                        }
                    }
                    let before = existing.is_some();
                    let (restore, id, dir, new) = match existing {
                        Some(existing) if id(&existing) == id(&m) && !self.onto_itself(&m) => {
                            return Err(same_file(path, &out))
                        }
                        Some(existing) if existing.is_dir() => {
                            let id = id(&existing);
                            self.narrow(path, &out, &m, id)?;
                            let follow = follow || path == src;
                            let dir = match self.enter(&out, Enter::Old { follow }, id) {
                                // The names that go into it will say so.
                                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => None,
                                dir => Some(dir.map_err(|e| self.unreached(&out, e))?),
                            };
                            (None, id, dir, None)
                        }
                        Some(_) => return Err(directory_conflict(path, &out, true)),
                        None => {
                            let made = match self.create_directory(path, &out, &m) {
                                Ok(made) => made,
                                Err(e) => {
                                    if let Some(saved) = &backup {
                                        self.give_back(saved, &out)?;
                                    }
                                    return Err(self.cannot_create(path, &out, &m, e));
                                }
                            };
                            created.insert(made.id);
                            (Some(made.mode), made.id, Some(made.dir), Some(made.new))
                        }
                    };
                    if out.file_name().is_some() {
                        self.note(&out, Kind::Copy, before)?;
                    }
                    if let Some(far) = stack.len().checked_sub(open) {
                        stack[far].dir = None;
                    }
                    stack.push(Frame {
                        source: m,
                        restore,
                        id,
                        dir,
                        new,
                        lost: false,
                    });
                    if let Some(report) = self.options.report.filter(|_| restore.is_some()) {
                        let action = match self.stage {
                            Some(_) => Action::CrossDirectory,
                            None => Action::Copy,
                        };
                        report(path, &self.name(&out), None, action);
                    }
                }
                Event::Leave => {
                    let left = stack.pop().expect("unpaired walk event");
                    if !self.options.meets {
                        self.names.borrow_mut().leave(left.id);
                    }
                    if left.lost {
                        return Ok(());
                    }
                    let dir = left.dir.filter(|_| left.restore.is_some());
                    self.leave(path, &out, &left.source, left.restore, left.id, dir)?;
                }
                Event::Leaf(_) => {
                    let m = traversal.seen();
                    self.input.replace(traversal.input.take().map(Rc::new));
                    let done = self.replace(path, &out, &m, confirm, false, None);
                    // It can have failed before it came to the contents, and the next file has
                    // others.
                    self.input.take();
                    done?;
                }
                Event::Boundary => {
                    if lookup(&out)?.is_none() {
                        let m = traversal.seen();
                        let made = self.create_directory(path, &out, &m);
                        let made = made.map_err(|e| self.cannot_create(path, &out, &m, e))?;
                        self.note(&out, Kind::Copy, false)?;
                        self.leave(path, &out, &m, Some(made.mode), made.id, Some(made.dir))?;
                    }
                }
                _ => return Err(said(io::ErrorKind::InvalidInput, tr!("cannot copy cyclic symbolic link %s", self.shown(path)))),
            }
            Ok(())
        };
        walk(&traversal, src, options, |path, event| {
            if traversal.failed.get() {
                // A rejected Enter gets no children and one matching Leave.
                // No stack frame was pushed for it.
                if !staging && matches!(event, Ok(Event::Leave)) {
                    traversal.failed.set(false);
                }
                return;
            }
            let entering = matches!(event, Ok(Event::Enter));
            if let Some(Err(e)) = caught.as_ref().map(|caught| caught.check()) {
                traversal.failed.set(true);
                failure.get_or_insert(e.kind());
                return;
            }
            if !matches!(event, Ok(Event::Leave)) && traversal.stopped() {
                // Only the directories that are open get what they still need.
                traversal.failed.set(entering);
                return;
            }
            if let Err(e) = visit(path, event) {
                traversal.failed.set(staging || entering);
                let e = failed(e, || bu_quote::diagnostic(path).into());
                if let Some(text) = message(&e).filter(|text| !text.is_empty()) {
                    diagnostics.next_line();
                    diagnostics += text;
                }
                failure.get_or_insert(e.kind());
            }
        });
        self.dir = above;
        self.new = None;
        self.inside = None;
        match failure {
            Some(kind) => Err(said(kind, diagnostics)),
            None => Ok(()),
        }
    }

    // `vacant` is whether a file that has come to `dst` meanwhile stays, which is an error.
    // A true result commits the destination and leaves source removal to the
    // caller. Never roll back a committed copy if source removal partly fails.
    // `caught` is there when the caller has to clean up too before a signal ends the program.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn move_file(
        &mut self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        cross: bool,
        first: Option<&Path>,
        vacant: bool,
        caught: Option<Rc<caught::Caught>>,
    ) -> io::Result<bool> {
        let rename = if vacant { rename_new } else { rename };
        if !cross {
            match rename(src, dst) {
                Ok(()) => return Ok(false),
                Err(e)
                    if e.kind() == io::ErrorKind::CrossesDevices && !self.options.rename_only => {}
                Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {
                    return Err(cannot(&self.name(dst), |name| tr!("cannot overwrite %s", name))(e))
                }
                Err(e) => return Err(self.cannot_create(src, dst, m, e)),
            }
        }
        // Find it before a copy that can take long, and not at the rename.
        if m.is_dir() && fs::read_dir(dst).is_ok_and(|mut names| names.next().is_some()) {
            let (from, to) = (bu_quote::diagnostic(src), self.shown(dst));
            let e = io::Error::from(io::ErrorKind::DirectoryNotEmpty);
            return Err(failed(e, || {
                tr!("inter-device move failed: %s to %s; unable to remove target", from, to)
            }));
        }
        let caught = match caught {
            Some(caught) => caught,
            None => self.catch()?,
        };
        // One that was killed outright can have left a name with the same number.
        let mut names = (0..).map(|n| match n {
            0 => format!(".bu-copy-{}", std::process::id()),
            n => format!(".bu-copy-{}-{n}", std::process::id()),
        });
        let stage = loop {
            let stage = parent(dst).join(names.next().unwrap_or_default());
            match self.private(&stage) {
                Ok(()) => break stage,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(self.cannot_create(src, dst, m, e)),
            }
        };
        let links = std::mem::take(&mut self.links);
        let moved = |e| self.cannot_create(src, dst, m, e);
        let payload = stage.join("payload");
        let mut copier = Self::new(Options {
            preserve: Preserve::ALL,
            warn: self.options.warn,
            report: self.options.report.filter(|_| m.is_dir()),
            // The report of --debug says that the kernel does not copy the data.
            apart: self.options.debug,
            ..Options::recursive()
        });
        copier.stage = Some((payload.clone(), self.name(dst).into_owned()));
        copier.links = links;
        copier.buffer.swap(&self.buffer);
        copier.caught = Some(caught.clone());
        let copied = if m.is_dir() {
            copier.tree(src, &payload, None)
        } else {
            copier.leaf(src, &payload, m, None, first, None)
        };
        let published = copied.and_then(|()| caught.check()).and_then(|()| {
            rename(&payload, dst).map_err(|e| {
                // What was said of each file in a directory is no longer so.
                let told = copier.options.report.and(self.options.warn);
                if let Some(warn) = told.filter(|_| e.kind() == io::ErrorKind::AlreadyExists) {
                    let to = self.shown(dst);
                    warn(&tr!(
                        "another program made %s during the move, so the copy reported here is removed",
                        to
                    ))
                }
                moved(e)
            })
        });
        self.links = copier.links;
        self.buffer = copier.buffer;
        // Rebase the names recorded during traversal only after publication.
        // A later operand may be another name for a file in this tree.
        for id in copier.staged {
            if published.is_err() {
                self.links.remove(&id);
            } else if let Some((path, _)) = self.links.get_mut(&id) {
                if let Ok(relative) = path.strip_prefix(&payload) {
                    *path = dst.join(relative);
                }
            }
        }
        if let Err(e) = published {
            // Completed subtrees may already have their source's read-only
            // mode. Open them for cleanup in preorder, without following links.
            walk(&Disk, &stage, Default::default(), |path, event| {
                if matches!(event, Ok(Event::Enter)) {
                    let _ = Target::directory(self.at(path), path).and_then(|to| to.chmod(0o700));
                }
            });
            fs::remove_dir_all(&stage)?;
            return Err(e);
        }
        fs::remove_dir(&stage)?;
        self.rest(caught, m);
        Ok(true)
    }

    pub(super) fn catch(&self) -> io::Result<Rc<caught::Caught>> {
        match self.idle.take() {
            Some(caught) => Ok(caught),
            None => Ok(Rc::new(caught::Caught::new()?)),
        }
    }
    /// Leave the signals to the next move: to ask for them takes longer than a small file. One that
    /// has come ends the program now. So does one during what can take long after this, which is to
    /// remove a directory or to write a report.
    pub(super) fn rest(&self, caught: Rc<caught::Caught>, m: &Metadata) {
        if !m.is_dir() && self.options.report.is_none() && caught.check().is_ok() {
            self.idle.set(Some(caught))
        }
    }
}

/// The walk opens a file whose copy fails before it comes to the contents. The next operand is
/// another file.
#[test]
fn a_file_that_fails_leaves_nothing_to_the_next() {
    let dir = std::env::temp_dir().join(format!("bu-copy-next-{}", std::process::id()));
    fs::create_dir_all(dir.join("out/src/x")).unwrap();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(dir.join("src/x"), "first").unwrap();
    fs::write(dir.join("next"), "second").unwrap();
    let mut engine = Engine::new(Options::recursive());
    let mut copy = |name: &str| {
        let out = dir.join("out").join(name);
        engine.run(&dir.join(name), &out, |_| Ok(true)).is_ok()
    };
    let results = [copy("src"), copy("next")];
    let found = fs::read_to_string(dir.join("out/next"));
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(results, [false, true]);
    assert_eq!(found.unwrap(), "second");
}

/// Another program took the place of a directory before it was made. The backup is then the
/// only copy of what was there, and the next source leaves it alone.
#[test]
fn a_backup_that_does_not_go_back_is_kept() {
    let dir = std::env::temp_dir().join(format!("bu-copy-kept-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let [next, out, saved] = ["next", "x", "x~"].map(|name| dir.join(name));
    for (path, text) in [(&next, "second"), (&out, "theirs"), (&saved, "old")] {
        fs::write(path, text).unwrap();
    }
    let mut engine = Engine::new(Options {
        backup: Backup::Simple("~".into()),
        ..Options::recursive()
    });
    engine.give_back(&saved, &out).unwrap();
    let result = engine.run(&next, &out, |_| Ok(true));
    let found = [&out, &saved].map(|path| fs::read_to_string(path).unwrap());
    fs::remove_dir_all(&dir).unwrap();
    assert!(result.is_err());
    assert_eq!(found, ["theirs", "old"]);
}
