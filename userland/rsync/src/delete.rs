//! Deleting what the sender does not have.
use crate::{
    debug::{self, tell},
    attrs::Look,
    convert,
    files::{mark, File, Files},
    generate::Generator,
    link::lock,
    options::Delete,
    rules::{Ask, Scope, Side},
    say::{Quit, Shown, IO_ANY, IO_DELETIONS},
    tree::{below, Tree},
    trust,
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
/// Some file with rules that count here could not be read.
fn is_blind(scope: Option<&Arc<Scope>>) -> bool {
    scope.is_some_and(|scope| scope.unread().next().is_some())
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
                    if file.has(mark::TOP) {
                        tell!(self.o, self.say, DEL 1, "deleting in {}", Shown(&name));
                    }
                    match self.place.look_through(&name) {
                        Ok(look) if !look.is_some_and(|look| look.is_folder()) => {}
                        Err(e) if !leads_away(&e) => self.blind("stat", &name, &e),
                        _ => self.clean(&files, &name)?,
                    }
                }
            }
        }
        Ok(())
    }
    /// Something here could not be read, so that nobody knows what is to be deleted.
    fn blind(&self, what: &str, name: &[u8], e: &io::Error) {
        self.place.lost(what, name, e);
        self.say.io_error.fetch_or(IO_ANY, Relaxed);
    }
    /// The file NAME did not come. If it has rules, those that are here do not say what is to stay.
    pub fn doubt(&mut self, name: &[u8]) -> Result<(), Quit> {
        let (above, base) = Tree::split(name);
        if self.o.delete != Delete::No && self.o.rules.has_files() {
            let scope = self.scope(if above.is_empty() { b"." } else { above })?;
            if self.o.rules.is_file(scope.as_deref(), base) {
                self.say.io_error.fetch_or(IO_ANY, Relaxed);
            }
        }
        Ok(())
    }
    pub fn delete_delayed(&mut self) -> Result<(), Quit> {
        for name in std::mem::take(&mut self.delayed) {
            // Since it was put in the queue, the sender may have found that it cannot read all.
            if self.is_stopped() {
                break;
            }
            let kind = match self.kind_of(&name) {
                Ok(kind) => kind,
                Err(e) => {
                    if e.kind() != io::ErrorKind::NotFound && !leads_away(&e) {
                        self.place.lost("stat", &name, &e);
                    }
                    continue;
                }
            };
            // The rules can be others than at that time.
            let above = Tree::split(&name).0;
            let scope = self.scope(if above.is_empty() { b"." } else { above })?;
            if kind == 0 || is_blind(scope.as_ref()) || self.is_kept(scope.as_ref(), &name, kind == list::FOLDER, false) {
                continue;
            }
            self.tell_item(&name, true);
            if kind == list::FOLDER { self.delete_folder(&name, true, true)? } else { self.delete_one(&name, kind)? };
        }
        Ok(())
    }
    /// Say what is about to be deleted, and whether it is the FIRST and not inside of another one.
    fn tell_item(&mut self, name: &[u8], first: bool) {
        if self.o.debug.has(debug::DEL, 2) {
            let mode = self.place.tree.status(name).map_or(0, |status| Look::from(status).mode);
            let flags = if first { 2 } else { 4 };
            self.say.line(format_args!("delete_item({}) mode={mode:o} flags={flags}", Shown(name)));
        }
    }
    /// The rules for what is in the folder NAME here now. Only what this run itself has deleted still counts.
    fn scope(&mut self, name: &[u8]) -> Result<Option<Arc<Scope>>, Quit> {
        let rules = &self.o.rules;
        if !self.scopes.contains_key(name) && self.o.debug.has(debug::FILTER, 2) {
            let path = if name == b"." { self.place.tree.path.clone() } else { self.place.tree.full(name) };
            self.say.line(format_args!("[generator] pushing local filters for {}/", Shown(&path)));
        }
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

        let scope = rules.enter(above.as_ref(), &path, name)?;
        for (path, number) in scope.iter().flat_map(|scope| scope.unread()) {
            // What such a file keeps is not known.
            if self.unread.insert(path.clone()) {
                self.say.lost(crate::generate::ROLE, "open filter file", Some(path), &io::Error::from_raw_os_error(*number));
                self.say.io_error.fetch_or(IO_ANY, Relaxed);
            }
        }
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
        match self.o.debug.has(debug::FILTER, 1) {
            false => !self.o.rules.takes(&ask, name, folder),
            true => !self.o.rules.takes_aloud(&ask, name, folder, self.say, crate::generate::ROLE),
        }
    }
    /// Whether NAME is the backup of something in the folder of the backups, if that is in the destination. To
    /// delete it would make another one of it below, and so on without an end.
    fn is_twice_kept(&self, name: &[u8]) -> bool {
        let way = self.o.backup_dir.as_deref().and_then(|dir| self.place.tree.way_to(dir)).filter(|way| !way.is_empty());
        way.is_some_and(|way| below(name, way).is_some_and(|rest| below(rest, way).is_some()))
    }
    /// What NAME is. What stays in any case has the kind 0: a backup of a backup, what a daemon's
    /// module hides, and, with --one-file-system, what is on another one than the destination.
    pub fn kind_of(&mut self, name: &[u8]) -> io::Result<u32> {
        let look = match self.place.tree.status(name) {
            Err(_) if self.place.tree.hides(name, false) || self.place.tree.hides(name, true) => return Ok(0),
            look => Look::from(look?),
        };
        if self.is_twice_kept(name) {
            return Ok(0);
        }
        if self.o.one_system == 0 {
            return Ok(look.kind());
        }
        let own = match self.own_system {
            Some(own) => own,
            None => *self.own_system.insert(self.place.tree.top().metadata().map(Look::from)?.dev),
        };
        Ok(if own == look.dev { look.kind() } else { 0 })
    }
    /// The names in a folder, each with its kind, in the order in which they go: the last one of a list first.
    fn names(&mut self, name: &[u8]) -> io::Result<Vec<(Vec<u8>, u32)>> {
        let mut out = Vec::new();
        for name in self.place.names_in(name)? {
            match self.kind_of(&name) {
                Ok(kind) => out.push((name, kind)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
        }
        let protocol = self.a.protocol;
        out.sort_by(|a, b| list::order(protocol, (&b.0, b.1 == list::FOLDER), (&a.0, a.1 == list::FOLDER)));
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
        tell!(o, self.say, DEL 2, "delete_in_dir({})", Shown(name));
        let names = match self.names(name) {
            Ok(names) => names,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound && !leads_away(&e) {
                    self.blind("opendir", name, &e);
                }
                return Ok(());
            }
        };
        if names.is_empty() {
            return Ok(());
        }
        let scope = self.scope(name)?;
        if self.is_stopped() || is_blind(scope.as_ref()) {
            return Ok(());
        }
        for (gone, kind) in names {
            if kind == 0 {
                continue;
            }
            let folder = kind == list::FOLDER;
            // With -vv the rule is told for each name.
            let aloud = o.debug.has(debug::FILTER, 1);
            let kept = aloud && self.is_kept(scope.as_ref(), &gone, folder, false);
            if files.has_name(&gone) || kept || !aloud && self.is_kept(scope.as_ref(), &gone, folder, false) {
                continue;
            }
            if o.delete != Delete::Delay {
                self.tell_item(&gone, true);
            }
            if o.delete == Delete::Delay {
                self.delayed.push(gone);
            } else if folder {
                self.delete_folder(&gone, true, true)?;
            } else {
                self.delete_one(&gone, kind)?;
            }
        }
        Ok(())
    }
    /// Delete the folder NAME, and all in it if that is ALLOWED.
    pub fn delete_tree(&mut self, name: &[u8], allowed: bool) -> Result<bool, Quit> {
        let away = self.kind_of(name).ok() == Some(0);
        if !away && (allowed || self.names(name).is_ok_and(|names| names.is_empty())) {
            return self.delete_folder(name, allowed, true);
        }
        Ok(self.is_full(name))
    }
    /// The folder NAME has to stay.
    fn is_full(&self, name: &[u8]) -> bool {
        self.say.info(format!("cannot delete non-empty directory: {}\n", Shown(name)).as_bytes());
        false
    }
    /// FIRST says that it is not inside of another folder that is deleted.
    fn delete_folder(&mut self, name: &[u8], all: bool, first: bool) -> Result<bool, Quit> {
        // Of a folder that is in the way of something nothing is said itself.
        let way = first && self.clearing.is_some();
        let mut empty = true;
        if all {
            tell!(self.o, self.say, DEL 3, "delete_dir_contents({}) flags={}", Shown(name), if first { 2 } else { 6 });
            let scope = self.scope(name)?;
            if self.clearing.is_none() {
                if self.is_stopped() {
                    return Ok(false);
                }
                self.place.open_up(name);
            }
            if is_blind(scope.as_ref()) {
                return Ok(self.is_full(name));
            }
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
                    empty &= self.delete_folder(&gone, true, false)?;
                } else {
                    self.tell_item(&gone, false);
                    empty &= self.delete_one(&gone, kind)?;
                }
            }
        }
        if !first {
            self.tell_item(name, false);
        }
        if !empty {
            self.skipped += u64::from(!first && self.is_enough());
            if !first && !self.is_enough() {
                // The original says it twice of such a folder.
                self.is_full(name);
            }
            return Ok(self.is_full(name));
        }
        // What an option keeps in the folder of --confine-root goes there from the one that is open.
        if trust::is_confined() && self.place.tree.status(name).is_ok_and(|status| trust::is_root(&status.into())) {
            return Ok(false);
        }
        if way {
            self.place.tree.forget(name);
            return Ok(self.filled.take().is_none_or(|filled| filled != name) || self.is_full(name));
        }
        self.delete_one(name, list::FOLDER)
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
        let keeps = o.backup && !folder && (o.backup_dir.is_some() || !name.ends_with(o.suffix()));
        if let (Some(clearing), false) = (&mut self.clearing, o.dry) {
            clearing.insert(name.to_vec());
            if folder && self.filled.as_deref() == Some(name) {
                return Ok(self.is_full(name));
            }
            // The backup is made now, and in the folder itself it says that this one cannot go.
            if keeps && !self.place.back_up(name, o.backup_dir.is_some()) {
                return Ok(false);
            }
            if keeps && o.backup_dir.is_none() {
                self.filled = Some(Tree::split(name).0.to_vec());
            }
        } else if !o.dry {
            if folder {
                self.place.tree.forget(name);
            }
            self.keep_rules(name)?;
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
    /// If NAME is a file with rules, those of its folder go on to count when it is deleted.
    fn keep_rules(&mut self, name: &[u8]) -> Result<(), Quit> {
        let (above, base) = Tree::split(name);
        if self.o.rules.has_files() {
            let above = if above.is_empty() { b"." } else { above };
            let scope = self.scope(above)?;
            if self.o.rules.is_file(scope.as_deref(), base) {
                self.scopes.insert(above.to_vec(), scope);
            }
        }
        Ok(())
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
            self.say.warning(format!("Deletions stopped due to --max-delete limit ({skipped} skipped)\n").as_bytes());
            self.say.io_error.fetch_or(IO_DELETIONS, Relaxed);
        }
    }
    fn all_lists(&self) -> Vec<Arc<Files>> {
        self.whole.iter().cloned().collect()
    }
}
