use super::*;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Seek, SeekFrom},
};
use bu_sys::Status;
use tar::metadata::State;
use way::{Spot, Way};

/// A name of a file with several, which waits until all of them are there.
struct Waiting {
    id: Identity,
    /// The place of the name among those that waited.
    turn: usize,
    spot: Spot,
    entry: Entry,
}

/// What a name comes from, if not from the command line: the device of its directory, and the
/// kind of file that the directory says it is, or 0.
type Origin = Option<(u64, u32)>;

struct Dir {
    /// How many names wait behind its own.
    waiting: usize,
    /// How much of the name of a file in it is its own.
    end: usize,
    /// What it was before it was read, if that is compared.
    was: Option<Status>,
}

struct Link {
    first: Vec<u8>,
    /// The file as it was when its data went into the archive.
    found: State,
    expected: u64,
    stored: u64,
}

pub(super) struct Writer<'a, W> {
    o: &'a Options,
    previous: &'a tar::edit::Times,
    format: Format,
    out: Output<W>,
    failure: Option<io::Error>,
    /// Whether a file could not be read and --ignore-failed-read made that a warning.
    unread: bool,
    /// The last name that was archived.
    name: Vec<u8>,
    /// The names that wait, each in its directory.
    stack: Vec<(Vec<u8>, Origin)>,
    /// The directories that are being read.
    dirs: Vec<Dir>,
    /// The same directories, or those on the way to what --incremental read.
    way: Way,
    /// Whether the name of the member comes from a directory that --incremental read.
    listed: bool,
    dest: Option<Identity>,
    inodes: BTreeMap<Identity, u64>,
    /// How many files have a new inode number.
    numbered: u64,
    links: BTreeMap<Identity, Link>,
    walk: ignore::Walk,
    pending: BTreeMap<Identity, Vec<Waiting>>,
    waited: usize,
    /// Room for the headers of a member.
    head: Vec<u8>,
}
impl<'a, W> Writer<'a, W> {
    fn new(o: &'a Options, previous: &'a tar::edit::Times, format: Format, out: Output<W>, dest: Option<Identity>) -> Self {
        Self {
            o,
            previous,
            format,
            out,
            failure: None,
            unread: false,
            name: Vec::new(),
            stack: Vec::new(),
            dirs: Vec::new(),
            way: o.way(),
            listed: false,
            dest,
            inodes: BTreeMap::new(),
            numbered: 0,
            links: BTreeMap::new(),
            walk: ignore::Walk::default(),
            pending: BTreeMap::new(),
            waited: 0,
            head: Vec::new(),
        }
    }
}
impl<W: Fill> Writer<'_, W> {
    pub(super) fn reject(&mut self, err: io::Error) -> Result<()> {
        if self.out.failed {
            return Err(err);
        }
        self.remember(err);
        Ok(())
    }
    /// Keep an error for the end. One that ends the command replaces an earlier one that
    /// does not.
    fn remember(&mut self, err: io::Error) {
        let first = self.failure.as_ref();
        if first.is_none_or(|first| !fatal(first) && fatal(&err)) {
            self.failure = Some(err);
        }
    }

    pub(super) fn reject_source(
        &mut self,
        name: &[u8],
        action: &str,
        err: io::Error,
    ) -> Result<()> {
        if self.out.failed {
            return Err(err);
        }
        if self.o.ignore_failed && action != "utime" && err.raw_os_error().is_some() {
            self.unread = true;
            if self.o.warn("failed-read", true) {
                let mut out = io::stderr().lock();
                out.write_all(b"tar: ")?;
                out.write_all(&reporting::tar_name(name))?;
                writeln!(
                    out,
                    ": Warning: Cannot {action}: {}",
                    bu_diag::file_error(&err)
                )?;
            }
            return Ok(());
        }
        self.reject(tar::edit::operand_error(
            name,
            format_args!("Cannot {action}: {}", bu_diag::file_error(&err)),
        )?)
    }

    /// Begin with an operand.
    fn begin(&mut self, root: &selection::Operand) {
        self.walk = ignore::Walk::default();
        let mut name = root.name();
        if self.o.tar {
            name = selection::trim_dir(name);
            self.way.start(root.base.join(path(name)), name);
        }
        self.stack.push((name.to_vec(), None));
    }
    /// Archive the next name of an operand, if there is one.
    fn next(&mut self, root: &selection::Operand) -> Result<bool> {
        let Some((leaf, from)) = self.stack.pop() else {
            return Ok(false);
        };
        let mut name = std::mem::take(&mut self.name);
        name.truncate(self.dirs.last().map_or(0, |dir| dir.end));
        if !name.is_empty() && !name.ends_with(b"/") {
            name.push(b'/');
        }
        name.extend_from_slice(&leaf);
        let spot = if self.dirs.is_empty() {
            Spot::Whole(root.base.join(path(&name)))
        } else {
            Spot::Below(leaf)
        };
        let done = self.member(root, &name, spot, from, None);
        let failed = done.err().map(|err| self.named(&name, err));
        self.name = name;
        if let Some(err) = failed {
            if err.kind() == io::ErrorKind::BrokenPipe {
                return Err(err);
            }
            self.reject(err)?;
        }
        self.leave(self.stack.len())?;
        Ok(true)
    }

    pub(super) fn incremental_member(
        &mut self,
        root: &selection::Operand,
        name: &[u8],
        dump: Option<Vec<u8>>,
        listed: bool,
    ) -> Result<()> {
        self.listed = listed;
        let member = match self.way.reach(root, name) {
            Err(e) if listed && e.kind() == io::ErrorKind::NotFound => {
                self.moved(name, "file-removed", ": File removed before we read it")
            }
            spot => spot.and_then(|spot| self.member(root, name, spot, None, dump)),
        };
        match member {
            Err(e) if e.raw_os_error().is_some() => self.reject_source(name, "open", e),
            Err(e) => self.reject(e),
            Ok(()) => Ok(()),
        }
    }

    /// The error that leaves one operand out, with the operand's name.
    fn refuse(&mut self, name: &[u8], action: &str, err: io::Error) -> Result<()> {
        if self.o.ignore_failed {
            return self.reject_source(name, action, err);
        }
        let reason = format!("Cannot {action}: {}", bu_diag::file_error(&err));
        Err(extract::refused(self.o.tar, name, &reason))
    }

    /// An operand is empty, as a variable without a value leaves it. Joined to the directory
    /// it would stand for all of that.
    pub(super) fn nameless(&mut self) -> Result<()> {
        bu_sys::eprintln!("tar: Substituting `.' for empty member name");
        self.refuse(b"", "stat", io::ErrorKind::NotFound.into())
    }

    /// Report a file that was not still while it was read. The status is then 1.
    pub(super) fn moved(&self, name: &[u8], class: &'static str, what: &str) -> Result<()> {
        self.o.unsteady.set(true);
        if self.o.warn(class, true) {
            let name = reporting::tar_name(name);
            io::stderr().write_all(&[b"tar: ", &name[..], what.as_bytes(), b"\n"].concat())?;
        }
        Ok(())
    }

    /// Look again at the directories whose members are all in the archive.
    fn leave(&mut self, waiting: usize) -> Result<()> {
        while let Some(dir) = self.dirs.pop_if(|dir| waiting <= dir.waiting) {
            // Setting the access time back changes the status too.
            let ours = self.o.metadata.sets_atime();
            if let Some((was, folder)) = dir.was.zip(self.way.folder()) {
                let now = folder.metadata();
                if now.is_ok_and(|now| changed(&was, &Status::from(&now), !ours)) {
                    self.moved(&self.name[..dir.end], "file-changed", CHANGED)?;
                }
            }
            self.way.up_to(self.dirs.len());
        }
        Ok(())
    }

    /// Name the operand in an error that has not been told, unless the archive is at fault.
    fn named(&self, name: &[u8], err: io::Error) -> io::Error {
        if self.out.failed || told(&err) || fatal(&err) {
            return err;
        }
        extract::refused(self.o.tar, name, &bu_diag::file_error(&err))
    }

    /// Open what its folder calls a plain file without a look at it first, as it is opened in any
    /// case. What is something else by now, or cannot be opened, is left to the way that looks.
    fn open_ahead(&self, spot: &Spot, from: Origin) -> Option<(File, fs::Metadata)> {
        let o = self.o;
        let plain = o.tar && o.op == b'c' && !self.unopened() && !o.dereference && o.selection.takes_any_time();
        if !plain || from.is_none_or(|(_, kind)| kind != FILE) {
            return None;
        }
        let open = |at: bu_sys::Entry| o.metadata.open(at, false, false);
        let file = self.way.at(spot, open).ok()?;
        let m = file.metadata().ok()?;
        m.is_file().then_some((file, m))
    }

    /// Whether the files stay closed, as in GNU tar: nobody sees their data, and nothing else of
    /// them is asked for.
    fn unopened(&self) -> bool {
        let (o, own) = (self.o, &self.o.metadata);
        o.progress.lost.get() && !o.sparse && !own.remove && !own.sets_atime()
    }

    /// Write a member. A file that is open already comes with what it was then.
    fn write(
        &mut self,
        spot: &Spot,
        mut e: Entry,
        original: &[u8],
        ahead: Option<(File, fs::Metadata)>,
    ) -> Result<bool> {
        // Keep padded short reads out of the link table and removal queue.
        let mut complete = true;
        let mut data = None;
        let looks = self.o.tar || self.o.metadata.sets_atime();
        let labels = self.o.labels.acls || self.o.labels.selinux;
        let collect =
            (self.o.xattrs.enabled || labels) && matches!(e.kind(), FILE | DIR) && !e.hard;
        let closed = !collect && e.kind() == FILE && self.unopened();
        if !closed && (e.stored > 0 || collect || e.kind() == FILE && !e.hard) {
            let open = |at: bu_sys::Entry| self.o.metadata.open(at, self.o.dereference, false);
            let (file, known) = ahead.unzip();
            let mut file = match file.map_or_else(|| self.way.at(spot, open), Ok) {
                Err(err) => {
                    let name = if original.is_empty() {
                        &e.name
                    } else {
                        original
                    };
                    self.refuse(name, "open", err)?;
                    return Ok(false);
                }
                Ok(file) => file,
            };
            // cpio compares nothing, and only needs the times to set one of them back.
            let source = match known {
                None if looks => Some(file.metadata()?),
                known => known,
            };
            let found = source.as_ref().map(Status::from);
            if self.o.tar && e.kind() != DIR && found.is_some_and(|m| (m.st_dev, m.st_ino) != e.id) {
                return Err(bad("source changed before reading"));
            }
            if let Some(source) = found.filter(|_| collect) {
                if self.o.xattrs.enabled {
                    e.xattrs = self.o.xattrs.collect(&file)?;
                }
                e.labels = tar::acls::Labels::collect(self.o, &file, source.st_mode)?;
            }
            let has_data = e.stored > 0;
            if has_data && self.o.sparse && matches!(self.format, Format::Gnu | Format::Pax) {
                tar::sparse::scan(&mut file, &mut e, self.o.metadata.raw)?
            }
            if self.format == Format::Crc {
                e.check = Some(cpio::sum((&mut file).take(e.size))?);
                file.rewind()?
            }
            data = has_data.then_some((file, source));
        }
        if e.name.is_empty() {
            return Err(bad("the changed name is empty; not dumped"));
        }
        e.validate()?;
        if self.o.tar {
            // A member that does not fit the format is not named as dumped.
            let mut head = std::mem::take(&mut self.head);
            head.clear();
            tar::header(&mut head, self.format, &e, &self.o.metadata)?;
            if self.o.verbose {
                let name = if self.o.display.transformed {
                    &e.name
                } else {
                    original
                };
                // The file goes into the archive, whether or not its name can be shown.
                match display::listing(self.o, &e, self.out.pos / 512, name) {
                    Err(err) if err.kind() == io::ErrorKind::BrokenPipe => return Err(err),
                    Err(err) => self.remember(err),
                    Ok(()) => {}
                }
            }
            self.out.write_all(&head)?;
            self.head = head;
            let inventory = e.dumpdir.as_ref().filter(|_| self.format == Format::Gnu);
            let size = inventory.map_or(e.stored, |data| data.len() as u64);
            if self.o.volume.multi && size != 0 {
                // Deliver preceding data before changing the offset used
                // by a volume switch inside the buffered writer.
                self.out.flush()?;
                self.o.volume.payload(self.out.pos, &e.name, size);
            }
            if let Some(data) = inventory {
                self.out.write_all(data)?;
                zeros(&mut self.out, pad(size, 512))?;
            }
        } else if self.format.is_tar() {
            match cpio::ustar::header(self.format, &e)? {
                Some(head) => self.out.write_all(&head)?,
                None => return Ok(false),
            }
        } else {
            cpio::header(&mut self.out, self.format, &e)?
        }
        if closed {
            // The archive counts the data, and takes none of it.
            self.out.copy(&mut io::empty(), e.stored)?;
            zeros(&mut self.out, pad(e.stored, self.format.align()))?;
        }
        if let Some((mut file, source)) = data {
            let start = self.out.pos;
            let copy = if let Some(map) = e.spans.take() {
                map.into_iter().try_for_each(|(off, len)| {
                    file.seek(SeekFrom::Start(off))?;
                    self.out.copy(&mut file, len)
                })
            } else {
                self.out.copy(&mut file, e.size)
            };
            let now = looks.then(|| file.metadata());
            let restore = |m| self.o.metadata.restore(&file, m);
            let restored = source.as_ref().map_or(Ok(()), restore);
            // The state is compared again when the file is removed, or named once more.
            let again = self.o.metadata.remove || self.o.files.len() > 1 || self.o.op != b'c';
            if again && self.o.metadata.sets_atime() {
                if let (Some(Ok(before)), Ok(after)) = (&now, file.metadata()) {
                    self.o.metadata.touched(&before.into(), &Status::from(&after));
                }
            }
            let short = |err: &io::Error| err.kind() == io::ErrorKind::UnexpectedEof;
            if self.o.tar && !self.out.failed && copy.as_ref().is_err_and(short) {
                complete = false;
                // A snapshot would count the file as saved.
                self.unread = true;
                let missing = e.stored - (self.out.pos - start);
                let text = format!(": File shrank by {missing} bytes; padding with zeros");
                let before = self.o.unsteady.get();
                self.moved(original, "file-shrank", &text)?;
                if self.o.ignore_failed {
                    self.o.unsteady.set(before);
                }
                zeros(&mut self.out, missing)?;
            } else if let Err(err) = copy {
                complete = false;
                // A short source cannot retract a streamed header. Report
                // failure and fill its remaining bytes before the next one.
                if self.o.ignore_failed && !self.out.failed {
                    self.unread = true;
                    if self.o.warn("failed-read", true) && self.o.warn("file-shrank", true) {
                        io::stderr().write_all(
                            &[
                                b"tar: ",
                                &reporting::tar_name(original)[..],
                                b": Warning: short read, padding with zeros\n",
                            ]
                            .concat(),
                        )?;
                    }
                } else {
                    self.reject(err)?;
                }
                let missing = e.stored - (self.out.pos - start);
                zeros(&mut self.out, missing)?;
            }
            zeros(&mut self.out, pad(e.stored, self.format.align()))?;
            if self.o.tar
                && complete
                && source.zip(now).is_some_and(|(source, now)| {
                    now.is_ok_and(|now| changed(&Status::from(&source), &Status::from(&now), true) || now.len() != e.size)
                })
            {
                self.moved(original, "file-changed", CHANGED)?;
            }
            if let Err(err) = restored {
                self.reject_source(original, "utime", err)?;
            }
        }
        if !self.o.tar {
            // A linked file was named when it was read, before its group was complete.
            if !original.is_empty() {
                let mut shown = original.to_vec();
                if self.format.is_tar() && e.kind() == DIR && !shown.ends_with(b"/") {
                    shown.push(b'/');
                }
                cpio::pass::done(self.o, &e, &shown)?;
            }
        }
        Ok(complete)
    }
    fn different_device(&self, name: &[u8]) -> Result<()> {
        if self.o.warn("xdev", self.o.verbose) {
            io::stderr().write_all(
                &[
                    b"tar: ",
                    &reporting::tar_name(name)[..],
                    b": file is on a different filesystem; not dumped\n",
                ]
                .concat(),
            )?;
        }
        Ok(())
    }

    fn member(
        &mut self,
        root: &selection::Operand,
        name: &[u8],
        spot: Spot,
        from: Origin,
        dumpdir: Option<Vec<u8>>,
    ) -> Result<()> {
        let selection = &self.o.selection;
        self.walk.parent(name);
        if root.excluded(selection, name) || self.walk.ignored(name)? {
            return Ok(());
        }
        if name.len() > if self.o.tar { NAME_LIMIT } else { PATH_LIMIT } {
            return Err(bad("archive name too long"));
        }
        if self.o.tar && name.is_empty() {
            return self.nameless();
        }
        let cut = if self.o.tar {
            self.o.unrooted(name, false)?
        } else {
            0
        };
        let ahead = self.open_ahead(&spot, from);
        let known = ahead.as_ref().map(|(_, m)| Status::from(m));
        let mut m = match known.map_or_else(|| self.way.at(&spot, |at| self.o.look(at)), Ok) {
            // The directory named it a moment ago.
            Err(e)
                if self.o.tar
                    && (from.is_some() || self.listed)
                    && e.kind() == io::ErrorKind::NotFound =>
            {
                // A link that leads nowhere is still there, and a snapshot has it.
                self.unread |= self.way.at(&spot, |at| at.status()).is_ok();
                return self.moved(name, "file-removed", ": File removed before we read it");
            }
            Err(e) => return self.refuse(name, "stat", e),
            Ok(m) => m,
        };
        #[cfg(test)]
        way::looked(name);
        let mut id = (m.st_dev, m.st_ino);
        if Some(id) == self.dest || self.o.volume.is_output(id) {
            if self.o.tar && self.o.warn("ignore-archive", true) {
                io::stderr().write_all(
                    &[
                        b"tar: ",
                        &reporting::tar_name(name)[..],
                        b": archive cannot contain itself; not dumped\n",
                    ]
                    .concat(),
                )?;
            }
            return Ok(());
        }
        let kind = m.st_mode & TYPE;
        if kind == DIR && self.o.dereference {
            self.walk.check_cycle(id)?;
        }
        let crosses = |m: &Status| selection.one_fs && from.is_some_and(|(dev, _)| dev != m.st_dev);
        let mut boundary = crosses(&m);
        if boundary && kind != DIR {
            return self.different_device(name);
        }
        let tag = if self.o.tar && kind == DIR && !boundary {
            root.marker(selection, || self.way.pin(&spot, None))
        } else {
            None
        };
        if let Some(tag) = tag.filter(|t| t.keep == selection::Keep::Nothing) {
            if self.o.warn("cachedir", self.o.verbose) {
                let slash = if name.ends_with(b"/") { &b""[..] } else { b"/" };
                tag.report(&[name, slash].concat())?;
            }
            return Ok(());
        }
        // Compare source times before --mtime. An older directory can
        // contain a newer file, so leave traversal to the recursion rules.
        if self.o.tar && kind != DIR && !selection.changed(&m) {
            if self.o.warn("file-unchanged", self.o.verbose) {
                let name = &reporting::tar_name(name)[..];
                io::stderr()
                    .write_all(&[b"tar: ", name, b": file is unchanged; not dumped\n"].concat())?;
            }
            return Ok(());
        }
        if self.o.tar && kind == SOCKET {
            if !self.o.warn("file-ignored", true) {
                return Ok(());
            }
            let name = &reporting::tar_name(name)[..];
            io::stderr().write_all(&[b"tar: ", name, b": socket ignored\n"].concat())?;
            return Ok(());
        }
        if !self.o.confirm("add", name)? {
            return Ok(());
        }
        // An unchanged directory may still contain changed descendants.
        // With -G or -g, append and update visit the children without
        // appending directory headers (GNU 1.35 appinc and updinc).
        let edit_dir = self.o.incremental && self.o.op != b'c' && kind == DIR;
        let recurse =
            self.o.tar && (!self.o.incremental || edit_dir) && m.is_dir() && root.recursive();
        // Open the directory before emitting its header or queuing removal. A tag's directory
        // need not be readable. What was opened is what goes into the archive, and what may be
        // removed: an automount point is another directory once it is open.
        let mut folder = None;
        if recurse && !boundary {
            let open = |at: bu_sys::Entry| self.o.metadata.open(at, self.way.follow, true);
            let opened = match tag {
                Some(_) => self.way.pin(&spot, None),
                None => self.way.at(&spot, open),
            };
            match opened.and_then(|dir| Ok((Status::from(&dir.metadata()?), dir))) {
                Ok((found, dir)) => (m, folder) = (found, Some(dir)),
                Err(e) => return self.reject_source(name, "open", e),
            }
            id = (m.st_dev, m.st_ino);
            boundary = crosses(&m);
        }
        let mut archive_name = name;
        if self.o.tar {
            archive_name = &name[cut..];
            if archive_name.is_empty() {
                archive_name = b".";
            }
        } else {
            if self.o.cpio.relative {
                archive_name = &name[self.o.unrooted(name, false)?..];
                if archive_name.is_empty() {
                    archive_name = b".";
                }
            }
            while let Some(rest) = archive_name.strip_prefix(b"./") {
                let slashes = rest.iter().take_while(|&&c| c == b'/').count();
                if slashes == rest.len() {
                    break;
                }
                archive_name = &rest[slashes..];
            }
        }
        let size = if kind == FILE { m.st_size as u64 } else { 0 };
        let mut e = Entry {
            name: self.o.rewrite(archive_name.to_vec(), 0)?,
            dumpdir,
            times: (self.o.incremental || self.format == Format::Pax)
                .then(|| [(m.st_atime, m.st_atime_nsec), (m.st_ctime, m.st_ctime_nsec)]),
            mode: m.st_mode,
            uid: self.o.uid.unwrap_or(m.st_uid),
            gid: self.o.gid.unwrap_or(m.st_gid),
            nlink: if kind == DIR && self.o.ignore_dirnlink {
                2
            } else {
                m.st_nlink
            },
            id,
            mtime: (m.st_mtime, m.st_mtime_nsec),
            // FreeBSD stat(2) returns NODEV for ordinary files. Only
            // character and block devices have an archive device number.
            #[cfg(target_os = "freebsd")]
            rdev: if matches!(kind, CHAR | BLOCK) {
                m.st_rdev
            } else {
                0
            },
            #[cfg(not(target_os = "freebsd"))]
            rdev: m.st_rdev,
            size,
            stored: size,
            ..Entry::default()
        };
        let tar_members = self.o.tar || self.format.is_tar();
        // A file that is named twice, or that a symbolic link leads to, is a link the second time.
        let repeated =
            self.o.tar && (self.o.files.len() > 1 || self.o.op != b'c' || self.o.dereference);
        let track_link = tar_members
            && !self.o.hard_dereference
            && (kind == FILE || kind == SYM && self.o.tar)
            && (repeated || m.st_nlink > 1);
        // The only name of a file has what is in the archive if the file is as it was.
        // Else it has something new, or is another file with the same number.
        let state = self.o.metadata.found(&m);
        if m.st_nlink == 1 && self.links.get(&id).is_some_and(|old| old.found != state) {
            self.links.remove(&id);
        }
        if self.o.tar {
            self.o.metadata.apply(&mut e, self.o.numeric, &m)?;
            if kind == DIR && !e.name.ends_with(b"/") {
                e.name.push(b'/')
            }
            if track_link {
                if let Some(old) = self.links.get(&id) {
                    e.hard = true;
                    // In the same order as for the name of the member that it leads to.
                    let cut = self.o.unrooted(&old.first, true)?;
                    e.link = self.o.rewrite(old.first[cut..].to_vec(), 2)?;
                    e.stored = 0;
                    e.size = 0
                } else {
                    self.o.unrooted(name, true)?;
                }
            }
        } else if tar_members {
            if kind == DIR && !e.name.ends_with(b"/") {
                e.name.push(b'/')
            }
            if let Some(old) = self.links.get(&id).filter(|_| track_link) {
                // The target loses what the name of its member has lost.
                let cut = if self.o.cpio.relative {
                    self.o.unrooted(&old.first, false)?
                } else {
                    0
                };
                e.link = old.first[cut..].to_vec();
            }
            // A name too long for a link gets the data once more.
            if e.link.len() > 100 {
                e.link.clear();
            }
            if !e.link.is_empty() {
                e.hard = true;
                (e.size, e.stored) = (0, 0);
            }
        } else {
            // cpio(5) limits old device and inode identities to a word
            // (binary) or six octal digits (odc).
            if self.o.ignore_dev {
                e.id.0 = 0
            } else if matches!(self.format, Format::Bin | Format::Hpbin) {
                e.id.0 &= 0xffff
            } else if matches!(self.format, Format::Odc | Format::Hpodc) {
                e.id.0 &= 0o777777
            }
            if self.o.renumber {
                // Only the number of a linked file means anything, so it alone
                // must differ from the numbers already in an archive that grows.
                let linked = m.st_nlink > 1 && kind != DIR;
                e.id.1 = match self.inodes.get(&id) {
                    Some(&n) if linked => n,
                    _ => {
                        let mut n = self.numbered;
                        self.numbered += 1;
                        if linked {
                            n += self.o.cpio.resume.map_or(0, |(_, inode)| inode);
                            self.inodes.insert(id, n);
                        }
                        n
                    }
                };
            } else {
                e.id.1 &= match self.format {
                    Format::Bin | Format::Hpbin => 65535,
                    Format::Odc | Format::Hpodc => 0o777777,
                    _ => u32::MAX as u64,
                };
            }
            // cpio(5) new ASCII: hard-linked files carry data only on the last record.
            if kind == FILE && m.st_nlink > 1 && matches!(self.format, Format::Newc | Format::Crc) {
                let open = |at: bu_sys::Entry| self.o.metadata.open(at, self.o.dereference, false);
                if let Err(err) = self.way.at(&spot, open) {
                    return self.refuse(name, "open", err);
                }
                cpio::pass::done(self.o, &e, name)?;
                let turn = self.waited;
                self.waited += 1;
                let group = self.pending.entry(id).or_default();
                let last = Waiting {
                    id,
                    turn,
                    spot,
                    entry: e,
                };
                if (group.len() as u64 + 1) < m.st_nlink {
                    group.push(last);
                    return Ok(());
                }
                // The reference writes the names that waited from the last to the first.
                let mut group = self.pending.remove(&id).unwrap_or_default();
                group.reverse();
                group.push(last);
                return self.group(group);
            }
        }
        if kind == SYM && !e.hard {
            e.link = self.o.rewrite(
                // No link is longer than what the system takes.
                match self.way.at(&spot, |at| at.read_link(1 << 16)) {
                    Err(e) => return self.refuse(name, "readlink", e),
                    Ok(target) => target,
                },
                1,
            )?
        }
        // The time of a folder says only that its entries changed.
        let archived = m.is_dir() && self.previous.holds(&e.name);
        if !edit_dir && !archived && self.previous.older(&e.name, &m) {
            // Read the target, but remove only the directory entry originally named.
            let link = if self.o.dereference && self.o.metadata.remove {
                Some(self.way.at(&spot, |at| at.status())?).filter(Status::is_symlink)
            } else {
                None
            };
            if !self.write(&spot, e, name, ahead)? {
                return Ok(());
            }
            let mut state = state;
            if track_link {
                let link = self.links.entry(id).or_insert_with(|| Link {
                    first: name.to_vec(),
                    found: state,
                    expected: m.st_nlink,
                    stored: 0,
                });
                link.stored += 1;
                // A link has no data, so what was added since the first name is not saved.
                state = link.found;
            }
            match &link {
                Some(link) => self.o.metadata.remember(&mut self.way, &spot, link, State::of(link)),
                None => self.o.metadata.remember(&mut self.way, &spot, &m, state),
            }
        }
        if recurse {
            let mut prefix = name.to_vec();
            if !prefix.ends_with(b"/") {
                prefix.push(b'/');
            }
            // Stop after the mount point's header, before checking tags or children.
            if boundary {
                return self.different_device(&prefix);
            }
            if let Some(tag) = tag {
                if self.o.warn("cachedir", self.o.verbose) {
                    tag.report(&prefix)?;
                }
                if let (selection::Keep::Marker, Some(folder)) = (&tag.keep, folder) {
                    self.way.push(spot, id, folder, None);
                    self.dirs.push(Dir { waiting: self.stack.len(), end: name.len(), was: None });
                    self.stack.push((tag.name().to_vec(), Some((m.st_dev, 0))));
                }
                return Ok(());
            }
            let Some(folder) = folder else { return Ok(()) };
            self.walk.enter(self.o, root, &folder, name, id)?;
            let seen = self.o.metadata.sets_atime().then(|| folder.metadata()).transpose()?;
            let mut children = vec![];
            let read = bu_sys::visit_names(&folder, |leaf, kind, ino| {
                if leaf != "." && leaf != ".." {
                    children.push((leaf.as_bytes().to_vec(), ino, kind));
                }
                Ok(true)
            });
            if let Some(Err(err)) = seen.map(|m| self.o.metadata.restore(&folder, &m)) {
                self.reject_source(name, "utime", err)?;
            }
            if let Err(err) = read {
                self.reject_source(name, "read", err)?;
            }
            match self.o.metadata.sort {
                tar::metadata::Sort::Name => children.sort_unstable(),
                tar::metadata::Sort::Inode => children.sort_by_key(|item| item.1),
                tar::metadata::Sort::None => (),
            }
            self.way.push(spot, id, folder, None);
            let was = (!self.o.incremental).then_some(m);
            self.dirs.push(Dir { waiting: self.stack.len(), end: name.len(), was });
            let names = children.into_iter().rev().map(|(leaf, _, kind)| (leaf, Some((m.st_dev, kind))));
            self.stack.extend(names)
        }
        Ok(())
    }
    /// Write names of files with several. The last name of each file has its data.
    fn group(&mut self, items: Vec<Waiting>) -> Result<()> {
        let last: BTreeMap<_, _> = items.iter().map(|item| (item.id, item.turn)).collect();
        for item in items {
            let (spot, mut entry) = (item.spot, item.entry);
            if last.get(&item.id) != Some(&item.turn) {
                (entry.size, entry.stored) = (0, 0);
            }
            let name = entry.name.clone();
            if let Err(err) = self.write(&spot, entry, &[], None) {
                let err = self.named(&name, err);
                self.reject(err)?;
            }
        }
        Ok(())
    }
}
const CHANGED: &str = ": file changed as we read it";
/// Whether a file is not as it was. A new or a lost link alone does not count.
fn changed(was: &Status, now: &Status, status: bool) -> bool {
    let times = |m: &Status| (m.st_mtime, m.st_mtime_nsec);
    let changes = |m: &Status| (m.st_ctime, m.st_ctime_nsec);
    times(was) != times(now)
        || was.is_file() && was.st_size != now.st_size
        || status && was.st_nlink == now.st_nlink && changes(was) != changes(now)
}
pub(super) fn run(
    o: &Options,
    rejected: &mut Option<io::Error>,
    status: &mut ExitCode,
) -> Result<()> {
    let mut backup = o
        .incremental
        .then(|| tar::incremental::Backup::begin(o))
        .transpose()?;
    let file = (o.archive != b"-")
        .then(|| {
            if let Some((end, _)) = o.cpio.resume {
                return o.reopen(end);
            }
            o.backup.archive(o, path(&o.archive))?;
            if o.volume.multi {
                tar::volume::output(path(&o.archive))
            } else {
                File::options()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .read(o.tar && o.verify)
                    .open(path(&o.archive))
                    .map_err(|err| o.unopened(err))
            }
        })
        .transpose()?;
    let id = |m: &fs::Metadata| {
        let m = Status::from(m);
        (m.st_dev, m.st_ino)
    };
    let plain = |m: &fs::Metadata| !matches!(Status::from(m).st_mode & TYPE, CHAR | BLOCK);
    let dest = if let Some(file) = &file {
        let m = file.metadata()?;
        o.progress.whole.set(!o.tar && plain(&m));
        Some(id(&m))
    } else {
        use std::os::fd::AsFd;
        let out = io::stdout().as_fd().try_clone_to_owned();
        let out = match out.and_then(|out| File::from(out).metadata()) {
            Err(err) if o.tar => return Err(err),
            out => out.ok(),
        };
        o.progress.whole.set(!o.tar && out.as_ref().is_some_and(plain));
        out.filter(|m| o.tar && m.is_file()).as_ref().map(id)
    };
    let mut left_out = None;
    let produce = |sink: &mut dyn Write| {
        archive(
            o,
            dest,
            sink,
            o.cpio.resume.map_or(0, |(end, _)| end),
            &tar::edit::Times::default(),
            backup.as_mut(),
            &mut left_out,
        )
    };
    if o.tar && o.verify {
        let mut file = file.ok_or_else(|| bad("verification needs a named archive"))?;
        if !file.metadata()?.is_file() {
            return Err(bad("verification needs a seekable archive"));
        }
        let mut produce = produce;
        produce(&mut standard::Sink::new(o, &mut file))?;
        *status = tar::compare::verify(o, &mut file)?;
    } else {
        filter::write(o, file, produce)?;
    }
    // The snapshot would count a file that is not in the archive.
    let backup = backup.filter(|_| left_out.is_none());
    // An error keeps its status, whatever the verification finds.
    if let Some(err) = left_out {
        rejected.get_or_insert(err);
    }
    if *status != ExitCode::SUCCESS {
        return Ok(());
    }
    if let Err(err) = o.selection.check_position() {
        rejected.get_or_insert(err);
        return Ok(());
    }
    backup.map_or(Ok(()), |b| b.commit(o))
}

