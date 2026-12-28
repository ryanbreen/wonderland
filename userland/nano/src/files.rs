//! What nano keeps beside the texts: backups, lock files, and its two logs.
//! The names and layouts are from nano(1), and from the files that the
//! pinned nano 8.4 wrote.
use super::*;
use bu_sys::accounts::Table;

/// The directory that -o keeps to does not hold a path.
pub(super) fn allowed(path: &Path, o: &Config, read: bool) -> io::Result<()> {
    let Some(dir) = &o.confine else {
        return Ok(());
    };
    if fs::canonicalize(path)
        .or_else(|_| {
            let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
            fs::canonicalize(parent.unwrap_or(Path::new("."))).map(|d| match path.file_name() {
                Some(name) => d.join(name),
                None => d.join(".."),
            })
        })
        .is_ok_and(|p| p.starts_with(dir) && !p.ends_with(".."))
    {
        return Ok(());
    }
    Err(options::complain(
        if read {
            "Can't read file from outside of "
        } else {
            "Can't write outside of "
        },
        dir.as_os_str().as_bytes(),
        "/",
    ))
}
pub(super) fn directory(path: &Path) -> io::Error {
    options::complain("\"", path.as_os_str().as_bytes(), "\" is a directory")
}
/// Refuse a device: reading one may never end.
pub(super) fn is_device(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    let kind = fs::metadata(path).map(|m| m.file_type());
    if kind.is_ok_and(|k| k.is_char_device() || k.is_block_device()) {
        let name = path.as_os_str().as_bytes();
        return Err(options::complain("\"", name, "\" is a device file"));
    }
    Ok(())
}
/// What to say first about a file that this account may not write, or that nobody is meant to.
pub(super) fn read_only(path: &Path, meta: &fs::Metadata) -> Option<Vec<u8>> {
    use std::os::unix::fs::PermissionsExt;
    let name = path.as_os_str().as_bytes();
    if bu_sys::user_ids().1 == 0 {
        let shut = meta.permissions().mode() & 0o222 == 0;
        return shut.then(|| [name, b" is meant to be read-only"].concat());
    }
    const WRITE: u32 = 2;
    bu_sys::check_access(name, WRITE)
        .is_err()
        .then(|| [b"File '", name, b"' is unwritable"].concat())
}
pub(super) use bu_diag::file_error as plain;
pub(super) fn reading(path: &Path, e: &io::Error) -> io::Error {
    options::complain(
        "Error reading ",
        path.as_os_str().as_bytes(),
        format!(": {}", plain(e)),
    )
}
/// The message of a failure, with names in their own bytes.
pub(super) fn read_failure(e: &io::Error) -> Vec<u8> {
    match e
        .get_ref()
        .and_then(|e| e.downcast_ref::<options::Complaint>())
    {
        Some(c) => [c.before.as_bytes(), &c.value, c.after.as_bytes()].concat(),
        None => plain(e).into_bytes(),
    }
}
/// Refuse a new file in a directory that is not there.
pub(super) fn has_directory(path: &Path) -> io::Result<()> {
    match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) if !dir.is_dir() => {
            let after = if dir.exists() {
                "' is not a directory"
            } else {
                "' does not exist"
            };
            Err(options::complain(
                if dir.exists() {
                    "Path '"
                } else {
                    "Directory '"
                },
                dir.as_os_str().as_bytes(),
                after,
            ))
        }
        _ => Ok(()),
    }
}
/// The user's home directory. For root it is the account's own: HOME can be another user's
/// after su or sudo, and what root writes there would be shut to that user.
pub(super) fn home() -> Option<PathBuf> {
    let uid = bu_sys::user_ids().1;
    let own = || bu_sys::accounts::user_by_id(uid).map(|u| OsString::from_vec(u.home));
    let given = || env::var_os("HOME");
    if uid == 0 {
        own().or_else(given)
    } else {
        given().or_else(own)
    }
    .map(PathBuf::from)
}
/// The path of a name that starts with ~ or ~USER, and of any other name.
pub(super) fn real(name: &[u8]) -> PathBuf {
    let plain = || PathBuf::from(OsStr::from_bytes(name));
    let Some(rest) = name.strip_prefix(b"~") else {
        return plain();
    };
    let end = rest.iter().position(|&c| c == b'/').unwrap_or(rest.len());
    let home = match &rest[..end] {
        [] => home(),
        user => bu_sys::accounts::user(user).map(|u| OsString::from_vec(u.home).into()),
    };
    let Some(home) = home else { return plain() };
    // More than one slash is one: a path that starts with a slash would take the place of home.
    let slashes = rest[end..].iter().take_while(|&&c| c == b'/').count();
    match &rest[end + slashes..] {
        [] => home,
        below => home.join(OsStr::from_bytes(below)),
    }
}
/// The files of a pattern whose last part can have wildcards, in order.
pub(super) fn expand(pattern: &[u8]) -> Vec<PathBuf> {
    let pattern = real(pattern);
    if pattern.is_file() {
        return vec![pattern];
    }
    let (Some(dir), Some(name)) = (pattern.parent(), pattern.file_name()) else {
        return vec![];
    };
    if !name.as_bytes().iter().any(|c| b"*?[".contains(c)) {
        return vec![];
    }
    let mut found: Vec<PathBuf> = fs::read_dir(if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    })
    .into_iter()
    .flatten()
    .flatten()
    .filter(|e| {
        let own = e.file_name();
        !own.as_bytes().starts_with(b".")
            && bu_walk::matches_bytes(name.as_bytes(), own.as_bytes(), false)
    })
    .map(|e| dir.join(e.file_name()))
    .filter(|p| p.is_file())
    .collect();
    found.sort();
    found
}

