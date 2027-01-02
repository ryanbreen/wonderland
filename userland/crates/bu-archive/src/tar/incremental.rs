//! GNU tar 1.35, Performing Backups and Restoring Files, and appendix E,
//! Format of the Incremental Snapshot Files. Read formats 0–2, write 2.
use super::*;
use bu_sys::Status;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    time::{SystemTime, UNIX_EPOCH},
};

type Time = (i64, i64);
struct Directory {
    id: Identity,
    contents: Option<Vec<u8>>,
}

#[derive(Default)]
struct Snapshot {
    cutoff: Option<Time>,
    dirs: BTreeMap<Vec<u8>, Directory>,
}

fn invalid() -> io::Error {
    bad("invalid incremental snapshot")
}

fn take<'a>(data: &mut &'a [u8], end: u8) -> Result<&'a [u8]> {
    let pos = data.iter().position(|&c| c == end).ok_or_else(invalid)?;
    let value = &data[..pos];
    *data = &data[pos + 1..];
    Ok(value)
}

fn decimal<T: std::str::FromStr>(s: &[u8]) -> Result<T> {
    std::str::from_utf8(s)
        .ok()
        .and_then(|v| v.parse().ok())
        .ok_or_else(invalid)
}

fn time(sec: &[u8], ns: &[u8]) -> Result<Time> {
    let nano = decimal(ns)?;
    if !(0..1_000_000_000).contains(&nano) {
        return Err(invalid());
    }
    Ok((decimal(sec)?, nano))
}

// GNU tar, Quoting Member Names. The old text formats quote controls,
// backslashes, and non-printing bytes with C escapes and octal digits.
fn unquote(mut s: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    while let Some((&c, rest)) = s.split_first() {
        s = rest;
        if c != b'\\' {
            out.push(c);
            continue;
        }
        let (&esc, rest) = s.split_first().ok_or_else(invalid)?;
        s = rest;
        out.push(match esc {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            b'a' => 7,
            b'b' => 8,
            b'v' => 11,
            b'f' => 12,
            b'0'..=b'7' => {
                let mut n = esc - b'0';
                for _ in 0..2 {
                    let Some((&digit @ b'0'..=b'7', rest)) = s.split_first() else {
                        break;
                    };
                    n = n.checked_mul(8).ok_or_else(invalid)? + (digit - b'0');
                    s = rest;
                }
                n
            }
            other => other,
        });
    }
    Ok(out)
}

impl Snapshot {
    fn parse(mut b: &[u8]) -> Result<Self> {
        let mut old = Self::default();
        if b.is_empty() {
            return Ok(old);
        }
        let first = take(&mut b, b'\n')?;
        let version = if first.starts_with(b"GNU tar-") {
            match first.rsplit(|&c| c == b'-').next() {
                Some(b"1") => 1,
                Some(b"2") => 2,
                _ => return Err(invalid()),
            }
        } else {
            0
        };
        old.cutoff = Some(match version {
            0 => time(first, b"0")?,
            1 => {
                let mut line = take(&mut b, b'\n')?;
                time(take(&mut line, b' ')?, line)?
            }
            _ => time(take(&mut b, 0)?, take(&mut b, 0)?)?,
        });
        let mut budget = unpack::METADATA_LIMIT;
        while !b.is_empty() {
            let (name, id, contents) = if version == 2 {
                if !matches!(take(&mut b, 0)?, b"0" | b"1") {
                    return Err(invalid());
                }
                time(take(&mut b, 0)?, take(&mut b, 0)?)?;
                let id = (decimal(take(&mut b, 0)?)?, decimal(take(&mut b, 0)?)?);
                let name = take(&mut b, 0)?;
                let start = b;
                while !take(&mut b, 0)?.is_empty() {}
                let data = &start[..start.len() - b.len()];
                // The record terminator follows the dumpdir terminator.
                // GNU 1.35 rejects a file missing it (shortform probe).
                if !take(&mut b, 0)?.is_empty() {
                    return Err(invalid());
                }
                dumpdir::validate_snapshot(data).map_err(|_| invalid())?;
                (name.to_vec(), id, Some(data.to_vec()))
            } else {
                let mut line = take(&mut b, b'\n')?;
                line = line.strip_prefix(b"+").unwrap_or(line);
                if version == 1 {
                    time(take(&mut line, b' ')?, take(&mut line, b' ')?)?;
                }
                let id = (
                    decimal(take(&mut line, b' ')?)?,
                    decimal(take(&mut line, b' ')?)?,
                );
                (unquote(line)?, id, None)
            };
            if name.is_empty() || name.len() > PATH_LIMIT || name.contains(&0) {
                return Err(invalid());
            }
            // Account for the tree node and allocator in addition to byte fields.
            budget = budget
                .checked_sub(192 + name.len() + contents.as_ref().map_or(0, Vec::len))
                .ok_or_else(invalid)?;
            old.dirs.insert(name, Directory { id, contents });
        }
        Ok(old)
    }