/// Write the archive. The first error that did not end it goes to `rejected`.
pub(super) fn archive(
    o: &Options,
    dest: Option<Identity>,
    sink: &mut dyn Write,
    pos: u64,
    previous: &tar::edit::Times,
    backup: Option<&mut tar::incremental::Backup>,
    rejected: &mut Option<io::Error>,
) -> Result<()> {
    let format = o
        .format
        .unwrap_or(if o.tar { Format::Gnu } else { Format::Bin });
    let bulk = o.op == b'c' && o.reads_ahead();
    let piece = if bulk || o.progress.whole.get() {
        progress::BULK
    } else {
        o.blocking.buffer()
    };
    let inner = progress::Records { inner: sink, options: o, bulk };
    let mut inner = Pieces::new(inner, piece, pos);
    inner.lost = o.progress.lost.get();
    let out = Output { inner, pos, failed: false };
    let mut writer = Writer::new(o, previous, format, out, dest);
    if o.tar && pos == 0 && (o.volume.label.is_some() || format == Format::Pax) {
        tar::volume::header(&mut writer.out, o, 1, None)?;
        if let Some(name) = o.volume.label.as_ref().filter(|_| o.verbose && format != Format::Pax) {
            display::describe(o, &Entry::default(), 0, name, true)?;
        }
    }
    if let Some(backup) = backup {
        backup.scan(o, dest, &mut writer)?;
        backup.unread = writer.unread;
    } else {
        for root in &o.files {
            writer.begin(root);
            while writer.next(root)? {}
        }
    }
    let pending = std::mem::take(&mut writer.pending);
    let mut waiting: Vec<_> = pending.into_values().flatten().collect();
    waiting.sort_unstable_by_key(|item| std::cmp::Reverse(item.turn));
    writer.group(waiting)?;
    if o.check_links {
        for link in writer
            .links
            .values()
            .filter(|link| link.stored < link.expected)
        {
            let name = reporting::in_marks(&o.quoted(&link.first));
            io::stderr().write_all(&[b"tar: Missing links to ", &name[..], b".\n"].concat())?;
        }
    }
    let w = &mut writer.out;
    if o.tar {
        tar::edit::finish(w, o)?
    } else {
        cpio::finish(w, format)?;
        // GNU cpio default block size.
        zeros(w, pad(w.pos, o.cpio.block.unwrap_or(512)))?;
        w.flush()?;
        o.blocks(w.pos - o.cpio.resume.map_or(0, |(end, _)| end));
    }
    match writer.failure {
        // What the archive holds is still verified and removed, unless its names could
        // not be shown.
        Some(err) if !fatal(&err) => {
            rejected.get_or_insert(err);
            Ok(())
        }
        failure => failure.map_or(Ok(()), Err),
    }
}

