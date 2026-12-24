use super::*;
use bu_walk::{walk, Disk, Event, FileSystem, Node};
use std::cell::Cell;
use target::Target;

pub(super) fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

// Resolve aliases before creating anything, including a move's staging area.
// A copy into itself is possible, because it leaves out what it creates.
pub(super) fn check_destination(
    src: &Path,
    m: &Metadata,
    dst: &Path,
    moving: bool,
) -> io::Result<()> {
    let old = lookup(dst).map_err(cannot("stat", dst))?;
    if old.as_ref().map(id) == Some(id(m)) {
        return Err(same_file(src, dst));
    }
    if !moving || old.is_some_and(|old| !old.is_dir()) {
        return Ok(());
    }
    let (from, to) = (bu_quote::diagnostic(src), bu_quote::diagnostic(dst));
    let last = src.as_os_str().as_encoded_bytes().rsplit(|&b| b == b'/');
    if matches!(last.clone().next(), Some(b"." | b"..")) {
        let text = format!("cannot move {from} to {to}: Device or resource busy");
        return Err(said(io::ErrorKind::ResourceBusy, text));
    }
    // A missing parent is an error of the move itself.
    let Ok(above) = fs::canonicalize(parent(dst)) else {
        return Ok(());
    };
    for path in above.ancestors() {
        if id(&fs::metadata(path)?) == id(m) {
            let text = format!("cannot move {from} to a subdirectory of itself, {to}");
            return Err(said(io::ErrorKind::InvalidInput, text));
        }
    }
    Ok(())
}

// bu-walk reports events through a callback. After failure, prevent it from
// descending further (especially into an output reached through -L).
#[derive(Default)]
struct Traversal {
    failed: Cell<bool>,
}
impl FileSystem for Traversal {
    fn stat(&self, path: &Path, follow: bool) -> io::Result<Node> {
        if self.failed.get() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Disk.stat(path, follow)
    }
    fn children(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        if self.failed.get() {
            return Ok(Vec::new());
        }
        Disk.children(path)
    }
}

impl Engine {
    pub(super) fn tree(
        &mut self,
        src: &Path,
        dst: &Path,
        confirm: Option<&mut Prompt<'_>>,
    ) -> io::Result<()> {
        // A private move payload never prompts and must abort on first error.
        let staging = confirm.is_none();
        let mut no_prompt = |_: &Path| unreachable!();
        let confirm = confirm.unwrap_or(&mut no_prompt);
        let mut stack = Vec::new();
        // What this copy has created. It can lie inside the source.
        let mut created = HashSet::new();
        let mut inside = false;
        let traversal = Traversal::default();
        let mut failure = None;
        let mut diagnostics = String::new();
        let options = bu_walk::Options {
            follow: self.options.follow,
            one_file_system: self.options.one_file_system,
            ..Default::default()
        };
        let mut visit = |path: &Path, event: io::Result<Event>| -> io::Result<()> {
            let out = if path == src {
                dst.to_owned()
            } else {
                dst.join(
                    path.strip_prefix(src)
                        .map_err(|_| invalid("walk left source tree"))?,
                )
            };
            let event = event.map_err(|e| {
                let directory = fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
                cannot(if directory { "access" } else { "stat" }, path)(e)
            })?;
            match event {
                Event::Enter => {
                    let m = fs::metadata(path).map_err(cannot("stat", path))?;
                    if created.contains(&id(&m)) {
                        // Say it once, and leave the directory out.
                        let text = match std::mem::replace(&mut inside, true) {
                            true => String::new(),
                            false => format!(
                                "cannot copy a directory, {}, into itself, {}",
                                bu_quote::diagnostic(src),
                                bu_quote::diagnostic(dst)
                            ),
                        };
                        return Err(said(io::ErrorKind::InvalidInput, text));
                    }
                    let mut existing = lookup(&out).map_err(cannot("stat", &out))?;
                    let mut backup = None;
                    if let Some(old) = existing.as_ref().filter(|old| !old.is_dir()) {
                        // A backup makes room for a directory.
                        if let Some(saved) = self.options.backup.name(&out)? {
                            if path == src
                                && !matches!(self.options.backup, Backup::Numbered)
                                && self.destinations.contains(&entry(&out)?)
                            {
                                return Err(just_created(path, &out));
                            }
                            self.check_backup(path, &out, &m, old, &saved, true)?;
                            // The backup of last time does not come back, so
                            // find an unreadable source now.
                            fs::read_dir(path).map_err(cannot("access", path))?;
                            if self.options.overwrite == Overwrite::Interactive && !confirm(&out)? {
                                // Leave the directory out, as a rejected one.
                                traversal.failed.set(true);
                                return Ok(());
                            }
                            fs::rename(&out, &saved).map_err(cannot("backup", &out))?;
                            existing = None;
                            backup = Some(saved);
                        }
                    }
                    let (restore, made) = match existing {
                        Some(existing) if id(&existing) == id(&m) => {
                            return Err(same_file(path, &out))
                        }
                        Some(existing) if existing.is_dir() => {
                            self.narrow(path, &out, &m, id(&existing))?;
                            (None, id(&existing))
                        }
                        Some(_) => return Err(directory_conflict(path, &out, true)),
                        None => {
                            let (mode, id) = self.create_directory(&out, &m).or_else(|e| {
                                if let Some(saved) = &backup {
                                    fs::rename(saved, &out)?
                                }
                                Err(self.cannot_create(path, &out, &m, e))
                            })?;
                            if let Some(saved) = backup {
                                self.backups.insert(entry(&saved)?);
                            }
                            created.insert(id);
                            (Some(mode), id)
                        }
                    };
                    stack.push((m, restore, made));
                    if let Some(report) = self.options.report.filter(|_| restore.is_some()) {
                        report(path, &out, None, Action::Copy);
                    }
                }
                Event::Leave => {
                    let (m, restore, id) = stack.pop().expect("unpaired walk event");
                    self.leave(path, &out, &m, restore, id)?;
                }
                Event::Leaf(node) => {
                    let m = if node.symlink {
                        fs::symlink_metadata(path)?
                    } else {
                        fs::metadata(path)?
                    };
                    self.replace(path, &out, &m, confirm, false, None)?;
                }
                Event::Boundary => {
                    if lookup(&out)?.is_none() {
                        let m = fs::metadata(path)?;
                        let made = self.create_directory(&out, &m);
                        let (mode, id) = made.map_err(|e| self.cannot_create(path, &out, &m, e))?;
                        self.leave(path, &out, &m, Some(mode), id)?;
                    }
                }
                _ => return Err(invalid("cycle or traversal boundary")),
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
            if let Err(e) = visit(path, event) {
                traversal.failed.set(staging || entering);
                let e = failed(e, || bu_quote::diagnostic(path));
                let text = message(&e).unwrap_or_default();
                if !diagnostics.is_empty() && !text.is_empty() {
                    diagnostics.push('\n');
                }
                diagnostics.push_str(text);
                failure.get_or_insert(e.kind());
            }
        });
        match failure {
            Some(kind) => Err(said(kind, diagnostics)),
            None => Ok(()),
        }
    }

