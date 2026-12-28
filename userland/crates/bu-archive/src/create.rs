use super::*;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, File},
    io::{Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::PathBuf,
};
use tar::metadata::State;

impl Options {
    pub(super) fn source_metadata(&self, p: &Path) -> Result<fs::Metadata> {
        if !self.dereference {
            return fs::symlink_metadata(p);
        }
        let m = fs::metadata(p)?;
        // Do not schedule removals below a link to another directory.
        if self.metadata.remove && m.is_dir() && fs::symlink_metadata(p)?.is_symlink() {
            return Err(bad("cannot remove files through a directory symlink"));
        }
        Ok(m)
    }
}

/// A name of a file with several, which waits until all of them are there.
struct Waiting {
    id: Identity,
    /// The place of the name among those that waited.
    turn: usize,
    path: PathBuf,
    entry: Entry,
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
    /// The directories that are being read, each with how many names wait behind its own.
    dirs: Vec<(usize, PathBuf, Vec<u8>, fs::Metadata)>,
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

    pub(super) fn incremental_member(
        &mut self,
        root: &selection::Operand,
        name: &[u8],
        dump: Option<Vec<u8>>,
        listed: bool,
    ) -> Result<()> {
        self.listed = listed;
        match self.member(root, name, None, &mut Vec::new(), dump) {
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
        while let Some((_, path, name, was)) = self.dirs.pop_if(|dir| waiting <= dir.0) {
            // Setting the access time back changes the status too.
            let ours = self.o.metadata.sets_atime();
            let now = self.o.source_metadata(&path);
            if now.is_ok_and(|now| changed(&was, &now, !ours)) {
                self.moved(&name, "file-changed", CHANGED)?;
            }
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

    fn write(&mut self, p: &Path, mut e: Entry, original: &[u8]) -> Result<bool> {
        // Keep padded short reads out of the link table and removal queue.
        let mut complete = true;
        let mut data = None;
        let looks = self.o.tar || self.o.metadata.sets_atime();
        let labels = self.o.labels.acls || self.o.labels.selinux;
        let collect =
            (self.o.xattrs.enabled || labels) && matches!(e.kind(), FILE | DIR) && !e.hard;
        if e.stored > 0 || collect || e.kind() == FILE && !e.hard {
            let mut file = match self.o.metadata.open(p) {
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
            let source = looks.then(|| file.metadata()).transpose()?;
            let other = |m: &fs::Metadata| (m.dev(), m.ino()) != e.id;
            if self.o.tar && source.as_ref().is_some_and(other) {
                return Err(bad("source changed before reading"));
            }
            if let Some(source) = source.as_ref().filter(|_| collect) {
                if self.o.xattrs.enabled {
                    e.xattrs = self.o.xattrs.collect(&file)?;
                }
                e.labels = tar::acls::Labels::collect(self.o, &file, source.mode())?;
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
                    self.o.metadata.touched(before, &after);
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
                    now.is_ok_and(|now| changed(&source, &now, true) || now.len() != e.size)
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
        parent_dev: Option<u64>,
        stack: &mut Vec<(Vec<u8>, Option<u64>)>,
        dumpdir: Option<Vec<u8>>,
    ) -> Result<()> {
        let selection = &self.o.selection;
        self.walk.parent(name);
        if root.excluded(selection, name) || self.walk.ignored(name)? {
            return Ok(());
        }
        if name.len() > PATH_LIMIT {
            return Err(bad("archive name too long"));
        }
        if self.o.tar && name.is_empty() {
            return self.nameless();
        }
        let p = root.base.join(path(name));
        let cut = if self.o.tar {
            self.o.unrooted(name, false)?
        } else {
            0
        };
        let m = match self.o.source_metadata(&p) {
            // The directory named it a moment ago.
            Err(e)
                if self.o.tar
                    && (parent_dev.is_some() || self.listed)
                    && e.kind() == io::ErrorKind::NotFound =>
            {
                // A link that leads nowhere is still there, and a snapshot has it.
                self.unread |= fs::symlink_metadata(&p).is_ok();
                return self.moved(name, "file-removed", ": File removed before we read it");
            }
            Err(e) => return self.refuse(name, "stat", e),
            Ok(m) => m,
        };
        let id = (m.dev(), m.ino());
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
        let kind = m.mode() & TYPE;
        if kind == DIR && self.o.dereference {
            self.walk.check_cycle(id)?;
        }
        let boundary = selection.one_fs && parent_dev.is_some_and(|dev| dev != m.dev());
        if boundary && kind != DIR {
            return self.different_device(name);
        }
        let tag = if self.o.tar && kind == DIR && !boundary {
            root.marker(selection, &p)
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
        let size = if kind == FILE { m.len() } else { 0 };
        let mut e = Entry {
            name: self.o.rewrite(archive_name.to_vec(), 0)?,
            dumpdir,
            times: (self.o.incremental || self.format == Format::Pax)
                .then(|| [(m.atime(), m.atime_nsec()), (m.ctime(), m.ctime_nsec())]),
            mode: m.mode(),
            uid: self.o.uid.unwrap_or(m.uid()),
            gid: self.o.gid.unwrap_or(m.gid()),
            nlink: if kind == DIR && self.o.ignore_dirnlink {
                2
            } else {
                m.nlink()
            },
            id,
            mtime: (m.mtime(), m.mtime_nsec()),
            // FreeBSD stat(2) returns NODEV for ordinary files. Only
            // character and block devices have an archive device number.
            #[cfg(target_os = "freebsd")]
            rdev: if matches!(kind, CHAR | BLOCK) {
                m.rdev()
            } else {
                0
            },
            #[cfg(not(target_os = "freebsd"))]
            rdev: m.rdev(),
            size,
            stored: size,
            ..Entry::default()
        };
        let tar_members = self.o.tar || self.format.is_tar();
        // A file that is named twice is a link to itself the second time.
        let repeated = self.o.tar && (self.o.files.len() > 1 || self.o.op != b'c');
        let track_link = tar_members
            && !self.o.hard_dereference
            && (kind == FILE || kind == SYM && self.o.tar)
            && (repeated || m.nlink() > 1);
        // The only name of a file has what is in the archive if the file is as it was.
        // Else it has something new, or is another file with the same number.
        let state = self.o.metadata.found(&m);
        if m.nlink() == 1 && self.links.get(&id).is_some_and(|old| old.found != state) {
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
                let linked = m.nlink() > 1 && kind != DIR;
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
            if kind == FILE && m.nlink() > 1 && matches!(self.format, Format::Newc | Format::Crc) {
                if let Err(err) = self.o.metadata.open(&p) {
                    return self.refuse(name, "open", err);
                }
                cpio::pass::done(self.o, &e, name)?;
                let turn = self.waited;
                self.waited += 1;
                let group = self.pending.entry(id).or_default();
                let last = Waiting {
                    id,
                    turn,
                    path: p,
                    entry: e,
                };
                if (group.len() as u64 + 1) < m.nlink() {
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
                match fs::read_link(&p) {
                    Err(e) => return self.refuse(name, "readlink", e),
                    Ok(target) => target.as_os_str().as_bytes().to_vec(),
                },
                1,
            )?
        }
        // An unchanged directory may still contain changed descendants.
        // With -G or -g, append and update visit the children without
        // appending directory headers (GNU 1.35 appinc and updinc).
        let edit_dir = self.o.incremental && self.o.op != b'c' && kind == DIR;
        let recurse =
            self.o.tar && (!self.o.incremental || edit_dir) && m.is_dir() && root.recursive();
        // Open the directory before emitting its header or queuing removal.
        // Keep the iterator so traversal uses the same successful open.
        let mut entries = None;
        let mut names = None;
        if recurse && !boundary && tag.is_none() {
            let metadata = &self.o.metadata;
            match metadata.directory(&p, |err| self.reject_source(name, "utime", err)) {
                Ok(Some(list)) => names = Some(list),
                Ok(None) => match folder(&p) {
                    Ok(dir) => entries = Some(dir),
                    Err(e) => return self.reject_source(name, "open", e),
                },
                Err(e) => return self.reject_source(name, "open", e),
            }
        }
        // The time of a folder says only that its entries changed.
        let archived = m.is_dir() && self.previous.holds(&e.name);
        if !edit_dir && !archived && self.previous.older(&e.name, &m) {
            // Read the target, but remove only the directory entry originally named.
            let link = if self.o.dereference && self.o.metadata.remove {
                Some(fs::symlink_metadata(&p)?).filter(fs::Metadata::is_symlink)
            } else {
                None
            };
            if !self.write(&p, e, name)? {
                return Ok(());
            }
            let mut state = state;
            if track_link {
                let link = self.links.entry(id).or_insert_with(|| Link {
                    first: name.to_vec(),
                    found: state,
                    expected: m.nlink(),
                    stored: 0,
                });
                link.stored += 1;
                // A link has no data, so what was added since the first name is not saved.
                state = link.found;
            }
            match &link {
                Some(link) => self.o.metadata.remember(&p, name, link, State::of(link)),
                None => self.o.metadata.remember(&p, name, &m, state),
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
                if tag.keep == selection::Keep::Marker {
                    prefix.extend_from_slice(tag.name());
                    stack.push((prefix, Some(m.dev())));
                }
                return Ok(());
            }
            self.walk.enter(self.o, root, &p, name, id)?;
            let mut children = vec![];
            let mut add = |leaf: &OsStr, ino| {
                let next = [&prefix[..], leaf.as_bytes()].concat();
                children.push((next, ino));
            };
            if let Some(names) = names {
                for leaf in names {
                    let ino = if self.o.metadata.sort == tar::metadata::Sort::Inode {
                        fs::symlink_metadata(p.join(&leaf))?.ino()
                    } else {
                        0
                    };
                    add(&leaf, ino);
                }
            } else if let Some(mut entries) = entries {
                let read = entries.visit(|leaf, _, ino| {
                    if leaf != "." && leaf != ".." {
                        add(leaf, ino);
                    }
                    Ok(true)
                });
                if let Err(err) = read {
                    self.reject_source(name, "read", err)?;
                }
            }
            match self.o.metadata.sort {
                tar::metadata::Sort::Name => children.sort_unstable(),
                tar::metadata::Sort::Inode => children.sort_by_key(|item| item.1),
                tar::metadata::Sort::None => (),
            }
            if !self.o.incremental {
                self.dirs.push((stack.len(), p, name.to_vec(), m.clone()));
            }
            stack.extend(
                children
                    .into_iter()
                    .rev()
                    .map(|(name, _)| (name, Some(m.dev()))),
            )
        }
        Ok(())
    }
    /// Write names of files with several. The last name of each file has its data.
    fn group(&mut self, items: Vec<Waiting>) -> Result<()> {
        let last: BTreeMap<_, _> = items.iter().map(|item| (item.id, item.turn)).collect();
        for item in items {
            let (path, mut entry) = (item.path, item.entry);
            if last.get(&item.id) != Some(&item.turn) {
                (entry.size, entry.stored) = (0, 0);
            }
            let name = entry.name.clone();
            if let Err(err) = self.write(&path, entry, &[]) {
                let err = self.named(&name, err);
                self.reject(err)?;
            }
        }
        Ok(())
    }
}
/// Open a directory to read its names.
fn folder(p: &Path) -> Result<bu_sys::Directory> {
    let dir = bu_sys::Entry {
        parent: None,
        name: p,
    };
    bu_sys::Directory::new(dir.open_read(true, true)?)
}
const CHANGED: &str = ": file changed as we read it";
/// Whether a file is not as it was. A new or a lost link alone does not count.
fn changed(was: &fs::Metadata, now: &fs::Metadata, status: bool) -> bool {
    let times = |m: &fs::Metadata| (m.mtime(), m.mtime_nsec());
    let changes = |m: &fs::Metadata| (m.ctime(), m.ctime_nsec());
    times(was) != times(now)
        || was.is_file() && was.len() != now.len()
        || status && was.nlink() == now.nlink() && changes(was) != changes(now)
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
    let id = |m: &fs::Metadata| (m.dev(), m.ino());
    let plain = |m: &fs::Metadata| !matches!(m.mode() & TYPE, CHAR | BLOCK);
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
    o.selection.check_position()?;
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
    let mut writer = Writer {
        o,
        previous,
        format,
        out: Output {
            inner: Pieces::new(
                progress::Records {
                    inner: sink,
                    options: o,
                    bulk,
                },
                piece,
                pos,
            ),
            pos,
            failed: false,
        },
        failure: None,
        unread: false,
        dirs: Vec::new(),
        listed: false,
        dest,
        inodes: BTreeMap::new(),
        numbered: 0,
        links: BTreeMap::new(),
        walk: ignore::Walk::default(),
        pending: BTreeMap::new(),
        waited: 0,
        head: Vec::new(),
    };
    if o.tar && pos == 0 && (o.volume.label.is_some() || format == Format::Pax) {
        tar::volume::header(&mut writer.out, o, 1, None)?;
    }
    if let Some(backup) = backup {
        backup.scan(o, dest, &mut writer)?;
        backup.unread = writer.unread;
    } else {
        for root in &o.files {
            writer.walk = ignore::Walk::default();
            let name = if o.tar {
                selection::trim_dir(root.name())
            } else {
                root.name()
            };
            let mut stack = vec![(name.to_vec(), None)];
            while let Some((item, parent_dev)) = stack.pop() {
                if let Err(err) = writer.member(root, &item, parent_dev, &mut stack, None) {
                    let err = writer.named(&item, err);
                    if err.kind() == io::ErrorKind::BrokenPipe {
                        return Err(err);
                    }
                    writer.reject(err)?;
                }
                writer.leave(stack.len())?;
            }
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

#[test]
fn one_file_system_keeps_mount_point_without_children() -> Result<()> {
    let mut o = Options {
        tar: true,
        numeric: true,
        ..Options::default()
    };
    o.selection.one_fs = true;
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dev = fs::symlink_metadata(base.join("fixtures"))?.dev();
    let root = o.selection.operand(base.into(), b"fixtures".to_vec());
    let mut writer = Writer {
        o: &o,
        previous: &tar::edit::Times::default(),
        format: Format::Gnu,
        out: Output {
            inner: Vec::new(),
            pos: 0,
            failed: false,
        },
        failure: None,
        unread: false,
        dirs: Vec::new(),
        listed: false,
        dest: None,
        inodes: BTreeMap::new(),
        numbered: 0,
        links: BTreeMap::new(),
        walk: ignore::Walk::default(),
        pending: BTreeMap::new(),
        waited: 0,
        head: Vec::new(),
    };
    let mut stack = Vec::new();
    writer.member(&root, root.name(), Some(dev ^ 1), &mut stack, None)?;
    let header = writer.out.inner;
    assert_eq!(header.len(), 512);
    assert!(header.starts_with(b"fixtures/\0"));
    assert_eq!(header[156], b'5');
    assert!(stack.is_empty());
    Ok(())
}
