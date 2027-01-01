//! Files whose path is longer than the system takes in one call, which is 4,096 bytes on Linux.
//!
//! Each function makes the usual call first. Only when that fails because of the length does it
//! open the folders on the way, a part of the path at a time, and ask from the last one.
use bu_sys::Entry;
use std::{
    fs::{self, File, Metadata},
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// The longest part that is given to the system. PATH_MAX, with the byte that ends a path, is 1,024
/// on macOS and FreeBSD, and 4,096 elsewhere.
const PART: usize = 1023;

/// The rest of a path, and the folder from which it leads to the file.
pub(crate) struct Far<'a> {
    pub folder: File,
    pub rest: &'a Path,
}
impl<'a> Far<'a> {
    /// None if one call takes the path, or if it leads nowhere.
    pub fn of(path: &'a Path) -> Option<Self> {
        (path.as_os_str().len() > PART).then(|| Self::new(path))?.ok()
    }
    fn new(path: &'a Path) -> io::Result<Self> {
        let too_long = || io::Error::from(io::ErrorKind::InvalidFilename);
        let mut rest = path.as_os_str().as_bytes();
        let mut folder: Option<File> = None;
        while rest.len() > PART {
            let end = rest[..PART].iter().rposition(|&b| b == b'/').ok_or_else(too_long)? + 1;
            let (part, after) = rest.split_at(end);
            folder = Some(Entry { parent: folder.as_ref(), name: name(part) }.pin_directory()?);
            let next = after.iter().position(|&b| b != b'/');
            rest = next.map_or(b".", |next| &after[next..]);
        }
        let folder = folder.ok_or_else(too_long)?;
        Ok(Self { folder, rest: name(rest) })
    }
    fn entry(&self) -> Entry<'_> {
        Entry { parent: Some(&self.folder), name: self.rest }
    }
}
fn name(path: &[u8]) -> &Path {
    Path::new(std::ffi::OsStr::from_bytes(path))
}

/// Make a call with the whole path, or if that is too long, with the rest of it from a folder.
pub fn at<T>(path: &Path, call: impl Fn(Entry<'_>) -> io::Result<T>) -> io::Result<T> {
    otherwise(path, call(Entry { parent: None, name: path }), call)
}
fn otherwise<T>(path: &Path, done: io::Result<T>, call: impl Fn(Entry<'_>) -> io::Result<T>) -> io::Result<T> {
    match done {
        Err(e) if e.kind() == io::ErrorKind::InvalidFilename && path.as_os_str().len() > PART => {
            // What is wrong with a name inside the path is an error of its own.
            call(Far::new(path)?.entry())
        }
        done => done,
    }
}

/// macOS and FreeBSD refuse the longer paths here, because std has no other way to this record.
pub fn metadata(path: &Path) -> io::Result<Metadata> {
    otherwise(path, fs::metadata(path), |entry| status(entry, true))
}
pub fn symlink_metadata(path: &Path) -> io::Result<Metadata> {
    otherwise(path, fs::symlink_metadata(path), |entry| status(entry, false))
}
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn status(entry: Entry<'_>, follow: bool) -> io::Result<Metadata> {
    entry.pin(follow, false)?.metadata()
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
fn status(_: Entry<'_>, _: bool) -> io::Result<Metadata> {
    Err(io::ErrorKind::InvalidFilename.into())
}
pub fn read_link(path: &Path) -> io::Result<PathBuf> {
    // No link is longer than what the system takes.
    otherwise(path, fs::read_link(path), |entry| {
        let target = entry.read_link(1 << 16)?;
        Ok(name(&target).into())
    })
}
/// Whether the path leads to a folder.
pub fn is_dir(path: &Path) -> bool {
    if path.as_os_str().len() <= PART {
        return path.is_dir();
    }
    at(path, |entry| entry.pin_directory()).is_ok()
}

#[test]
fn a_path_of_any_length() -> io::Result<()> {
    let root = std::env::temp_dir().join(format!("walk-far-{}", std::process::id()));
    fs::create_dir(&root)?;
    let result = (|| {
        let mut path = root.clone();
        for level in 0..30 {
            path.push(format!("{level:0>200}"));
            at(&path, |entry| entry.create_directory(0o755))?;
            assert!(is_dir(&path), "{level}");
        }
        if cfg!(not(target_os = "linux")) {
            return Ok(());
        }
        let file = path.join("file");
        drop(at(&file, |entry| entry.create_new(0o600))?);
        assert!(symlink_metadata(&file)?.is_file() && !is_dir(&file));
        let link = path.join("link");
        at(&link, |entry| entry.symlink("file".as_ref()))?;
        assert!(symlink_metadata(&link)?.is_symlink() && metadata(&link)?.is_file());
        assert_eq!(read_link(&link)?, Path::new("file"));
        let absent = symlink_metadata(&path.join("absent")).unwrap_err();
        assert_eq!(absent.kind(), io::ErrorKind::NotFound);
        let long = symlink_metadata(&path.join("n".repeat(300))).unwrap_err();
        assert_eq!(long.kind(), io::ErrorKind::InvalidFilename);
        // A walk sees all of it, and more slashes lead to the same place.
        let (mut folders, mut files) = (0, 0);
        crate::walk(&crate::Disk, &root, Default::default(), |_, event| match event {
            Ok(crate::Event::Enter) => folders += 1,
            Ok(crate::Event::Leaf(_)) => files += 1,
            Ok(_) => (),
            Err(e) => panic!("{e}"),
        });
        assert_eq!((folders, files), (31, 2));
        let slashes = format!("{}{}", root.display(), "/".repeat(5000));
        assert!(is_dir(Path::new(&slashes)));
        Ok(())
    })();
    // The library's own way takes each folder by its name in the one above.
    fs::remove_dir_all(&root)?;
    result
}