    // A true result commits the destination and leaves source removal to the
    // caller. Never roll back a committed copy if source removal partly fails.
    pub(super) fn move_file(
        &mut self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        cross: bool,
        first: Option<&Path>,
    ) -> io::Result<bool> {
        if !cross {
            match fs::rename(src, dst) {
                Ok(()) => return Ok(false),
                Err(e)
                    if e.kind() == io::ErrorKind::CrossesDevices && !self.options.rename_only => {}
                Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {
                    return Err(cannot("overwrite", dst)(e))
                }
                Err(e) => return Err(self.cannot_create(src, dst, m, e)),
            }
        }
        let stage = parent(dst).join(format!(".bu-copy-{}", std::process::id()));
        self.private(&stage)
            .map_err(|e| self.cannot_create(src, dst, m, e))?;
        let links = std::mem::take(&mut self.links);
        let moved = |e| self.cannot_create(src, dst, m, e);
        let payload = stage.join("payload");
        let mut copier = Self::new(Options {
            preserve: Preserve::ALL,
            warn: self.options.warn,
            ..Options::recursive()
        });
        copier.stage = Some((payload.clone(), dst.to_owned()));
        copier.links = links;
        let copied = if m.is_dir() {
            copier.tree(src, &payload, None)
        } else {
            copier.leaf(src, &payload, m, None, first)
        };
        let published = copied.and_then(|()| fs::rename(&payload, dst).map_err(moved));
        self.links = copier.links;
        // Rebase the names recorded during traversal only after publication.
        // A later operand may be another name for a file in this tree.
        self.links.retain(|_, (path, _)| {
            if let Ok(relative) = path.strip_prefix(&payload) {
                if published.is_err() {
                    return false;
                }
                *path = dst.join(relative);
            }
            true
        });
        if let Err(e) = published {
            // Completed subtrees may already have their source's read-only
            // mode. Open them for cleanup in preorder, without following links.
            walk(&Disk, &stage, Default::default(), |path, event| {
                if matches!(event, Ok(Event::Enter)) {
                    let _ = Target::directory(path).and_then(|to| to.chmod(0o700));
                }
            });
            fs::remove_dir_all(&stage)?;
            return Err(e);
        }
        fs::remove_dir(&stage)?;
        Ok(true)
    }
}