/// A writer of a test, whose archive stays in memory.
#[cfg(test)]
fn written<'a>(o: &'a Options, previous: &'a tar::edit::Times) -> Writer<'a, Vec<u8>> {
    let out = Output { inner: Vec::new(), pos: 0, failed: false };
    Writer::new(o, previous, Format::Gnu, out, None)
}

/// With --remove-files, a folder makes room for a link to one outside, which has the same names,
/// or for that folder itself, whose file is even the same one. MOMENT is how many names were
/// archived before that, or all of them.
#[test]
fn a_folder_that_was_exchanged_keeps_what_is_outside() -> Result<()> {
    use std::os::unix::fs::symlink;
    let base = std::env::temp_dir().join(format!("tar-remove-{}", std::process::id()));
    fs::create_dir(&base)?;
    let result = (|| {
        let moments = [1, 2, usize::MAX].into_iter().flat_map(|n| [(n, true), (n, false)]);
        for (i, (moment, link)) in moments.enumerate() {
            let dir = base.join(i.to_string());
            fs::create_dir_all(dir.join("top/sub"))?;
            fs::create_dir(dir.join("out"))?;
            fs::write(dir.join("top/sub/file"), "inside")?;
            if link {
                fs::write(dir.join("out/file"), "OUTSIDE")?;
            } else {
                fs::hard_link(dir.join("top/sub/file"), dir.join("out/file"))?;
            }
            let mut o = Options { tar: true, numeric: true, op: b'c', ..Options::default() };
            o.metadata.remove_files();
            let root = o.selection.operand(dir.clone().into(), b"top".to_vec());
            let previous = Default::default();
            let mut writer = written(&o, &previous);
            writer.begin(&root);
            let mut done = 0;
            while done != moment && writer.next(&root)? {
                done += 1;
            }
            fs::rename(dir.join("top/sub"), dir.join("moved"))?;
            if link {
                symlink("../out", dir.join("top/sub"))?;
            } else {
                fs::rename(dir.join("out"), dir.join("top/sub"))?;
            }
            while writer.next(&root)? {}
            let archive = writer.out.inner;
            assert!(!archive.windows(7).any(|part| part == b"OUTSIDE"), "{moment} {link}");
            let kept = o.metadata.remove_sources();
            if moment == 1 {
                // The link, or the other folder, is what was archived.
                kept?;
                assert!(!dir.join("top").exists() && dir.join("moved/file").exists());
                assert_eq!(dir.join("out/file").exists(), link);
            } else {
                assert!(kept.is_err(), "{moment} {link}");
                assert!(dir.join("top/sub/file").exists() && dir.join("moved/file").exists());
            }
        }
        Ok(())
    })();
    fs::remove_dir_all(&base)?;
    result
}