    fn changed(&self, m: &Status) -> bool {
        self.cutoff
            .is_none_or(|t| (m.st_mtime, m.st_mtime_nsec) >= t || (m.st_ctime, m.st_ctime_nsec) >= t)
    }
}

pub(crate) struct Backup {
    previous: Snapshot,
    output: Vec<u8>,
    file: Option<Identity>,
    /// Whether the archive lacks a file that could not be read.
    pub(crate) unread: bool,
}

fn identity(m: &Status) -> Identity {
    (m.st_dev, m.st_ino)
}

fn unopened(snapshot: &Path, err: &io::Error) -> Result<io::Error> {
    let reason = format!("Cannot open: {}", bu_diag::file_error(err));
    super::edit::operand_error(snapshot.as_os_str().as_bytes(), reason)
}

impl Backup {
    pub(crate) fn begin(o: &Options) -> Result<Self> {
        let mut previous = Snapshot::default();
        let mut file = None;
        if let Some(snapshot) = o
            .snapshot
            .as_deref()
            .filter(|p| *p != Path::new("/dev/null"))
        {
            let archive = path(&o.archive);
            if o.archive != b"-" && snapshot == archive {
                return Err(bad("archive is the snapshot"));
            }
            match fs::symlink_metadata(snapshot) {
                Ok(m) => {
                    if m.is_dir() {
                        let err = io::ErrorKind::IsADirectory.into();
                        return Err(unopened(snapshot, &err)?);
                    }
                    if !m.is_file() {
                        return Err(bad("expected a regular snapshot file"));
                    }
                    file = Some(identity(&Status::from(&m)));
                    if o.archive != b"-"
                        && fs::metadata(archive).is_ok_and(|m| Some(identity(&Status::from(&m))) == file)
                    {
                        return Err(bad("archive is the snapshot"));
                    }
                    if o.level != Some(0) {
                        let input =
                            bytes(&mut File::open(snapshot)?, m.len(), unpack::METADATA_LIMIT)?;
                        previous = Snapshot::parse(&input)?;
                    }
                }
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        && fs::metadata(snapshot.with_file_name(".")).is_ok() => {}
                Err(e) => return Err(unopened(snapshot, &e)?),
            }
        }
        let start = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid())?;
        let output = format!(
            "GNU tar-1.35-2\n{}\0{}\0",
            start.as_secs(),
            start.subsec_nanos()
        )
        .into_bytes();
        Ok(Self {
            previous,
            output,
            file,
            unread: false,
        })
    }

    // Commit only after the filter and archive writer both succeeded. A file that could not
    // be read would count as saved, so then the old snapshot stays.
    pub(crate) fn commit(self, o: &Options) -> Result<()> {
        let Some(dest) = o
            .snapshot
            .as_deref()
            .filter(|p| *p != Path::new("/dev/null"))
        else {
            return Ok(());
        };
        if self.unread {
            if o.warn("failed-read", true) {
                let name = reporting::tar_name(dest.as_os_str().as_bytes());
                let text = b": Warning: Not updated, so that the next backup takes what could not be read\n";
                io::stderr().write_all(&[b"tar: ", &name[..], text].concat())?;
            }
            return Ok(());
        }
        // Catch two different spellings of a previously absent file, too.
        if self.file.is_none() && dest.try_exists()? {
            return Err(bad("snapshot appeared during archive creation"));
        }
        let tmp = dest.with_file_name(format!(".tar-snapshot-{}", std::process::id()));
        if tmp == dest {
            return Err(bad("snapshot staging name collision"));
        }
        let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
        let kept = fs::metadata(dest).map(|m| m.permissions());
        let result = kept
            .map_or(Ok(()), |mode| file.set_permissions(mode))
            .and_then(|_| file.write_all(&self.output))
            .and_then(|_| file.sync_all())
            .and_then(|_| fs::rename(&tmp, dest));
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    // inc-list: directory members precede file bodies. Sort each directory
    // by raw name, and preserve file order within each directory.
    pub(crate) fn scan(
        &mut self,
        o: &Options,
        dest: Option<Identity>,
        writer: &mut create::Writer<'_, impl Fill>,
    ) -> Result<()> {
        let mut headers = vec![];
        // Ignore only the device part of snapshot comparisons. Keep
        // physical identities for cycle checks, output, and mount boundaries.
        let key = |id: Identity| if o.no_device { (0, id.1) } else { id };
        let by_id: BTreeMap<_, _> = self
            .previous
            .dirs
            .iter()
            .map(|(name, dir)| (key(dir.id), name))
            .collect();
        let mut inventories = vec![];
        let mut way = o.way();
        let mut budget = unpack::METADATA_LIMIT;
        for root in &o.files {
            let name = root.name();
            if root.excluded(&o.selection, name) {
                continue;
            }
            if name.is_empty() {
                if let Err(err) = writer.nameless() {
                    writer.reject(err)?;
                }
                continue;
            }
            // As in the original, a link with a slash behind it is the link.
            let m = match o.source_metadata(&root.base.join(path(selection::trim_dir(name)))) {
                Ok(m) => m,
                Err(e) => {
                    writer.reject_source(name, "stat", e)?;
                    continue;
                }
            };
            if [self.file, dest].contains(&Some(identity(&m))) {
                continue;
            }
            if !m.is_dir() {
                if self.previous.changed(&m) {
                    headers.push((root, selection::trim_dir(name).to_vec(), None))
                }
                continue;
            }
            let name = selection::trim_dir(name).to_vec();
            let mut walk = ignore::Walk::default();
            let mut dirs = vec![(name.clone(), name, None, false)];
            while let Some((name, prior, above, boundary)) = dirs.pop() {
                if boundary || !root.recursive() {
                    headers.push((root, name, None));
                    continue;
                }
                walk.parent(&name);
                #[cfg(test)]
                way::looked(&name);
                let spot = way.reach(root, &name);
                let open = |at: bu_sys::Entry| at.open_read(way.follow, true);
                let folder = spot.and_then(|spot| {
                    let folder = way.at(&spot, open)?;
                    Ok((Status::from(&folder.metadata()?), folder))
                });
                let (m, folder) = match folder {
                    Ok(folder) => folder,
                    Err(e) => {
                        writer.reject_source(&name, "open", e)?;
                        continue;
                    }
                };
                if o.selection.one_fs && above.is_some_and(|dev| dev != m.st_dev) {
                    headers.push((root, name, None));
                    continue;
                }
                let id = identity(&m);
                walk.enter(o, root, &folder, &name, id)?;
                let tag = root.marker(&o.selection, || folder.try_clone());
                let old = self
                    .previous
                    .dirs
                    .get(&prior)
                    .filter(|d| key(d.id) == key(id));
                if old.is_none() || prior != name {
                    let known = self.previous.dirs.contains_key(&name);
                    let (class, msg) = if old.is_some() {
                        let from = bu_quote::locale(OsStr::from_bytes(&prior));
                        let text = format!(": Directory has been renamed from {from}\n");
                        ("rename-directory", text)
                    } else if known {
                        ("rename-directory", ": Directory has been renamed\n".into())
                    } else {
                        ("new-directory", ": Directory is new\n".into())
                    };
                    if o.warn(class, o.verbose) {
                        let name = &reporting::tar_name(&name)[..];
                        io::stderr().write_all(&[b"tar: ", name, msg.as_bytes()].concat())?;
                    }
                }
                if let Some(tag) = tag {
                    if o.warn("cachedir", o.verbose) {
                        tag.report(&name)?;
                    }
                    if tag.keep == selection::Keep::Nothing {
                        headers.push((root, name, None));
                        continue;
                    }
                }
                let mut children = BTreeSet::new();
                let mut scratch = unpack::METADATA_LIMIT;
                let mut complete = true;
                let mut full = false;
                let read = bu_sys::visit_names(&folder, |leaf, _, _| {
                    if leaf == "." || leaf == ".." {
                        return Ok(true);
                    }
                    // Only the sorted names live for this directory's scan.
                    match scratch.checked_sub(96 + leaf.len()) {
                        Some(left) => scratch = left,
                        None => full = true,
                    }
                    children.insert(leaf.as_bytes().to_vec());
                    Ok(!full)
                });
                if full {
                    return Err(bad("incremental metadata limit exceeded"));
                }
                if let Err(e) = read {
                    writer.reject_source(&name, "read", e)?;
                    complete = false;
                }
                let mut data = vec![];
                let mut renames = vec![];
                let mut away = vec![];
                let mut subdirs = vec![];
                let previous = old.and_then(|d| d.contents.as_deref());
                let names = previous.map(dumpdir::names);
                for leaf in &children {
                    let next = join(&name, leaf);
                    if next.len() > PATH_LIMIT {
                        writer.reject_source(&next, "stat", bad("archive name too long"))?;
                        complete = false;
                        continue;
                    }
                    if root.excluded(&o.selection, &next) || walk.ignored(&next)? {
                        record(&mut data, b'N', leaf);
                        continue;
                    }
                    let at = bu_sys::Entry { parent: Some(&folder), name: path(leaf) };
                    let child = match o.look(at) {
                        Ok(child) => child,
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {
                            let text = ": File removed before we read it";
                            writer.moved(&next, "file-removed", text)?;
                            // A link that leads nowhere is still there. What was saved for it
                            // stays, and the snapshot does not count it as saved.
                            if at.status().is_ok() {
                                let start = data.len();
                                record(&mut data, b'N', leaf);
                                away.push(start..data.len());
                            }
                            continue;
                        }
                        Err(e) => {
                            writer.reject_source(&next, "stat", e)?;
                            complete = false;
                            continue;
                        }
                    };
                    let skipped = tag
                        .is_some_and(|t| t.keep != selection::Keep::Marker || t.name() != leaf)
                        || [self.file, dest].contains(&Some(identity(&child)))
                        || child.st_mode & TYPE == SOCKET;
                    if child.st_mode & TYPE == SOCKET && o.warn("file-ignored", true) {
                        let shown = &crate::reporting::tar_name(&next)[..];
                        io::stderr().write_all(&[b"tar: ", shown, b": socket ignored\n"].concat())?;
                    }
                    let cross = o.selection.one_fs && child.st_dev != m.st_dev;
                    let code = if skipped {
                        b'N'
                    } else if child.is_dir() {
                        if o.dereference {
                            walk.check_cycle(identity(&child))?;
                        }
                        let mut source = join(&prior, leaf);
                        // Only move a vanished sibling into a fresh name. For
                        // overlapping moves, store a full copy instead.
                        if old.is_some() && !self.previous.dirs.contains_key(&source) {
                            if let Some(&from) = by_id.get(&key(identity(&child))) {
                                if let Some(old_leaf) = path(from).file_name().filter(|s| {
                                    path(from).parent() == Some(path(&prior))
                                        && !children.contains(s.as_bytes())
                                }) {
                                    source = from.clone();
                                    record(&mut renames, b'R', &join(&name, old_leaf.as_bytes()));
                                    record(&mut renames, b'T', &next);
                                }
                            }
                        }
                        budget = budget
                            .checked_sub(256 + next.len() + source.len())
                            .ok_or_else(|| bad("incremental metadata limit exceeded"))?;
                        subdirs.push((next, source, Some(m.st_dev), cross));
                        b'D'
                    } else if !cross
                        && o.selection.changed(&child)
                        && (old.is_none()
                            || names
                                .as_ref()
                                .is_some_and(|s| !s.contains_key(leaf.as_slice()))
                            || self.previous.changed(&child))
                    {
                        b'Y'
                    } else {
                        b'N'
                    };
                    record(&mut data, code, leaf);
                }
                dirs.extend(subdirs.into_iter().rev());
                budget = budget
                    .checked_sub(192 + name.len() + data.len() + 1 + renames.len())
                    .ok_or_else(|| bad("incremental metadata limit exceeded"))?;
                // NFS flag 0 for local filesystems. Rename instructions
                // belong to the archive only, never to a snapshot.
                write!(
                    self.output,
                    "0\0{}\0{}\0{}\0{}\0",
                    m.st_mtime,
                    m.st_mtime_nsec,
                    id.0,
                    id.1
                )?;
                let start = self.output.len();
                self.output.extend_from_slice(&name);
                self.output.push(0);
                let mut from = 0;
                for part in away {
                    self.output.extend_from_slice(&data[from..part.start]);
                    from = part.end;
                }
                self.output.extend_from_slice(&data[from..]);
                // Replay Y records in traversal order after the sorted headers.
                // No second queue of full paths for every file is needed.
                inventories.push((root, start..self.output.len()));
                self.output.extend_from_slice(&[0, 0]);
                data.extend_from_slice(&renames);
                data.push(0);
                // A partial inventory would authorize deletion of unseen children.
                headers.push((root, name, complete.then_some(data)));
            }
        }
        // inc-cross: sort explicit operands with directory headers,
        // then emit the files found by walking those directories.
        headers.sort_by(|a, b| a.1.cmp(&b.1));
        for (root, name, data) in headers {
            let listed = name != selection::trim_dir(root.name());
            writer.incremental_member(root, &name, data, listed)?;
        }
        for (root, range) in inventories {
            let mut data = &self.output[range];
            let name = take(&mut data, 0)?;
            for (code, leaf) in dumpdir::records(data) {
                if code == b'Y' {
                    writer.incremental_member(root, &join(name, leaf), None, true)?;
                }
            }
        }
        Ok(())
    }
}

fn join(parent: &[u8], leaf: &[u8]) -> Vec<u8> {
    if parent.ends_with(b"/") {
        [parent, leaf].concat()
    } else {
        [parent, b"/", leaf].concat()
    }
}
fn record(out: &mut Vec<u8>, code: u8, name: &[u8]) {
    out.push(code);
    out.extend_from_slice(name);
    out.push(0);
}
