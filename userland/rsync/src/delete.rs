//! Deleting what the sender does not have.
use crate::{
    attrs::Look,
    convert,
    files::{mark, File, Files},
    generate::Generator,
    link::lock,
    options::Delete,
    rules::{Ask, Scope, Side},
    say::{Quit, Shown, IO_ANY, IO_DELETIONS},
    tree::{path, Tree},
};
use bu_rsync::{frame::kind, list};
use std::{
    io,
    sync::{atomic::Ordering::Relaxed, Arc},
};

/// A link leads out of the destination, and nobody looks into it.
fn leads_away(e: &io::Error) -> bool {
    e.raw_os_error() == Some(bu_sys::errno::ELOOP)
}
impl Generator<'_> {
    /// Whether --delete looks into this folder of the list.
    fn is_cleaned(&self, files: &Files, name: &[u8], file: &File) -> bool {
        let o = self.o;
        if o.delete == Delete::No || file.has(mark::EMPTY) || !file.is_folder() {
            return false;
        }
        if !o.recursive {
            return file.has(mark::TOP);
        }
        // Older protocols tell a folder that is only on the way to another one by not marking it, nor one above it.
        self.a.protocol >= 30 || file.has(mark::TOP) || files.is_below_named(name)
    }
    /// Delete what is in the folder NAME and not in FILES.
    pub fn delete_in(&mut self, files: &Files, name: &[u8], file: &File) -> Result<(), Quit> {
        let now = match self.o.delete {
            Delete::Some => self.a.protocol >= 30,
            when => matches!(when, Delete::During | Delete::Delay),
        };
        if now && self.is_cleaned(files, name, file) {
            self.clean(files, name)?;
        }
        Ok(())
    }
    /// The same for all folders of the only list.
    pub fn delete_all(&mut self) -> Result<(), Quit> {
        let lists: Vec<Arc<Files>> = self.all_lists();
        for files in lists {
            for file in &files.items {
                let name = files.name(file);
                if !file.has(mark::DOUBLE | mark::LEFT) && self.is_cleaned(&files, &name, file) {
                    if self.o.verbose > 1 && file.has(mark::TOP) {
                        self.say.line(format_args!("deleting in {}", Shown(&name)));
                    }
                    if self.is_there(&name) {
                        self.clean(&files, &name)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn is_there(&mut self, name: &[u8]) -> bool {
        matches!(self.place.look_through(name), Ok(Some(look)) if look.is_folder())
    }
    pub fn delete_delayed(&mut self) -> Result<(), Quit> {
        for name in std::mem::take(&mut self.delayed) {
            // Since it was put in the queue, the sender may have found that it cannot read all.
            if self.is_stopped() {
                break;
            }
            if let Ok(Some(look)) = self.place.look(&name) {
                if look.is_folder() { self.delete_folder(&name, true, false, true)? } else { self.delete_one(&name, look.kind())? };
            }
        }
        Ok(())
    }
    /// The rules for what is in the folder NAME here, as they were when it was looked at first. What this run
    /// deletes, or puts there, changes nothing more in them.
    fn scope(&mut self, name: &[u8]) -> Result<Option<Arc<Scope>>, Quit> {
        let rules = &self.o.rules;
        if !rules.has_files() {
            return Ok(None);
        }
        if let Some(scope) = self.scopes.get(name) {
            return Ok(scope.clone());
        }
        let (above, path) = if name == b"." {
            (rules.above(&self.place.tree.path)?, self.place.tree.path.clone())
        } else {
            let above = Tree::split(name).0;
            (self.scope(if above.is_empty() { b"." } else { above })?, self.place.tree.full(name))
        };
        let scope = self.o.rules.enter(above.as_ref(), &path, name)?;
        let new = scope.iter().filter(|scope| above.as_ref().is_none_or(|above| !Arc::ptr_eq(above, scope)));
        for (path, number) in new.flat_map(|scope| &scope.unread) {
            // What such a file keeps is not known.
            self.say.lost(crate::generate::ROLE, "open filter file", Some(path), &io::Error::from_raw_os_error(*number));
            self.say.io_error.fetch_or(IO_ANY, Relaxed);
        }
        self.scopes.insert(name.to_vec(), scope.clone());
        Ok(scope)
    }
    /// Whether nothing more can be deleted, because the sender, or this side, could not read all.
    fn is_stopped(&mut self) -> bool {
        let stopped = self.unread() && !self.o.ignore_errors;
        if stopped && !self.warned {
            self.warned = true;
            self.say.info(b"IO error encountered -- skipping file deletion\n");
        }
        stopped
    }
    fn is_kept(&self, scope: Option<&Arc<Scope>>, name: &[u8], folder: bool, dying: bool) -> bool {
        let ask = Ask { side: Side::Receiver, root: &self.place.tree.path, scope, dying, excluded: self.o.delete_excluded };
        match self.o.verbose {
            0 | 1 => !self.o.rules.takes(&ask, name, folder),
            _ => !self.o.rules.takes_aloud(&ask, name, folder, self.say, crate::generate::ROLE),
        }
    }
    /// The names in a folder, each with its kind, in the order in which they go: the last one of a list first.
    /// With --one-file-system, a folder of another file system has no kind, and stays.
    fn names(&mut self, name: &[u8]) -> io::Result<Vec<(Vec<u8>, u32)>> {
        let mut own = None;
        if self.o.one_system > 0 {
            own = self.place.look_through(name)?.map(|look| look.dev);
        }
        let kind = |look: Look| if look.is_folder() && own.is_some_and(|own| own != look.dev) { 0 } else { look.kind() };
        let mut out = self.entries(name, kind)?;
        let protocol = self.a.protocol;
        out.sort_by(|a, b| list::order(protocol, (&b.0, b.1 == list::FOLDER), (&a.0, a.1 == list::FOLDER)));
        Ok(out)
    }
    /// All that is in a folder, and what WANTED takes of each.
    pub fn entries<T>(&mut self, name: &[u8], wanted: impl Fn(Look) -> T) -> io::Result<Vec<(Vec<u8>, T)>> {
        let dir = self.place.tree.folder(if name == b"." { b"" } else { name })?;
        let dir = bu_sys::Entry { parent: Some(dir), name: path(b".") }.open_read(true, true)?;
        let mut names = Vec::new();
        bu_sys::Directory::new(dir)?.visit(|base, _, _| {
            if base != "." && base != ".." {
                let base = base.as_encoded_bytes();
                names.push(Tree::join(name, base));
            }
            Ok(true)
        })?;
        let mut out = Vec::with_capacity(names.len());
        for name in names {
            if let Ok(look) = self.place.tree.status(&name) {
                out.push((name, wanted(Look::from(look))));
            }
        }
        Ok(out)
    }
    fn clean(&mut self, files: &Files, name: &[u8]) -> Result<(), Quit> {
        let o = self.o;
        if self.place.made {
            return Ok(());
        }
        if self.is_stopped() {
            return Ok(());
        }
        let names = match self.names(name) {
            Ok(names) => names,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound && !leads_away(&e) {
                    self.place.lost("opendir", name, &e);
                    self.say.io_error.fetch_or(IO_ANY, Relaxed);
                }
                return Ok(());
            }
        };
        if names.is_empty() {
            return Ok(());
        }
        let scope = self.scope(name)?;
        if self.is_stopped() {
            return Ok(());
        }
        for (gone, kind) in names {
            if kind == 0 {
                continue;
            }
            let folder = kind == list::FOLDER;
            // With -vv the rule is told for each name.
            let kept = o.verbose > 1 && self.is_kept(scope.as_ref(), &gone, folder, false);
            if files.has_name(&gone) || kept || o.verbose < 2 && self.is_kept(scope.as_ref(), &gone, folder, false) {
                continue;
            }
            if o.delete == Delete::Delay {
                self.delayed.push(gone);
            } else if folder {
                self.delete_folder(&gone, true, false, true)?;
            } else {
                self.delete_one(&gone, kind)?;
            }
        }
        Ok(())
    }
    /// Delete the folder NAME, and all in it if that is ALLOWED. If it is only in the WAY of something, nothing
    /// is said of the folder itself.
    pub fn delete_tree(&mut self, name: &[u8], allowed: bool, way: bool) -> Result<bool, Quit> {
        if allowed {
            return self.delete_folder(name, true, way, true);
        }
        if self.names(name).is_ok_and(|names| names.is_empty()) {
            return self.delete_folder(name, false, way, true);
        }
        Ok(self.is_full(name))
    }
    /// The folder NAME has to stay.
    fn is_full(&self, name: &[u8]) -> bool {
        self.say.info(format!("cannot delete non-empty directory: {}\n", Shown(name)).as_bytes());
        false
    }
    /// FIRST says that it is not inside of another folder that is deleted.
    fn delete_folder(&mut self, name: &[u8], all: bool, way: bool, first: bool) -> Result<bool, Quit> {
        let mut empty = true;
        if all {
            let scope = self.scope(name)?;
            if !way && self.is_stopped() {
                return Ok(false);
            }
            self.open_up(name);
            let names = match self.names(name) {
                Ok(names) => names,
                Err(e) if e.kind() == io::ErrorKind::NotFound || leads_away(&e) => Vec::new(),
                Err(e) => {
                    self.place.lost("opendir", name, &e);
                    return Ok(self.is_full(name));
                }
            };
            for (gone, kind) in names {
                let folder = kind == list::FOLDER;
                if kind == 0 || self.is_kept(scope.as_ref(), &gone, folder, true) {
                    empty = false;
                } else if folder {
                    empty &= self.delete_folder(&gone, true, false, false)?;
                } else {
                    empty &= self.delete_one(&gone, kind)?;
                }
            }
        }
        if !empty {
            self.skipped += u64::from(!first && self.is_enough());
            if !first && !self.is_enough() {
                // The original says it twice of such a folder.
                self.is_full(name);
            }
            return Ok(self.is_full(name));
        }
        if way {
            if !self.o.dry {
                self.place.tree.forget(name);
                if let Err(e) = self.place.tree_at(name, |entry| entry.remove(true)) {
                    if e.kind() == io::ErrorKind::DirectoryNotEmpty {
                        return Ok(self.is_full(name));
                    }
                    self.place.stays("rmdir", name, &e);
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        self.delete_one(name, list::FOLDER)
    }
    /// The owner of a folder that goes can empty it whatever its mode says.
    fn open_up(&mut self, name: &[u8]) {
        let Ok(Some(look)) = self.place.look(name) else { return };
        if !self.o.dry && look.is_folder() && look.mode & 0o200 == 0 && look.uid == bu_sys::user_ids().1 {
            let mode = look.mode & 0o7777 | 0o200;
            let _ = self.place.tree_at(name, |entry| bu_sys::Found::named(entry)?.set_mode(mode));
        }
    }
    fn is_enough(&self) -> bool {
        self.o.max_delete.is_some_and(|most| self.deleted.all() >= most.max(0).unsigned_abs())
    }
    /// Delete one thing. A folder has to be empty by now.
    pub fn delete_one(&mut self, name: &[u8], kind: u32) -> Result<bool, Quit> {
        let o = self.o;
        let folder = kind == list::FOLDER;
        if self.is_enough() {
            self.skipped += 1;
            return Ok(false);
        }
        if !o.dry {
            if folder {
                self.place.tree.forget(name);
            }
            let keeps = o.backup && !folder && (o.backup_dir.is_some() || !name.ends_with(o.suffix()));
            if keeps {
                if !self.place.back_up(name, false) {
                    return Ok(false);
                }
            } else if let Err(e) = self.place.tree_at(name, |entry| entry.remove(folder)) {
                if folder && e.kind() == io::ErrorKind::DirectoryNotEmpty {
                    return Ok(self.is_full(name));
                }
                if e.kind() != io::ErrorKind::NotFound && !leads_away(&e) {
                    self.place.stays(if folder { "rmdir" } else { "unlink" }, name, &e);
                }
                return Ok(false);
            }
        }
        self.deleted.add(kind);
        self.say_deleted(name, folder);
        self.out.bulk()?;
        Ok(true)
    }
    fn say_deleted(&self, name: &[u8], folder: bool) {
        // The user hears names as the other side has them.
        let name = &convert::out(self.o.convert.filter(|_| self.o.server), name.to_vec());
        let shown = if folder { [name, &b"/"[..]].concat() } else { name.to_vec() };
        if let Some(report) = &mut *lock(self.report) {
            if !self.o.server || self.a.protocol >= 29 {
                report.deleted(self.say, &shown);
            }
            if !self.o.server {
                return;
            }
        }
        if self.a.protocol >= 29 {
            let end: &[u8] = if folder { &[0] } else { &[] };
            return self.out.message(kind::DELETED, &[name, end].concat());
        }
        if self.o.info[crate::info::DEL] > 0 || self.o.out_format.is_some() {
            let word = if self.o.itemize > 0 { "*deleting  " } else { "deleting" };
            self.say.line(format_args!("{word} {}", Shown(&shown)));
        }
    }
    /// Say what --max-delete has kept.
    pub fn max_reached(&mut self) {
        if self.skipped > 0 {
            let skipped = self.skipped;
            self.say.error(format!("Deletions stopped due to --max-delete limit ({skipped} skipped)\n").as_bytes());
            self.say.io_error.fetch_or(IO_DELETIONS, Relaxed);
        }
    }
    fn all_lists(&self) -> Vec<Arc<Files>> {
        self.whole.iter().cloned().collect()
    }
}