/// Another folder is opened than the one that was looked at, as where a file system is mounted by
/// the opening. It is in the archive with all that it has, also behind more folders than are open
/// at once, and with --remove-files it goes.
#[test]
fn a_folder_is_the_one_that_was_opened() -> Result<()> {
    let base = std::env::temp_dir().join(format!("tar-opened-{}", std::process::id()));
    fs::create_dir(&base)?;
    let result = (|| {
        for i in 0..8 {
            let (incremental, remove) = (i & 1 != 0, i & 2 != 0);
            let point = if i & 4 != 0 { "top" } else { "top/point" };
            let dir = base.join(i.to_string());
            fs::create_dir_all(dir.join(point))?;
            let mut p = dir.join("other");
            for level in 0..40 {
                fs::create_dir(&p)?;
                fs::write(p.join("a"), format!("first {level:02}"))?;
                fs::write(p.join("z"), format!("last {level:02}"))?;
                p.push("d");
            }
            let mut o = Options { tar: true, numeric: true, op: b'c', incremental, ..Options::default() };
            o.metadata.sort = tar::metadata::Sort::Name;
            o.snapshot = incremental.then(|| dir.join("snapshot"));
            if remove {
                o.metadata.remove_files();
            }
            let root = o.selection.operand(dir.clone().into(), b"top".to_vec());
            o.files.push(root);
            let previous = Default::default();
            let mut writer = written(&o, &previous);
            let (dev, ino) = way::id_of(&File::open(dir.join("other"))?)?;
            let from = dir.clone();
            way::when_looked_at(point.as_bytes(), move || {
                fs::rename(from.join(point), from.join("before")).unwrap();
                fs::rename(from.join("other"), from.join(point)).unwrap();
            });
            if incremental {
                let mut backup = tar::incremental::Backup::begin(&o)?;
                backup.scan(&o, None, &mut writer)?;
                backup.commit(&o)?;
                let known = format!("\0{dev}\0{ino}\0{point}\0").into_bytes();
                assert!(fs::read(dir.join("snapshot"))?.windows(known.len()).any(|part| part == known));
            } else {
                writer.begin(&o.files[0]);
                while writer.next(&o.files[0])? {}
            }
            assert!(dir.join("before").exists() && !dir.join("other").exists());
            // The exchange changes the folder above.
            assert!(writer.failure.is_none() && !writer.unread && o.unsteady.get() == (i == 0 || i == 2), "{i}");
            let archive = writer.out.inner;
            let holds = |text: String| archive.chunks(512).any(|block| block.starts_with(text.as_bytes()));
            for level in 0..40 {
                assert!(holds(format!("first {level:02}")) && holds(format!("last {level:02}")), "{i} {level}");
            }
            if remove {
                o.metadata.remove_sources()?;
            }
            assert_eq!(dir.join("top").exists(), !remove);
        }
        Ok(())
    })();
    fs::remove_dir_all(&base)?;
    result
}

