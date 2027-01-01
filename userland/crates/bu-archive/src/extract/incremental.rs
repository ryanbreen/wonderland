//! GNU tar, Incremental Dumps and Dumpdir. Resolve every rename operand
//! from the extraction root. Only directory descriptors are used for purge.
use super::*;
use tar::dumpdir;

pub(super) fn rename(from: &File, old: &CStr, to: &File, new: &CStr) -> Result<()> {
    entry(from, old).rename(&entry(to, new))
}

pub(super) fn children(dir: &File, budget: &mut usize) -> Result<Vec<CString>> {
    let mut names = vec![];
    let mut push = |bytes: &[u8]| -> Result<()> {
        if matches!(bytes, b"." | b"..") {
            return Ok(());
        }
        if bytes.is_empty() || bytes.contains(&b'/') {
            return Err(bad("invalid directory entry"));
        }
        // Charge storage for the name, allocation, and pending traversal.
        *budget = budget
            .checked_sub(96 + bytes.len())
            .ok_or_else(|| bad("dumpdir purge limit exceeded"))?;
        names.push(CString::new(bytes)?);
        Ok(())
    };
    #[cfg(target_os = "breenix")]
    {
        // libbreenix::fs::Dirent64 ABI and bu_sys::directory's 32 KiB
        // batch size. Charge each name before collecting another batch.
        let fd = libbreenix::types::Fd::from_raw(dir.as_raw_fd() as u64);
        let mut buffer = vec![0; 32768];
        loop {
            let len = libbreenix::fs::getdents64(fd, &mut buffer).map_err(
                |libbreenix::error::Error::Os(errno)| io::Error::from_raw_os_error(errno as i32),
            )?;
            if len == 0 {
                break;
            }
            let invalid = || bad("invalid directory record");
            let mut rows = buffer.get(..len).ok_or_else(invalid)?;
            while !rows.is_empty() {
                let size = u16::from_ne_bytes(
                    rows.get(16..18)
                        .ok_or_else(invalid)?
                        .try_into()
                        .map_err(|_| invalid())?,
                ) as usize;
                let field = rows.get(19..size).ok_or_else(invalid)?;
                let end = field.iter().position(|&b| b == 0).ok_or_else(invalid)?;
                push(&field[..end])?;
                rows = &rows[size..];
            }
        }
    }
    #[cfg(not(target_os = "breenix"))]
    bu_sys::visit_directory(directory(dir, c".", false)?, |name| {
        push(name.as_bytes())?;
        Ok(true)
    })?;
    Ok(names)
}

