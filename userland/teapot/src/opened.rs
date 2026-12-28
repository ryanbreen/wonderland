//! Files that are opened for clients: without the links that disable_symlinks forbids, and by way
//! of the cache of open_file_cache.
use crate::{conf::Settings, recent::Recent, serve::as_path, serve::Exchange, value::Value};
use bu_sys::Entry;
use std::{
    cell::RefCell,
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::AsFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
    sync::Arc,
    time::Instant,
};

/// What disable_symlinks says.
pub struct Links {
    /// Whether only those are forbidden that lead to a file of another owner.
    pub is_by_owner: bool,
    /// The start of a path in which links are fine.
    pub from: Option<Value>,
}

/// What there is to know of a file.
#[derive(Clone, Copy, PartialEq)]
pub struct Facts {
    pub is_folder: bool,
    pub is_file: bool,
    pub is_program: bool,
    pub size: u64,
    pub modified: i64,
    nanoseconds: i64,
    id: (u64, u64),
    owner: u32,
    /// Who may read it, and when that or anything else about it changed, so that nobody gets a file
    /// that is open here once its rights are gone.
    mode: u32,
    changed: (i64, i64),
}
impl Facts {
    fn of(found: &fs::Metadata) -> Self {
        Self {
            is_folder: found.is_dir(),
            is_file: found.is_file(),
            is_program: found.mode() & 0o111 != 0,
            size: found.len(),
            modified: found.mtime(),
            nanoseconds: found.mtime_nsec(),
            id: (found.dev(), found.ino()),
            owner: found.uid(),
            mode: found.mode(),
            changed: (found.ctime(), found.ctime_nsec()),
        }
    }
    /// The same of a name that is no link, or nothing for a link.
    fn of_status(found: &bu_sys::Status) -> Option<Self> {
        let kind = found.st_mode & 0o170_000;
        (kind != 0o120_000).then_some(Self {
            is_folder: kind == 0o040_000,
            is_file: kind == 0o100_000,
            is_program: found.st_mode & 0o111 != 0,
            size: found.st_size as u64,
            modified: found.st_mtime,
            nanoseconds: found.st_mtime_nsec,
            id: (found.st_dev, found.st_ino),
            owner: found.st_uid,
            mode: found.st_mode,
            changed: (found.st_ctime, found.st_ctime_nsec),
        })
    }
}

#[derive(Clone)]
pub struct Opened {
    /// The file, if it is one, and somebody wanted it open.
    pub file: Option<Arc<File>>,
    pub facts: Facts,
    /// Whether it is read past the memory of the system: directio.
    pub is_direct: bool,
}
/// Why there is none: the call that failed, for messages, and its error.
pub struct Missing {
    pub call: &'static str,
    pub error: io::Error,
}

