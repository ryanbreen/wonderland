//! The files that may be served, and how a name leads to one of them.
use super::wire::Stop;
use bu_sys::Entry;
use std::{
    fs::File,
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf},
};

pub(super) struct Exports {
    /// Each folder under its name on the command line. With --secure there is one, "/".
    pub directories: Vec<(PathBuf, File)>,
    pub secure: bool,
    pub create: bool,
    /// Ask only for what the system allows the user of --user.
    pub permissive: bool,
}

/// As many links as Linux follows in one name (path_resolution(7)).
const LINKS: usize = 40;

fn refused(e: io::Error) -> Stop {
    match e.kind() {
        io::ErrorKind::NotFound => Stop::tell(1, "File not found"),
        _ => Stop::Tell(0, bu_diag::file_error(&e).into_bytes()),
    }
}

fn outside() -> Stop {
    Stop::tell(2, "Forbidden directory")
}

impl Exports {
    /// Open a file for a download or an upload.
    pub fn open(&self, name: &[u8], write: bool) -> Result<File, Stop> {
        // A rule can leave nothing of a name.
        if name.is_empty() {
            return Err(Stop::tell(1, "File not found"));
        }
        let path = Path::new(std::ffi::OsStr::from_bytes(name));
        if !self.secure && path.components().any(|c| c == Component::ParentDir) {
            return Err(Stop::tell(2, "Reverse path not allowed"));
        }
        let mut result = Err(outside());
        for (at, (prefix, _)) in self.directories.iter().enumerate() {
            let relative = match path.strip_prefix(prefix) {
                Ok(tail) => tail,
                Err(_) if path.is_relative() => path,
                Err(_) => continue,
            };
            // A slash at the end asks for a folder, which strip_prefix forgets.
            let mut relative = relative.as_os_str().as_bytes().to_vec();
            if name.ends_with(b"/") {
                relative.push(b'/');
            }
            result = self.walk(at, &relative, write);
            // The next folder may have it.
            if !matches!(result, Err(Stop::Tell(1, _))) {
                break;
            }
        }
        result
    }

    /// Follow a name from the folder with this number. Each part is opened from the one
    /// before it, so that nobody can lead the way out by changing a part meanwhile. A link
    /// is followed as long as it stays in the folders that are served.
    fn walk(&self, mut home: usize, name: &[u8], write: bool) -> Result<File, Stop> {
        let split = |name: &[u8]| -> Vec<Vec<u8>> {
            name.split(|b| *b == b'/')
                .rev()
                .map(<[u8]>::to_vec)
                .collect()
        };
        let mut left = split(name);
        // The folders below that of `home` on the way here.
        let mut way: Vec<File> = Vec::new();
        let mut links = 0;
        while let Some(part) = left.pop() {
            match &part[..] {
                b"" | b"." => continue,
                b".." => {
                    if way.pop().is_none() && !self.secure {
                        return Err(outside());
                    }
                    continue;
                }
                _ => {}
            }
            let entry = Entry {
                parent: Some(way.last().unwrap_or(&self.directories[home].1)),
                name: Path::new(std::ffi::OsStr::from_bytes(&part)),
            };
            let error = if left.is_empty() {
                match self.file(&entry, write) {
                    Ok((file, true)) => return Ok(file),
                    Ok((file, false)) => return self.check(file, write),
                    Err(e) => e,
                }
            } else {
                match entry.pin_directory_nofollow() {
                    Ok(folder) => {
                        way.push(folder);
                        continue;
                    }
                    Err(e) => e,
                }
            };
            // PATH_MAX of Linux.
            let Ok(target) = entry.read_link(4096) else {
                return Err(refused(error));
            };
            links += 1;
            if links > LINKS {
                return Err(Stop::tell(0, "Too many levels of symbolic links"));
            }
            let mut target = &target[..];
            if target.starts_with(b"/") {
                way.clear();
                let path = Path::new(std::ffi::OsStr::from_bytes(target));
                let found = self
                    .directories
                    .iter()
                    .enumerate()
                    .find_map(|(at, (prefix, _))| {
                        // A folder that the command line names from its own place has no such name.
                        let tail = path.strip_prefix(prefix).ok()?;
                        Some((at, tail.as_os_str().as_bytes()))
                    });
                (home, target) = found.ok_or_else(outside)?;
            }
            left.extend(split(target));
        }
        Err(Stop::tell(0, "Is a directory"))
    }

    /// The file, and whether it was made here.
    fn file(&self, entry: &Entry<'_>, write: bool) -> io::Result<(File, bool)> {
        if !write {
            return entry.open_read_nofollow().map(|file| (file, false));
        }
        match entry.open_write_nofollow() {
            Err(e) if self.create && e.kind() == io::ErrorKind::NotFound => {
                entry.create_new(0o666).map(|file| (file, true))
            }
            other => other.map(|file| (file, false)),
        }
    }

    fn check(&self, file: File, write: bool) -> Result<File, Stop> {
        let stat = file.metadata().map_err(refused)?;
        if stat.is_dir() {
            return Err(Stop::tell(0, "Is a directory"));
        }
        if !stat.is_file() {
            return Err(Stop::tell(2, "Access violation"));
        }
        let (needed, what) = if write {
            (0o002, "write")
        } else {
            (0o004, "read")
        };
        if !self.permissive && stat.mode() & needed == 0 {
            let text = format!("File must have global {what} permissions");
            return Err(Stop::Tell(2, text.into_bytes()));
        }
        Ok(file)
    }
}
