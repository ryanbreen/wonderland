//! The files that -d puts on a new filesystem: what a folder holds, read before the
//! disk is changed.
use super::*;
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::Metadata,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{FileExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

/// What a file is, apart from its name.
pub(super) enum What {
    /// How long it is.
    File(usize),
    Folder(Vec<Item>),
    Link(Vec<u8>),
    /// Its type in the mode, and the number of a device.
    Node(usize, (u64, u64)),
}
/// What tells a file from others that get its name: the device, the number of its inode,
/// and its owner, because a number is given again.
pub(super) type Id = (u64, u64, u32);
/// The number for the start of the name, the rest of the name, and the value.
type Attribute = (u8, Vec<u8>, Vec<u8>);
pub(super) struct Item {
    pub name: Vec<u8>,
    pub path: PathBuf,
    pub id: Id,
    pub what: What,
    pub permissions: usize,
    pub owner: (u32, u32),
    /// When it was read, changed, and changed in its inode.
    pub times: [i64; 3],
    /// In the order of the source.
    pub attributes: Vec<Attribute>,
    /// What several names in the source can share.
    pub shared: Option<(u64, u64)>,
}
/// A folder whose files go on a new filesystem.
pub struct Source {
    pub(super) items: Vec<Item>,
    /// Whether the extended attributes of the files stay behind.
    pub plain: bool,
}
/// A file whose contents are read again, after its folder was.
pub(super) struct Original {
    pub path: PathBuf,
    pub id: Id,
    /// How long it is.
    pub len: usize,
}

/// An error, with the file that it is about.
fn about(path: &Path, e: &Error) -> Error {
    let text = format!("{}: {}", path.display(), bu_diag::file_error(e));
    Error::new(e.kind(), text)
}

/// Refuse an open file that is not the one that had its name when its folder was read.
fn same(path: &Path, meta: &Metadata, id: Id) -> Result<()> {
    if (meta.dev(), meta.ino(), meta.uid()) == id {
        return Ok(());
    }
    Err(replaced(path))
}
fn replaced(path: &Path) -> Error {
    let text = "the file was replaced since its folder was read";
    Error::other(format!("{}: {text}", path.display()))
}
impl Original {
    /// Open it, and nothing else. By now its name, or that of a folder above it, can be a
    /// link to what only root may read, and the copy would have the owner and the
    /// permissions of the first file.
    pub fn open(&self) -> Result<File> {
        let failed = |e| about(&self.path, &e);
        let entry = bu_sys::Entry {
            parent: None,
            name: &self.path,
        };
        let file = entry
            .open_read_nofollow()
            .map_err(|e| match e.raw_os_error() {
                Some(bu_sys::errno::ELOOP) => replaced(&self.path),
                _ => failed(e),
            })?;
        let meta = file.metadata().map_err(failed)?;
        same(&self.path, &meta, self.id)?;
        // The number of a file that is gone can be that of a pipe.
        if !meta.is_file() {
            return Err(replaced(&self.path));
        }
        Ok(file)
    }
}

impl Source {
    /// Read a folder. The image itself, by its device and its inode, cannot be in it.
    pub fn read(folder: &Path, attributes: bool, image: Option<(u64, u64)>) -> Result<Self> {
        let mut reader = Reader {
            attributes,
            image,
            seen: HashSet::new(),
        };
        Ok(Self {
            items: reader.folder(folder, None)?,
            plain: !attributes,
        })
    }
}

struct Reader {
    attributes: bool,
    image: Option<(u64, u64)>,
    /// The folders that lead to this one, which a mount can bring back.
    seen: HashSet<Id>,
}
impl Reader {
    /// What a folder holds. One that was found in another has to be the same still.
    fn folder(&mut self, path: &Path, id: Option<Id>) -> Result<Vec<Item>> {
        let failed = |e| about(path, &e);
        let entry = bu_sys::Entry {
            parent: None,
            name: path,
        };
        let folder = match id {
            None => entry.open_read(true, true).map_err(failed)?,
            Some(id) => {
                let folder = entry.open_directory().map_err(failed)?;
                same(path, &folder.metadata().map_err(failed)?, id)?;
                folder
            }
        };
        let mut names = bu_sys::directory_names(&folder).map_err(failed)?;
        names.sort_unstable();
        let items = names
            .into_iter()
            .map(|name| self.item(&folder, path.join(&name), name.into_vec()));
        let mut items = items.collect::<Result<Vec<_>>>()?;
        // One folder is open at a time, however deep they are.
        drop(folder);
        for item in &mut items {
            if let What::Folder(held) = &mut item.what {
                if !self.seen.insert(item.id) {
                    let text = format!("{}: the folder holds itself", item.path.display());
                    return Err(Error::other(text));
                }
                *held = self.folder(&item.path, Some(item.id))?;
                self.seen.remove(&item.id);
            }
        }
        Ok(items)
    }
    /// What an open folder has by a name. What a folder holds comes later.
    fn item(&mut self, folder: &File, path: PathBuf, name: Vec<u8>) -> Result<Item> {
        let failed = |e| about(&path, &e);
        let entry = bu_sys::Entry {
            parent: Some(folder),
            name: Path::new(OsStr::from_bytes(&name)),
        };
        let meta = entry.status().map_err(failed)?;
        let id = (meta.st_dev, meta.st_ino);
        if self.image == Some(id) {
            let text = format!("{}: the image cannot hold itself", path.display());
            return Err(Error::other(text));
        }
        let mode = meta.st_mode as usize;
        let what = match mode & 0o170000 {
            0o100000 => What::File(meta.st_size as usize),
            0o040000 => What::Folder(Vec::new()),
            0o120000 => {
                // No system has longer ones.
                let mut target = entry.read_link(4096).map_err(failed)?;
                target.shrink_to_fit();
                What::Link(target)
            }
            kind @ (0o020000 | 0o060000) => What::Node(kind, device_number(meta.st_rdev)),
            kind => What::Node(kind, (0, 0)),
        };
        let attributes = if self.attributes {
            attributes(&path).map_err(failed)?
        } else {
            Vec::new()
        };
        Ok(Item {
            shared: (meta.st_nlink > 1 && !meta.is_dir()).then_some(id),
            name,
            id: (meta.st_dev, meta.st_ino, meta.st_uid),
            what,
            permissions: mode & 0o7777,
            owner: (meta.st_uid, meta.st_gid),
            times: [meta.st_atime, meta.st_mtime, meta.st_ctime],
            attributes,
            path,
        })
    }
}

/// The major and the minor number of a device.
fn device_number(n: u64) -> (u64, u64) {
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    return (bu_sys::device::major(n), bu_sys::device::minor(n));
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    (n >> 8 & 0xfff, n & 255 | n >> 12 & 0xffff_ff00)
}

/// The attributes of a file that have a place on ext4. Those of other systems have
/// names without one, and stay behind.
fn attributes(path: &Path) -> Result<Vec<Attribute>> {
    use bu_sys::xattr::path as xattr;
    let mut names = vec![0; 65536];
    let len = match xattr::list(path, true, &mut names) {
        Ok(len) => len,
        Err(e) if e.kind() == io::ErrorKind::Unsupported => 0,
        Err(e) => return Err(e),
    };
    let mut found = Vec::new();
    for full in names[..len]
        .split(|&b| b == 0)
        .filter(|name| !name.is_empty())
    {
        let Some((number, name)) = numbered(full) else {
            continue;
        };
        let mut value = vec![0; 65536];
        let len = xattr::get(path, true, full, &mut value)?;
        value.truncate(len);
        if matches!(number, 2 | 3) {
            value = access_list(&value).ok_or_else(|| {
                Error::other(format!(
                    "invalid attribute {}",
                    String::from_utf8_lossy(full)
                ))
            })?;
        }
        found.push((number, name.to_vec(), value));
    }
    Ok(found)
}
/// The number that ext4 has for the start of a name, by its documentation.
fn numbered(name: &[u8]) -> Option<(u8, &[u8])> {
    let known: [(&[u8], u8); 6] = [
        (b"system.posix_acl_access", 2),
        (b"system.posix_acl_default", 3),
        (b"user.", 1),
        (b"trusted.", 4),
        (b"security.", 6),
        (b"system.", 7),
    ];
    known
        .into_iter()
        .find_map(|(start, number)| Some((number, name.strip_prefix(start)?)))
        .filter(|(number, rest)| rest.is_empty() == matches!(number, 2 | 3))
}
/// An access control list as ext4 has it, where only the entries of a named user or
/// group have a number, from that of the system.
fn access_list(list: &[u8]) -> Option<Vec<u8>> {
    if list.len() < 4 || long(list, 0) != 2 || (list.len() - 4) % 8 != 0 {
        return None;
    }
    let mut short = 1u32.to_le_bytes().to_vec();
    for entry in list[4..].chunks_exact(8) {
        let named = matches!(word(entry, 0), 2 | 8);
        short.extend_from_slice(&entry[..if named { 8 } else { 4 }]);
    }
    Some(short)
}

/// Which blocks of a file hold more than zeros, as runs. The others can be holes. If the
/// file got shorter since its folder was read, it is taken as it is now.
pub(super) fn runs(from: &mut Original, size: usize) -> Result<Vec<Range<usize>>> {
    let file = from.open()?;
    let failed = |e| about(&from.path, &e);
    let mut buffer = vec![0; (1 << 20).max(size)];
    let mut runs: Vec<Range<usize>> = Vec::new();
    let mut at = 0;
    loop {
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        match bu_sys::seek_extent(&file, at as u64, false) {
            Ok(None) => break,
            Ok(Some(next)) => at = at.max(next as usize / size * size),
            Err(_) => {}
        }
        let len = fill(&file, &mut buffer, at).map_err(failed)?;
        if len == 0 {
            break;
        }
        for (i, block) in buffer[..len].chunks(size).enumerate() {
            if block.iter().all(|&b| b == 0) {
                continue;
            }
            let n = at / size + i;
            match runs.last_mut() {
                Some(run) if run.end == n => run.end += 1,
                _ => runs.push(n..n + 1),
            }
        }
        at += len;
        if len < buffer.len() {
            break;
        }
    }
    let now = file.metadata().map_err(failed)?.len() as usize;
    from.len = from.len.min(now);
    Ok(runs)
}
/// Read as much as there is, up to the size of the buffer.
pub(super) fn fill(file: &File, buffer: &mut [u8], at: usize) -> Result<usize> {
    let mut len = 0;
    while len < buffer.len() {
        match file.read_at(&mut buffer[len..], (at + len) as u64) {
            Ok(0) => break,
            Ok(more) => len += more,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    fn plan(restrict: usize) -> Plan<'static> {
        let format = Format {
            blocks: 4096,
            restrict,
            ..Format::default()
        };
        format.plan().unwrap()
    }
    fn failure(result: Result<impl Sized>) -> String {
        result.err().unwrap().to_string()
    }

    #[test]
    fn a_file_that_is_another_by_now_is_not_copied() {
        let top = std::env::temp_dir().join(format!("bu-ext2-swapped-{}", std::process::id()));
        let (folder, secret) = (top.join("folder"), top.join("secret"));
        for folder in [folder.join("deep"), secret.clone()] {
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("x"), "x").unwrap();
        }
        let (x, deep) = (folder.join("x"), folder.join("deep"));
        fs::write(&x, "mine").unwrap();
        let replaced = "the file was replaced since its folder was read";
        // Before its place is laid out, and before it is written.
        let source = Source::read(&folder, false, None).unwrap();
        let mut laid = plan(0);
        laid.fill(&source).unwrap();
        fs::remove_file(&x).unwrap();
        symlink(secret.join("x"), &x).unwrap();
        let text = format!("{}: {replaced}", x.display());
        assert_eq!(failure(plan(0).fill(&source)), text);
        let mut image = fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(top.join("image"))
            .unwrap();
        image.set_len(4 << 20).unwrap();
        assert_eq!(failure(laid.write(Ground::fresh(&mut image))), text);
        // A folder above it, for what was read already and for what is yet to be.
        fs::remove_file(&x).unwrap();
        let source = Source::read(&folder, false, None).unwrap();
        let id = source.items[0].id;
        fs::rename(&deep, top.join("old")).unwrap();
        symlink(&secret, &deep).unwrap();
        let text = format!("{}: {replaced}", deep.join("x").display());
        assert_eq!(failure(plan(0).fill(&source)), text);
        let mut reader = Reader {
            attributes: false,
            image: None,
            seen: HashSet::new(),
        };
        assert!(reader.folder(&deep, Some(id)).is_err());
        fs::remove_file(&deep).unwrap();
        fs::create_dir(&deep).unwrap();
        let text = format!("{}: {replaced}", deep.display());
        assert_eq!(failure(reader.folder(&deep, Some(id))), text);
        fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn files_are_taken_as_they_are_or_not_at_all() {
        let folder = std::env::temp_dir().join(format!("bu-ext2-taken-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("x"), "a line").unwrap();
        let source = Source::read(&folder, false, None).unwrap();
        fs::write(folder.join("x"), "").unwrap();
        let mut empty = plan(0);
        empty.fill(&source).unwrap();
        let last = empty.last_inode;
        let inode = empty.inodes.iter().find(|inode| inode.number == last);
        let mut inode = inode.unwrap().bytes.clone();
        assert_eq!((long(&inode, 4), sectors(&inode)), (0, 0));
        // More than 2 TiB, in sectors of 512 bytes.
        let (item, most) = (&source.items[0], 1 << 31);
        assert!(empty.count(&mut inode, item, most).is_err());
        let huge = plan(HUGE_FILE);
        huge.count(&mut inode, item, most + 1).unwrap();
        assert_eq!((long(&inode, 28), word(&inode, 116)), (2, 1));
        // The new filesystem has a folder of this name.
        fs::rename(folder.join("x"), folder.join("lost+found")).unwrap();
        let source = Source::read(&folder, false, None).unwrap();
        assert!(plan(0).fill(&source).is_err());
        fs::remove_dir_all(folder).unwrap();
    }
}