/// Copy a file before it is saved over: to its name and "~", or to the next
/// free number in the directory for backups.
pub(super) fn back_up(path: &Path, o: &Config) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut backup = match &o.backup_dir {
        None => path.as_os_str().to_owned(),
        Some(dir) => {
            let full = fs::canonicalize(path)?;
            let name: Vec<u8> = full
                .as_os_str()
                .as_bytes()
                .iter()
                .map(|&c| if c == b'/' { b'!' } else { c })
                .collect();
            dir.join(OsStr::from_bytes(&name)).into_os_string()
        }
    };
    backup.push("~");
    if o.backup_dir.is_some() {
        let base = backup.clone();
        let mut n = 0;
        while Path::new(&backup).symlink_metadata().is_ok() {
            n += 1;
            backup.clone_from(&base);
            backup.push(format!(".{n}"));
        }
    }
    let old = fs::read(path)?;
    let tmp = Path::new(&backup).with_file_name(format!(".nano-backup-{}", std::process::id()));
    let mut file = fs::File::options()
        .mode(0o600)
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let done = file
        .write_all(&old)
        .and_then(|_| file.set_permissions(fs::metadata(path)?.permissions()))
        .and_then(|_| fs::rename(&tmp, &backup));
    if done.is_err() {
        let _ = fs::remove_file(tmp);
    }
    done
}

/// A lock file that goes when its buffer does.
pub(super) struct Lock(PathBuf);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn lock_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(".swp");
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty());
    dir.unwrap_or(Path::new(".")).join(name)
}
/// Who has a file open, from its lock file, or what is wrong with that.
pub(super) fn holder(path: &Path) -> Option<Result<Vec<u8>, Vec<u8>>> {
    let lock = lock_path(path);
    let mut data = vec![];
    fs::File::open(&lock)
        .and_then(|f| f.take(1024).read_to_end(&mut data))
        .ok()?;
    // vim's swap files start so: "b0" and a version of ten bytes, a page
    // size, an inode, and a process at 24, a user at 28, and a host at 68.
    if data.len() < 68 || !data.starts_with(b"b0") {
        let mut text = b"Bad lock file is ignored: ".to_vec();
        text.extend(lock.as_os_str().as_bytes());
        return Some(Err(text));
    }
    let field = |from: usize, to: usize| {
        let all = &data[from..to];
        all[..all.iter().position(|&c| c == 0).unwrap_or(all.len())].to_vec()
    };
    let pid = u32::from_le_bytes([data[24], data[25], data[26], data[27]]);
    let mut text = b"File ".to_vec();
    text.extend(path.as_os_str().as_bytes());
    text.extend(b" is being edited by ");
    text.extend(field(28, 68));
    text.extend(b" (with ");
    text.extend(field(2, 12));
    text.extend(format!(", PID {pid}); open anyway?").bytes());
    Some(Ok(text))
}
fn user_name() -> Vec<u8> {
    let uid = bu_sys::user_ids().1;
    Table::Users
        .name_of(uid)
        .or_else(|| env::var_os("USER").map(OsString::into_vec))
        .unwrap_or_default()
}
/// Lock a file, or leave the lock that is there and give `None`. `over`
/// replaces the lock file of another nano, which holds nothing else. Any other
/// program's stays: vim keeps unsaved text in its own.
pub(super) fn lock(path: &Path, version: &str, over: bool) -> io::Result<Option<Lock>> {
    let mut data = vec![0; 1024];
    let mut put = |at: usize, text: &[u8], most: usize| {
        let n = text.len().min(most);
        data[at..at + n].copy_from_slice(&text[..n]);
    };
    put(0, b"b0", 2);
    put(2, format!("nano {version}").as_bytes(), 10);
    put(24, &std::process::id().to_le_bytes(), 4);
    put(28, &user_name(), 39);
    let host = bu_sys::system_fields().map(|f| f[1].as_bytes().to_vec());
    put(68, &host.unwrap_or_default(), 39);
    put(108, path.as_os_str().as_bytes(), 767);
    let name = lock_path(path);
    let mut start = vec![];
    if over
        && fs::File::open(&name)
            .and_then(|f| f.take(7).read_to_end(&mut start))
            .is_ok()
        && start == b"b0nano "
    {
        fs::remove_file(&name)?
    }
    let mut file = match fs::File::options().write(true).create_new(true).open(&name) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
        other => other?,
    };
    let lock = Lock(name);
    file.write_all(&data)?;
    Ok(Some(lock))
}