/// What open_file_cache keeps of a file.
pub struct Kept {
    /// The error of a file that cannot be had is the call and the number.
    found: Result<Opened, (&'static str, i32)>,
    seen: Instant,
    uses: usize,
}
pub type Cache = RefCell<Recent<Kept>>;

/// Find a file, and open it if that is asked for.
pub fn find(x: &mut Exchange, path: &[u8], opens: bool) -> Result<Opened, Missing> {
    let settings = x.settings();
    let guard = settings.disable_symlinks.as_ref().map(|links| {
        let from = links.from.as_ref().map(|from| x.expand(from));
        Guard {
            is_by_owner: links.is_by_owner,
            free: from.map_or(0, |from| ahead(path, &from)),
        }
    });
    let look = |opens: bool| look(&settings, path, guard.as_ref(), opens);
    let Some(cache) = &settings.open_file_cache else {
        return look(opens);
    };
    // Another rule for links can have another answer.
    let rule = guard.as_ref().map(|own| (own.is_by_owner, own.free));
    let name = [path, format!("\0{rule:?}").as_bytes()].concat();
    let now = Instant::now();
    let kept = cache.borrow_mut().take(&name, now);
    let uses = kept.as_ref().map_or(0, |kept| kept.uses) + 1;
    let mut kept = kept.filter(|kept| kept.found.is_ok() || settings.open_file_cache_errors);
    if let Some(known) = &mut kept {
        if now.duration_since(known.seen) >= settings.open_file_cache_valid {
            let is_same = match (&known.found, look(false)) {
                (Ok(own), Ok(new)) => own.facts == new.facts,
                (Err((_, own)), Err(new)) => Some(*own) == new.error.raw_os_error(),
                _ => false,
            };
            match is_same {
                true => known.seen = now,
                false => kept = None,
            }
        }
    }
    // The file of a name that was seen only once may not be open yet.
    let kept = kept.filter(|kept| match &kept.found {
        Ok(own) => !opens || own.file.is_some() || own.facts.is_folder,
        Err(_) => true,
    });
    let (found, seen) = match kept {
        Some(kept) => (kept.found, kept.seen),
        None => match look(opens) {
            Ok(opened) => (Ok(opened), now),
            Err(missing) => match missing.error.raw_os_error() {
                Some(number) => (Err((missing.call, number)), now),
                None => return Err(missing),
            },
        },
    };
    let result = match &found {
        Ok(opened) => Ok(opened.clone()),
        Err((call, number)) => Err(Missing {
            call,
            error: io::Error::from_raw_os_error(*number),
        }),
    };
    if found.is_ok() || settings.open_file_cache_errors {
        let found = found.map(|mut opened| {
            opened
                .file
                .take_if(|_| uses < settings.open_file_cache_min_uses);
            opened
        });
        let kept = Kept { found, seen, uses };
        cache.borrow_mut().put(&name, kept, now);
    }
    result
}

/// Look at a file itself, and not at what is known of it.
fn look(
    settings: &Settings,
    path: &[u8],
    guard: Option<&Guard>,
    opens: bool,
) -> Result<Opened, Missing> {
    let (call, found) = match (guard, opens) {
        (Some(guard), _) => ("openat()", guard.open(path, opens)),
        (None, true) => ("open()", open(path)),
        (None, false) => {
            let found = fs::metadata(as_path(path));
            ("stat()", found.map(|found| (None, Facts::of(&found))))
        }
    };
    let (file, facts) = found.map_err(|error| Missing { call, error })?;
    let file = file.filter(|_| facts.is_file);
    let is_large = settings.directio.is_some_and(|size| facts.size >= size);
    let is_direct = match &file {
        Some(file) if is_large => set_direct(file, true).is_ok(),
        _ => false,
    };
    if let Some(file) = file.as_ref().filter(|_| settings.read_ahead > 0) {
        use std::os::fd::AsRawFd;
        const SEQUENTIAL: i32 = 2;
        // The system knows best how far that is.
        let _ = bu_sys::util::advise(file.as_raw_fd(), 0, 0, SEQUENTIAL);
    }
    Ok(Opened {
        file: file.map(Arc::new),
        facts,
        is_direct,
    })
}
/// Open a file for reading. One that is a pipe does not hold the server up.
fn open(path: &[u8]) -> io::Result<(Option<File>, Facts)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
        .open(as_path(path))?;
    let facts = Facts::of(&file.metadata()?);
    Ok((Some(file), facts))
}
/// Let what is read from a file not go through the memory of the system, or let it again.
pub fn set_direct(file: &File, is_on: bool) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        let bit = bu_sys::OpenFlags::DIRECT as i32;
        let (set, clear) = if is_on { (bit, 0) } else { (0, bit) };
        bu_sys::change_status(file.as_fd(), set, clear).map(drop)
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (file.as_fd(), is_on);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Which links a path may have.
struct Guard {
    is_by_owner: bool,
    /// How much of the path is not looked at.
    free: usize,
}
/// How much of a path is that of FROM, if that is a folder that the path is in.
fn ahead(path: &[u8], from: &[u8]) -> usize {
    let is_in = path.starts_with(from)
        && (from.ends_with(b"/") || matches!(path.get(from.len()), None | Some(b'/')));
    if is_in {
        from.len()
    } else {
        0
    }
}
impl Guard {
    /// Go down to a file, one name after the other, so that no link takes the place of a folder
    /// that was looked at.
    fn open(&self, path: &[u8], opens: bool) -> io::Result<(Option<File>, Facts)> {
        let (start, rest) = path.split_at(self.free);
        let start: &[u8] = match start {
            b"" if rest.starts_with(b"/") => b"/",
            b"" => b".",
            start => start,
        };
        let mut folder = entry(None, start).pin_directory()?;
        let mut names = rest
            .split(|byte| *byte == b'/')
            .filter(|name| !name.is_empty())
            .peekable();
        while let Some(name) = names.next() {
            let own = entry(Some(&folder), name);
            if names.peek().is_none() && !path.ends_with(b"/") {
                return self.last(&own, opens);
            }
            folder = match self.is_by_owner {
                false => own.pin_directory_nofollow()?,
                true => {
                    let found = own.pin_directory()?;
                    self.check(&own, &Facts::of(&found.metadata()?))?;
                    found
                }
            };
        }
        let facts = Facts::of(&folder.metadata()?);
        Ok((None, facts))
    }
    fn last(&self, own: &Entry<'_>, opens: bool) -> io::Result<(Option<File>, Facts)> {
        if !opens {
            if let Some(facts) = Facts::of_status(&own.status()?) {
                return Ok((None, facts));
            }
        }
        let file = own.open_read(self.is_by_owner, false)?;
        let facts = Facts::of(&file.metadata()?);
        if self.is_by_owner {
            self.check(own, &facts)?;
        }
        Ok((Some(file), facts))
    }
    /// Whether a name leads to a file of its own owner. Whatever is there now that is not the file
    /// itself counts as a link.
    fn check(&self, own: &Entry<'_>, found: &Facts) -> io::Result<()> {
        let status = own.status()?;
        let is_itself = (status.st_dev, status.st_ino) == found.id;
        match is_itself || status.st_uid == found.owner {
            true => Ok(()),
            false => Err(io::Error::from_raw_os_error(LOOP)),
        }
    }
}
/// ELOOP.
pub const LOOP: i32 = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
    62
} else {
    40
};
fn entry<'a>(parent: Option<&'a File>, name: &'a [u8]) -> Entry<'a> {
    let name: &Path = as_path(name);
    Entry { parent, name }
}

