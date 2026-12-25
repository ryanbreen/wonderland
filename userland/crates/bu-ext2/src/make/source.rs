//! The files that -d puts on a new filesystem: what a folder holds, read before the
//! disk is changed.
use super::*;
use std::{
    collections::HashSet,
    fs::{self, Metadata},
    os::unix::{
        ffi::OsStringExt,
        fs::{FileExt, FileTypeExt, MetadataExt},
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
/// The number for the start of the name, the rest of the name, and the value.
type Attribute = (u8, Vec<u8>, Vec<u8>);
pub(super) struct Item {
    pub name: Vec<u8>,
    pub path: PathBuf,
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
}

/// An error, with the file that it is about.
fn about(path: &Path, e: &Error) -> Error {
    let text = format!("{}: {}", path.display(), bu_diag::file_error(e));
    Error::new(e.kind(), text)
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
            items: reader.folder(folder)?,
        })
    }
}

struct Reader {
    attributes: bool,
    image: Option<(u64, u64)>,
    /// The folders that lead to this one, which a mount can bring back.
    seen: HashSet<(u64, u64)>,
}
impl Reader {
    fn folder(&mut self, path: &Path) -> Result<Vec<Item>> {
        let failed = |e| about(path, &e);
        let mut names = Vec::new();
        for entry in fs::read_dir(path).map_err(failed)? {
            names.push(entry.map_err(failed)?.file_name());
        }
        names.sort_unstable();
        names
            .into_iter()
            .map(|name| self.item(path.join(&name), name.into_vec()))
            .collect()
    }
    fn item(&mut self, path: PathBuf, name: Vec<u8>) -> Result<Item> {
        let failed = |e| about(&path, &e);
        let meta = fs::symlink_metadata(&path).map_err(failed)?;
        let id = (meta.dev(), meta.ino());
        if self.image == Some(id) {
            let text = format!("{}: the image cannot hold itself", path.display());
            return Err(Error::other(text));
        }
        let kind = meta.file_type();
        let mode = meta.mode() as usize;
        let what = if kind.is_file() {
            What::File(meta.len() as usize)
        } else if kind.is_dir() {
            if !self.seen.insert(id) {
                let text = format!("{}: the folder holds itself", path.display());
                return Err(Error::other(text));
            }
            let items = self.folder(&path)?;
            self.seen.remove(&id);
            What::Folder(items)
        } else if kind.is_symlink() {
            What::Link(
                fs::read_link(&path)
                    .map_err(failed)?
                    .into_os_string()
                    .into_vec(),
            )
        } else {
            let device = kind.is_block_device() || kind.is_char_device();
            What::Node(
                mode & 0o170000,
                if device { device_number(&meta) } else { (0, 0) },
            )
        };
        let attributes = if self.attributes {
            attributes(&path).map_err(failed)?
        } else {
            Vec::new()
        };
        Ok(Item {
            name,
            what,
            permissions: mode & 0o7777,
            owner: (meta.uid(), meta.gid()),
            times: [meta.atime(), meta.mtime(), meta.ctime()],
            attributes,
            shared: (meta.nlink() > 1 && !kind.is_dir()).then_some(id),
            path,
        })
    }
}

/// The major and the minor number of a device.
fn device_number(meta: &Metadata) -> (u64, u64) {
    let n = meta.rdev();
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

/// Which blocks of a file hold more than zeros, as runs. The others can be holes.
pub(super) fn runs(path: &Path, size: usize) -> Result<Vec<Range<usize>>> {
    let failed = |e| about(path, &e);
    let file = File::open(path).map_err(failed)?;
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