/// More folders than are open at once, and a path that no system takes in one call.
#[test]
fn files_are_removed_at_any_depth() -> Result<()> {
    let base = std::env::temp_dir().join(format!("tar-deep-{}", std::process::id()));
    fs::create_dir(&base)?;
    let result = (|| {
        let (leaf, mut p) = ("d".repeat(200), base.join("top"));
        for _ in 0..40 {
            far::at(&p, |at| at.create_directory(0o755))?;
            far::at(&p.join("a"), |at| at.create_new(0o600))?;
            far::at(&p.join("z"), |at| at.create_new(0o600))?;
            p.push(&leaf);
        }
        let mut o = Options { tar: true, numeric: true, op: b'c', ..Options::default() };
        o.metadata.remove_files();
        let root = o.selection.operand(base.clone().into(), b"top".to_vec());
        let previous = Default::default();
        let mut writer = written(&o, &previous);
        writer.begin(&root);
        let mut names = 0;
        while writer.next(&root)? {
            names += 1;
        }
        assert!(writer.failure.is_none() && !o.unsteady.get());
        assert_eq!(names, 120);
        o.metadata.remove_sources()?;
        assert!(!base.join("top").exists());
        Ok(())
    })();
    fs::remove_dir_all(&base)?;
    result
}

#[test]
fn one_file_system_keeps_mount_point_without_children() -> Result<()> {
    let mut o = Options {
        tar: true,
        numeric: true,
        ..Options::default()
    };
    o.selection.one_fs = true;
    let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dev = Status::from(&fs::symlink_metadata(base.join("fixtures"))?).st_dev;
    let root = o.selection.operand(base.into(), b"fixtures".to_vec());
    let previous = Default::default();
    let mut writer = written(&o, &previous);
    let spot = Spot::Whole(root.base.join(path(root.name())));
    writer.member(&root, root.name(), spot, Some((dev ^ 1, 0)), None)?;
    let header = &writer.out.inner;
    assert_eq!(header.len(), 512);
    assert!(header.starts_with(b"fixtures/\0"));
    assert_eq!(header[156], b'5');
    assert!(writer.stack.is_empty());
    Ok(())
}