#[test]
fn links_in_a_path() {
    use std::os::unix::fs::symlink;
    let top = std::env::temp_dir().join(format!("teapot-links-{}", std::process::id()));
    fs::create_dir_all(top.join("real/in")).unwrap();
    // The folder for temporary files can lie behind a link itself.
    let top = top.canonicalize().unwrap();
    fs::write(top.join("real/in/file"), "text").unwrap();
    symlink("file", top.join("real/in/link")).unwrap();
    symlink("real", top.join("other")).unwrap();
    let open = |is_by_owner, free: &str, path: &str, opens| {
        let bytes = |path: &str| [top.as_os_str().as_encoded_bytes(), path.as_bytes()].concat();
        let path = bytes(path);
        let free = ahead(&path, &bytes(free));
        let guard = Guard { is_by_owner, free };
        let found = guard.open(&path, opens);
        found
            .map(|(_, facts)| facts.size)
            .map_err(|error| error.raw_os_error())
    };
    for opens in [false, true] {
        assert_eq!(open(false, "", "/real/in/file", opens), Ok(4));
        assert_eq!(open(false, "", "/real/in/link", opens), Err(Some(LOOP)));
        assert!(open(false, "", "/other/in/file", opens).is_err());
        assert_eq!(open(false, "/other", "/other/in/file", opens), Ok(4));
        assert!(open(false, "/oth", "/other/in/file", opens).is_err());
        assert_eq!(open(true, "", "/other/in/link", opens), Ok(4));
    }
    fs::remove_dir_all(&top).unwrap();
}
/// A file whose rights are taken away is another one for the cache.
#[test]
fn rights_that_change() {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::temp_dir().join(format!("teapot-rights-{}", std::process::id()));
    fs::write(&path, "text").unwrap();
    let facts = || Facts::of(&fs::metadata(&path).unwrap());
    let first = facts();
    assert!(first == facts());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o200)).unwrap();
    assert!(first != facts());
    fs::remove_file(&path).unwrap();
}
