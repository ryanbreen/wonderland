//! The files that a document may name.
use std::{
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// What has no length of its own, such as a pipe or a device, may give this much, so that
/// /dev/zero does not fill the memory.
const MOST: u64 = 64 << 20;

/// Which files the requests and commands of a document can read.
#[derive(Clone, Debug, Default)]
pub enum Reach {
    /// Any: the document is the user's own.
    #[default]
    Any,
    /// Those in these folders, for a page of a stranger's that is only read. A name that
    /// leads out of them, by its folders or by a link, is refused. What such a page
    /// tells a device to do is limited too.
    Below(Vec<PathBuf>),
}

impl Reach {
    /// Whether the document may be a stranger's.
    pub fn is_strict(&self) -> bool {
        matches!(self, Self::Below(_))
    }

    /// Open a file by its path from the current folder.
    pub fn open(&self, path: &Path) -> io::Result<File> {
        let Self::Below(trees) = self else {
            return File::open(path);
        };
        regular(path)?;
        let outside = || {
            let reason = "it is outside of the page's own folders";
            io::Error::new(io::ErrorKind::PermissionDenied, reason)
        };
        let own = path.canonicalize()?;
        let inside = |tree: &PathBuf| {
            let tree = Some(tree).filter(|tree| !tree.as_os_str().is_empty());
            let tree = tree.map_or(Path::new("."), |tree| tree).canonicalize();
            tree.is_ok_and(|tree| own.starts_with(tree))
        };
        if !trees.iter().any(inside) {
            return Err(outside());
        }
        // A link can have come to its place meanwhile.
        let file = File::open(&own)?;
        let (opened, there) = (file.metadata()?, fs::symlink_metadata(&own)?);
        let same = (opened.dev(), opened.ino()) == (there.dev(), there.ino());
        if !same || own.canonicalize()? != own {
            return Err(outside());
        }
        Ok(file)
    }

    /// The path of a file that a document names: in one of `folders` or else in the
    /// current one, and for a page in one of its own.
    pub fn find(&self, name: &Path, folders: &[PathBuf]) -> PathBuf {
        let own = match self {
            Self::Any => &[][..],
            Self::Below(trees) => trees,
        };
        let mut paths = folders
            .iter()
            .chain(own)
            .filter(|_| name.is_relative())
            .map(|folder| folder.join(name));
        paths
            .find(|path| path.exists())
            .unwrap_or_else(|| name.to_owned())
    }

    /// The contents of such a file.
    pub fn read(&self, name: &Path, folders: &[PathBuf]) -> io::Result<Vec<u8>> {
        let mut file = self.open(&self.find(name, folders))?;
        let mut text = Vec::new();
        if file.metadata()?.is_file() {
            file.read_to_end(&mut text)?;
        } else if file.take(MOST + 1).read_to_end(&mut text)? as u64 > MOST {
            return Err(io::Error::other("it is too long"));
        }
        Ok(text)
    }
}

/// Refuse a file that a page names when it is not a regular one: reading a
/// terminal, a pipe, or a device such as /dev/zero may never end.
pub fn regular(path: &Path) -> io::Result<()> {
    if fs::metadata(path)?.is_file() {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "not a regular file",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_page_reads_only_what_is_in_its_folders() {
        let top = std::env::temp_dir().join(format!("bu-reach-{}", std::process::id()));
        let tree = top.join("tree");
        fs::create_dir_all(tree.join("man1")).unwrap();
        fs::write(tree.join("man1/a.1"), "mine").unwrap();
        fs::write(top.join("secret"), "theirs").unwrap();
        symlink("a.1", tree.join("man1/inside")).unwrap();
        symlink("../../secret", tree.join("man1/outside")).unwrap();
        symlink(&top, tree.join("up")).unwrap();
        let reach = Reach::Below(vec![tree.clone()]);
        let read = |name: &str| reach.read(Path::new(name), &[]).map_err(|e| e.kind());
        let refused = Err(io::ErrorKind::PermissionDenied);
        for name in ["man1/a.1", "man1/inside", "man1/../man1/a.1"] {
            assert_eq!(read(name), Ok(b"mine".to_vec()), "{name}");
        }
        for name in ["../secret", "man1/outside", "up/secret", "/etc/passwd"] {
            assert_eq!(read(name), refused, "{name}");
        }
        assert_eq!(read("/dev/null"), Err(io::ErrorKind::InvalidInput));
        fs::remove_dir_all(top).unwrap();
    }
}