// Iterative postorder removal. A symlink cannot be opened as a directory,
// and unlinkat removes the leaf without resolving its target.
fn purge(parent: &File, name: CString, budget: &mut usize) -> Result<()> {
    let mut pending = vec![(Rc::new(parent.try_clone()?), name, false)];
    while let Some((parent, name, visited)) = pending.pop() {
        if !visited {
            match directory(&parent, &name, false) {
                Ok(dir) => {
                    if dir.metadata()?.dev() != parent.metadata()?.dev() {
                        return Err(bad("dumpdir crosses filesystem boundary"));
                    }
                    let dir = Rc::new(dir);
                    pending.push((parent, name, true));
                    for child in children(&dir, budget)? {
                        pending.push((dir.clone(), child, false));
                    }
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => (),
            }
        }
        unlink(&parent, &name, true)?;
    }
    Ok(())
}

/// The inventories of an archive whose names --strip-components or --transform changes. Two
/// directories can then get one name, so what stays is known only when all are there.
#[derive(Default)]
pub(super) struct Inventories {
    /// The directories that have one, by the names here.
    dirs: BTreeSet<Vec<u8>>,
    /// What the inventories list, by the names here.
    listed: BTreeSet<Vec<u8>>,
    /// Where directories were moved, from and to.
    moved: Vec<(Vec<u8>, Vec<u8>)>,
    size: usize,
}

/// The name that a member of the archive gets here. It is empty where nothing is left.
fn landing(o: &Options, given: Vec<u8>) -> Result<Vec<u8>> {
    let mut name = unpack::destination(o, &o.rewrite(given, 0)?)?;
    o.extraction.relative(&mut name);
    Ok(name)
}

fn below(dir: &[u8], leaf: &[u8]) -> Vec<u8> {
    if matches!(dir, b"" | b".") {
        return leaf.to_vec();
    }
    [dir, b"/", leaf].concat()
}

impl Root {
    fn move_directory(&self, source: &[u8], target: &[u8]) -> Result<()> {
        let (from, old) = self.parent(source, false)?;
        // The folder that it goes into can be a new one, whose own member comes later.
        let (to, new) = self.parent(target, true)?;
        // Refuse to move a symlink into a later traversal path.
        let _source = directory(&from, &old, false)?;
        self.trail.borrow_mut().clear();
        rename(&from, &old, &to, &new)
    }

    fn moves(&mut self, o: &Options, data: &[u8]) -> Result<()> {
        let mut rows = dumpdir::records(data);
        let mut temp = Vec::new();
        let resolve = |raw: &[u8]| landing(o, raw.to_vec());
        while let Some((code, name)) = rows.next() {
            if code == b'X' {
                temp = resolve(name)?;
                if !temp.is_empty() {
                    temp.push(b'/')
                }
                temp.extend_from_slice(format!(".tar-rename-{}", std::process::id()).as_bytes());
                let (parent, leaf) = self.parent(&temp, false)?;
                #[cfg(target_os = "breenix")]
                let existing = entry(&parent, &leaf).pin_nofollow();
                #[cfg(not(target_os = "breenix"))]
                let existing = entry(&parent, &leaf).status();
                match existing {
                    Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                    _ => return Err(bad("dumpdir temporary name already exists")),
                }
            } else if code == b'R' {
                let (_, target) = rows.next().ok_or_else(|| bad("missing dumpdir target"))?;
                let operand = |p: &[u8]| {
                    if p.is_empty() {
                        Ok(temp.clone())
                    } else {
                        resolve(p)
                    }
                };
                let (from, to) = (operand(name)?, operand(target)?);
                // Without the parts that --strip-components removes, neither is a name.
                if from.is_empty() && to.is_empty() {
                    continue;
                }
                self.move_directory(&from, &to)?;
                self.inventories.moved.push((from, to));
            }
        }
        Ok(())
    }

    fn listed_directory(&self, name: &[u8]) -> Result<Rc<Folder>> {
        if name == b"." {
            return Ok(self.root.clone());
        }
        self.folder(name)
    }

    /// Apply the inventory of a directory. Where --strip-components takes the whole name,
    /// the entries go where others of the destination are, so it removes nothing.
    pub(crate) fn restore(&mut self, o: &Options, e: &Entry) -> Result<()> {
        let Some(data) = &e.dumpdir else {
            return Ok(());
        };
        self.moves(o, data).map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("dumpdir rename: {}", bu_diag::file_error(&err)),
            )
        })?;
        let keep = dumpdir::names(data);
        if o.strip == 0 && o.rewrite.is_empty() {
            let dir = self.listed_directory(&e.name)?;
            return self.prune(o, &e.name, &dir, |_, leaf| keep.get(leaf).copied());
        }
        let own = landing(o, e.given.clone())?;
        let mut here = BTreeMap::new();
        for (leaf, code) in keep {
            let slash = if code == b'D' { &b"/"[..] } else { b"" };
            let name = landing(o, [selection::trim_dir(&e.given), b"/", leaf, slash].concat())?;
            // The directory can be where a link leads, with --keep-directory-symlink.
            let name = match name.strip_prefix(&own[..]) {
                Some(rest) if !own.is_empty() && rest.starts_with(b"/") => {
                    below(&e.name, &rest[1..])
                }
                _ => name,
            };
            self.inventories.size += 96 + name.len();
            if self.inventories.size > unpack::METADATA_LIMIT {
                return Err(bad("incremental metadata limit exceeded"));
            }
            here.insert(name, code);
        }
        // A file where a directory has to go makes room now, and the reverse. What no
        // inventory lists goes at the end.
        if !e.name.is_empty() {
            let dir = self.listed_directory(&e.name)?;
            self.prune(o, &e.name, &dir, |full, _| {
                Some(here.get(full).copied().unwrap_or(b'N'))
            })?;
            self.inventories.dirs.insert(e.name.clone());
        }
        self.inventories.listed.extend(here.into_keys());
        Ok(())
    }

    /// Whether the archive has something for this name, or for one below it. A directory that
    /// was made only for the changed name of a member has no member of its own.
    fn ours(&self, files: &BTreeSet<&[u8]>, listed: &BTreeSet<Vec<u8>>, name: &[u8]) -> bool {
        let start = [name, b"/"].concat();
        let below = |first: Option<&Vec<u8>>| first.is_some_and(|n| n.starts_with(&start));
        let from = || start.clone()..;
        files.contains(name)
            || self.symlinks.contains_key(name)
            || self.dirs.contains_key(name)
            || listed.contains(name)
            || files.range(&start[..]..).next().is_some_and(|n| n.starts_with(&start))
            || below(self.symlinks.range(from()).next().map(|(n, _)| n))
            || below(self.dirs.range(from()).next().map(|(n, _)| n))
            || below(listed.range(from()).next())
    }

    /// Remove what no inventory of the whole archive lists, where names were changed.
    pub(crate) fn finish_inventories(&mut self, o: &Options) -> Result<()> {
        let all = std::mem::take(&mut self.inventories);
        // Most archives have none, and then the names of the files need no order.
        if all.dirs.is_empty() {
            return Ok(());
        }
        // With a directory that moved went the files of all others with its name.
        let mixed = all.moved.iter().filter(|(from, _)| all.dirs.contains(from));
        let mixed: BTreeSet<_> = mixed.map(|(_, to)| to).collect();
        let files = std::mem::take(self.files.settled());
        let files = files.iter().map(|name| &name[..]).collect();
        for name in all.dirs.iter().filter(|name| !mixed.contains(name)) {
            let dir = self.listed_directory(name)?;
            self.prune(o, name, &dir, |full, _| {
                self.ours(&files, &all.listed, full).then_some(b'N')
            })?;
        }
        Ok(())
    }

    /// Remove the entries of a directory that have no code, or whose code is for another
    /// kind of file.
    fn prune(
        &self,
        o: &Options,
        name: &[u8],
        dir: &File,
        code: impl Fn(&[u8], &[u8]) -> Option<u8>,
    ) -> Result<()> {
        let mut budget = unpack::METADATA_LIMIT;
        for child in children(dir, &mut budget)? {
            let leaf = child.to_bytes();
            let full = below(name, leaf);
            if o.selection.excluded_for_compare_or_delete(&full) {
                continue;
            }
            // A retained name can change type between levels. Leave
            // omitted files (N) untouched, even when they are symlinks.
            let remove = match code(&full, leaf) {
                None => true,
                Some(b'N') => false,
                Some(code) => {
                    let is_dir = match directory(dir, &child, false) {
                        Ok(_) => true,
                        Err(err) if err.kind() == io::ErrorKind::NotADirectory => false,
                        #[cfg(target_os = "breenix")]
                        Err(_) => entry(dir, &child).pin_nofollow()?.metadata()?.is_dir(),
                        #[cfg(not(target_os = "breenix"))]
                        Err(_) => entry(dir, &child).status()?.is_dir(),
                    };
                    (code == b'D') != is_dir
                }
            };
            if remove {
                if o.verbose {
                    let mut out = o.messages();
                    let mut whole = match &o.extraction.top {
                        Some(top) => [top, b"/".as_slice()].concat(),
                        None => vec![],
                    };
                    whole.extend(&full);
                    let name = reporting::in_marks(&reporting::tar_name(&whole));
                    out.write_all(&[b"tar: Deleting ", &name[..], b"\n"].concat())?;
                }
                purge(dir, child, &mut budget)?;
            }
        }
        Ok(())
    }
}