/// The directory of the logs: ~/.nano when there is one, or else a "nano" in
/// the user's data directory, which is made when it is first needed.
fn data_directory() -> Option<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let home = home();
    if let Some(old) = home
        .as_ref()
        .map(|h| h.join(".nano"))
        .filter(|d| d.is_dir())
    {
        return Some(old);
    }
    let dir = match env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => home?.join(".local/share"),
    }
    .join("nano");
    if !dir.is_dir() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .ok()?;
    }
    fs::canonicalize(dir).ok()
}
fn private(path: &Path, text: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}", std::process::id()));
    let tmp = PathBuf::from(name);
    let done = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text))
        .and_then(|()| fs::rename(&tmp, path));
    if done.is_err() {
        let _ = fs::remove_file(tmp);
    }
    done
}
/// Texts given to the Search, Replace, and Execute prompts, oldest first.
#[derive(Default)]
pub(super) struct History {
    pub lists: [Vec<Vec<u8>>; 3],
    file: Option<PathBuf>,
    changed: bool,
}
impl History {
    const MOST: usize = 100;
    pub fn load() -> Self {
        let mut all = Self {
            file: data_directory().map(|d| d.join("search_history")),
            ..Self::default()
        };
        let text = all.file.as_ref().and_then(|p| fs::read(p).ok());
        let mut which = 0;
        for line in text.unwrap_or_default().split(|&c| c == 10) {
            if line.is_empty() {
                which += 1;
                if which == 3 {
                    break;
                }
            } else {
                all.lists[which].push(line.to_vec())
            }
        }
        all
    }
    pub fn add(&mut self, which: usize, text: &[u8]) {
        if text.is_empty() || text.contains(&10) {
            return;
        }
        let list = &mut self.lists[which];
        list.retain(|t| t != text);
        list.push(text.to_vec());
        if list.len() > Self::MOST {
            list.remove(0);
        }
        self.changed = true;
    }
    pub fn store(&self) -> io::Result<()> {
        let Some(path) = self.file.as_ref().filter(|_| self.changed) else {
            return Ok(());
        };
        let mut text = vec![];
        for list in &self.lists {
            for line in list {
                text.extend(line);
                text.push(10);
            }
            text.push(10);
        }
        private(path, &text)
    }
}
/// The last cursor position in each file, the oldest entry first.
type Positions = Vec<(Vec<u8>, isize, isize)>;
fn positions(path: &Path) -> Positions {
    let number = |s: &[u8]| std::str::from_utf8(s).ok()?.parse::<isize>().ok();
    fs::read(path)
        .unwrap_or_default()
        .split(|&c| c == 10)
        .filter_map(|line| {
            let mut parts = line.rsplitn(3, |&c| c == b' ');
            let (col, row) = (number(parts.next()?)?, number(parts.next()?)?);
            Some((parts.next()?.to_vec(), row, col))
        })
        .collect()
}
fn full_name(path: &Path) -> Option<Vec<u8>> {
    if path.as_os_str().is_empty() {
        return None;
    }
    Some(fs::canonicalize(path).ok()?.into_os_string().into_vec())
}
pub(super) fn position(path: &Path) -> Option<(isize, isize)> {
    let name = full_name(path)?;
    let all = positions(&data_directory()?.join("filepos_history"));
    all.into_iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, r, c)| (r, c))
}
/// Remember a position, or forget the file's when it is its start.
pub(super) fn remember(path: &Path, row: usize, col: usize) {
    let (Some(name), Some(dir)) = (full_name(path), data_directory()) else {
        return;
    };
    if name.contains(&10) {
        return;
    }
    let log = dir.join("filepos_history");
    let mut all = positions(&log);
    let before = all.len();
    all.retain(|(n, _, _)| *n != name);
    if (row, col) != (1, 1) {
        all.push((name, row as isize, col as isize))
    } else if all.len() == before {
        return;
    }
    let old = all.len().saturating_sub(200);
    let mut text = vec![];
    for (name, row, col) in &all[old..] {
        text.extend(name);
        text.extend(format!(" {row} {col}\n").bytes());
    }
    let _ = private(&log, &text);
}
