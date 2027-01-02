//! The account files under `/etc`, or under the tree that -R names: their
//! locks, their owners and modes, and replacing them whole.
use crate::{home_path, master, parse, shown_path};
use bu_messages::{raw, reason, text, tr, Message};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, Message>;
static WRITER: Mutex<()> = Mutex::new(());
pub(crate) fn io<T>(r: std::io::Result<T>) -> Result<T> {
    r.map_err(|e| reason(&e))
}
pub(crate) fn owner() -> u32 {
    // Scratch-root host tests use their own identity; installed Breenix files
    // belong to root, regardless of the invoking real identity.
    #[cfg(target_os = "breenix")]
    {
        0
    }
    #[cfg(not(target_os = "breenix"))]
    {
        bu_sys::user_ids().1
    }
}
fn group_owner() -> u32 {
    #[cfg(target_os = "breenix")]
    {
        0
    }
    #[cfg(not(target_os = "breenix"))]
    {
        // The files are root's also for a set-user-ID program, which keeps the
        // group of its caller.
        if owner() == 0 {
            0
        } else {
            bu_sys::effective_gid()
        }
    }
}

pub fn require_root() -> Result<()> {
    if bu_sys::user_ids().1 != 0 {
        return Err(tr!("root required"));
    }
    Ok(())
}
pub fn today() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_div(86400)
        .min(u32::MAX as u64) as u32
}
fn checked(path: &Path, directory: bool, mode: u32) -> Result<fs::Metadata> {
    checked_as(path, directory, mode, (owner(), group_owner()))
}
fn checked_as(path: &Path, directory: bool, mode: u32, ids: (u32, u32)) -> Result<fs::Metadata> {
    let m = io(fs::symlink_metadata(path))?;
    if (m.uid(), m.gid()) != ids
        || m.mode() & 0o7777 != mode
        || (if directory {
            !m.is_dir()
        } else {
            !m.is_file() || m.nlink() != 1
        })
    {
        return Err(tr!("unsafe %s ownership, type, link count, or mode", shown_path(&path)));
    }
    Ok(m)
}
/// The group and the mode for a new copy of an account file. Shadow and gshadow
/// keep those they have, which are usually the group `shadow` and 0640. A new
/// one of the two takes them from the other, or has the group `shadow` of group(5),
/// whose programs then read it for a user.
fn placement(etc: &Path, name: &str, mode: u32) -> (u32, u32) {
    let secret = matches!(name, "shadow" | "gshadow");
    let readers = || {
        let groups = fs::read(etc.join("group")).ok().filter(|_| secret)?;
        let mut lines = groups.split(|b| *b == b'\n');
        let id = lines.find_map(|line| line.strip_prefix(b"shadow:"))?.split(|b| *b == b':').nth(1);
        Some((parse::id(id?)?, 0o640))
    };
    [name, "shadow", "gshadow"]
        .iter()
        .filter_map(|file| fs::symlink_metadata(etc.join(file)).ok())
        .find(|m| readable_secret(name, mode, m, owner()))
        .map(|m| (m.gid(), m.mode() & 0o777))
        .or_else(readers)
        .unwrap_or((group_owner(), mode))
}
fn place(file: &File, (group, mode): (u32, u32)) -> Result<()> {
    if bu_sys::user_ids().1 == 0 {
        io(std::os::unix::fs::fchown(file, Some(owner()), Some(group)))?;
    } else if io(file.metadata())?.gid() != group
        && std::os::unix::fs::fchown(file, None, Some(group)).is_err()
    {
        // The owner of an offline tree is not in that group, so no group reads it.
        let mode = if mode & 0o004 == 0 {
            mode & 0o600
        } else {
            mode
        };
        return io(file.set_permissions(fs::Permissions::from_mode(mode)));
    }
    io(file.set_permissions(fs::Permissions::from_mode(mode)))
}
/// Set by the tests that lose a process and not the power. The kernel keeps what a
/// lost process wrote, so a flush of the disk changes nothing there, and they make
/// many thousands of them.
static UNFLUSHED: AtomicBool = AtomicBool::new(false);
/// Skip the flushes of this process. Only a build with debug assertions does.
#[doc(hidden)]
pub fn without_flushes() {
    UNFLUSHED.store(cfg!(debug_assertions), Ordering::Relaxed);
}
/// fsync(2), of a file or a directory under etc.
pub fn flush(file: &File) -> std::io::Result<()> {
    if UNFLUSHED.load(Ordering::Relaxed) {
        return Ok(());
    }
    file.sync_all()
}
pub(crate) fn sync_dir(path: &Path) -> Result<()> {
    io(flush(&io(File::open(path))?))
}

/// Held across the initial read, database publication and home operations.
/// The holder finds no lost edit: acquisition restores the files from before it, or fails.
/// POSIX locks are released by close or process exit; a crash leaves no stale lock.
pub struct Lock {
    file: File,
    _thread: MutexGuard<'static, ()>,
}
impl Lock {
    pub fn acquire(root: &Path) -> Result<Self> {
        Self::acquire_as(root, (owner(), group_owner()))
    }
    /// A non-set-ID tool can edit an offline prefix owned by its caller.
    pub fn acquire_prefix(root: &Path) -> Result<Self> {
        let uid = bu_sys::user_ids().1;
        if uid == 0 {
            return Self::acquire(root);
        }
        Self::acquire_as(root, (uid, bu_sys::effective_gid()))
    }
    fn acquire_as(root: &Path, ids: (u32, u32)) -> Result<Self> {
        let thread = WRITER.lock().map_err(|_| "account writer poisoned")?;
        checked_as(&root.join("etc"), true, 0o755, ids)?;
        let path = root.join("etc/.pwd.lock");
        let file = io(OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path))?;
        // Nobody but its owner can open it, so its group does not count. It is the one
        // of the first program that wrote here, and chage is often set-group-ID.
        let group = io(fs::symlink_metadata(&path))?.gid();
        let before = checked_as(&path, false, 0o600, (ids.0, group))?;
        let opened = io(file.metadata())?;
        if (before.dev(), before.ino()) != (opened.dev(), opened.ino()) {
            return Err(tr!("password lock changed during open"));
        }
        io(bu_sys::accounts::lock_whole_file(file.as_fd(), true))?;
        let lock = Self {
            file,
            _thread: thread,
        };
        master::lock(root)?;
        crate::journal::reclaim(root, &mut crate::journal::no_hook)?;
        Ok(lock)
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        master::unlock();
        let _ = bu_sys::accounts::lock_whole_file(self.file.as_fd(), false);
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub gecos: String,
    pub home: String,
    pub shell: String,
    pub groups: Vec<u32>,
}
fn text(b: &[u8]) -> String {
    std::str::from_utf8(b)
        .expect("parser validated UTF-8")
        .to_owned()
}

/// Raw lines are retained so unrelated malformed entries and local fields are
/// not discarded by an administrator changing a different account.
pub struct Database {
    pub passwd: String,
    pub group: String,
    pub shadow: String,
}
/// Login-only view. Convert display text only, not paths or identity
/// fields. Keep malformed names in the duplicate check. Writers use read().
pub fn login_passwd(bytes: &[u8]) -> String {
    let mut out = String::new();
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if let Ok(text) = std::str::from_utf8(line) {
            out.push_str(text);
            continue;
        }
        let fields: Vec<_> = line.splitn(7, |b| *b == b':').collect();
        if fields.len() == 7 && fields.iter().enumerate()
            .all(|(i, field)| i == 4 || std::str::from_utf8(field).is_ok())
        {
            out.push_str(&String::from_utf8_lossy(line));
        } else {
            out.push_str(std::str::from_utf8(fields[0]).unwrap_or(""));
            out.push_str(":\n");
        }
    }
    out
}

/// The pair of files as if each password were in shadow(5). A field of passwd(5)
/// other than x is the password itself. Without a shadow file, every password is
/// there, and nothing has an age. With one, pwconv(8) or pwunconv(8) stopped halfway:
/// the password in passwd counts, with the aging of the line in shadow. An empty
/// field does not count against such a line.
fn paired(passwd: &str, shadow: Option<&str>) -> (String, String) {
    let mut public = String::new();
    let mut own = BTreeMap::new();
    for line in passwd.lines() {
        match line.splitn(3, ':').collect::<Vec<_>>()[..] {
            [name, password, rest] => {
                public += &format!("{name}:x:{rest}\n");
                if password != "x" || shadow.is_none() {
                    own.insert(name, password);
                }
            }
            _ => public += &format!("{line}\n"),
        }
    }
    let mut hidden = String::new();
    for line in shadow.unwrap_or_default().lines() {
        let password = own.remove(line_name(line)).filter(|password| !password.is_empty());
        match (password, &line.splitn(3, ':').collect::<Vec<_>>()[..]) {
            (Some(password), [name, _, rest]) => hidden += &format!("{name}:{password}:{rest}\n"),
            _ => hidden += &format!("{line}\n"),
        }
    }
    for (name, password) in own {
        hidden += &format!("{name}:{password}:::::::\n");
    }
    (public, hidden)
}

impl Database {
    /// For the programs that let users in. They speak English, and so does the error.
    pub fn read_for_login(root: &Path) -> std::result::Result<Self, String> {
        Self::both(root).map_err(|why| why.lossy())
    }
    fn both(root: &Path) -> Result<Self> {
        if master::used(root) {
            let bytes = read_bytes(root, master::NAME, master::MODE)?;
            let warning = |class: &[u8]| {
                let time = bu_sys::accounts::class::seconds(class, "warnpassword")?;
                u32::try_from(time.div_ceil(86400)).ok()
            };
            let [passwd, shadow] = master::login_view(&bytes, master::now(), &warning);
            return Ok(Self {
                passwd: login_passwd(&passwd),
                group: read_file(root, "group", 0o644)?,
                shadow: String::from_utf8_lossy(&shadow).into_owned(),
            });
        }
        let passwd = login_passwd(&read_bytes(root, "passwd", 0o644)?);
        let group = read_file(root, "group", 0o644)?;
        let shadow = match fs::symlink_metadata(root.join("etc/shadow")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            _ => Some(read_file(root, "shadow", 0o600)?),
        };
        let (passwd, shadow) = paired(&passwd, shadow.as_deref());
        Ok(Self {
            passwd,
            group,
            shadow,
        })
    }
    /// What everybody can read, for a program that is not root's: no password of shadow(5), and no
    /// dates. The files belong to somebody else there, so that nothing is asked of their owner.
    pub fn read_public(root: &Path) -> std::result::Result<Self, String> {
        let read = |name: &str| io(fs::read(root.join("etc").join(name))).map_err(|why| why.lossy());
        let passwd = login_passwd(&read("passwd")?);
        let group = String::from_utf8_lossy(&read("group")?).into_owned();
        let (passwd, shadow) = paired(&passwd, None);
        Ok(Self {
            passwd,
            group,
            shadow,
        })
    }
    pub fn read(root: &Path) -> std::result::Result<Self, String> {
        let read = |name, mode| read_file(root, name, mode).map_err(|why| why.lossy());
        Ok(Self {
            passwd: read("passwd", 0o644)?,
            group: read("group", 0o644)?,
            shadow: read("shadow", 0o600)?,
        })
    }
    pub fn account(&self, name: &str) -> Option<Account> {
        lookup(&self.passwd, &self.group, name)
    }
    pub fn shadow(&self, name: &str) -> Option<parse::Shadow<'_>> {
        let line = unique_line(&self.shadow, name)?;
        parse::Shadow::parse(line.as_bytes())
    }
    /// Publish only changed files, shadow first. Checkpoints surround each
    /// filesystem operation for interrupted-write tests, not a production hook.
    pub fn publish(
        &self,
        root: &Path,
        original: &Self,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        for (name, mode, data, old) in [
            ("shadow", 0o600, &self.shadow, &original.shadow),
            ("group", 0o644, &self.group, &original.group),
            ("passwd", 0o644, &self.passwd, &original.passwd),
        ] {
            if data != old {
                replace(root, name, data.as_bytes(), mode, checkpoint)?;
            }
        }
        Ok(())
    }
}
fn line_name(line: &str) -> &str {
    line.split(':').next().unwrap_or("")
}
fn unique_line<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut lines = text.lines().filter(|l| line_name(l) == name);
    let line = lines.next()?;
    if lines.next().is_some() {
        None
    } else {
        Some(line)
    }
}
pub fn lookup(passwd: &str, group: &str, name: &str) -> Option<Account> {
    if !parse::known_name(name.as_bytes()) {
        return None;
    }
    let p = parse::Passwd::parse(unique_line(passwd, name)?.as_bytes())?;
    let mut groups = vec![p.gid];
    for g in group
        .lines()
        .filter_map(|l| parse::Group::parse(l.as_bytes()))
    {
        if g.fields[3]
            .split(|b| *b == b',')
            .any(|m| m == name.as_bytes())
            && !groups.contains(&g.gid)
        {
            groups.push(g.gid);
        }
    }
    let or = |field: &[u8], usual| match field {
        b"" => String::from(usual),
        _ => text(field),
    };
    Some(Account {
        name: name.into(),
        uid: p.uid,
        gid: p.gid,
        gecos: text(p.fields[4]),
        home: or(p.fields[5], "/"),
        shell: or(p.fields[6], "/bin/sh"),
        groups,
    })
}
fn read_file(root: &Path, name: &str, mode: u32) -> Result<String> {
    // Display: Rust says in English where the text is no UTF-8.
    String::from_utf8(read_bytes(root, name, mode)?).map_err(|e| raw(e.to_string()))
}

/// Whether a password file may be read as it stands. Distributions give
/// shadow(5) and gshadow(5) to a `shadow` group with mode 0640, so for these
/// two a read accepts any group that can only read, beside the 0600 that
/// Breenix writes, and a writer keeps what it finds. The owner, the type, the
/// single link, and the absence of any write, execute, or other-user bit stay
/// required. Passwd and group keep the exact check.
pub(crate) fn readable_secret(name: &str, mode: u32, m: &fs::Metadata, owner: u32) -> bool {
    matches!(name, "shadow" | "gshadow")
        && mode == 0o600
        && m.is_file()
        && m.nlink() == 1
        && m.uid() == owner
        && m.mode() & 0o7777 & !0o640 == 0
        && m.mode() & 0o400 != 0
}

fn read_bytes(root: &Path, name: &str, mode: u32) -> Result<Vec<u8>> {
    let path = root.join("etc").join(name);
    let m = match io(fs::symlink_metadata(&path)) {
        Ok(m) if readable_secret(name, mode, &m, owner()) => m,
        _ => checked(&path, false, mode)?,
    };
    let mut file = io(File::open(&path))?;
    let opened = io(file.metadata())?;
    if (m.dev(), m.ino()) != (opened.dev(), opened.ino()) {
        return Err(tr!("account database changed during open"));
    }
    let mut out = Vec::new();
    io(file.read_to_end(&mut out))?;
    Ok(out)
}
/// Write an account or policy file with final metadata, fsync, rename, then fsync `/etc`.
/// The caller must hold Lock until this and its other publications finish.
pub fn replace(
    root: &Path,
    name: &str,
    bytes: &[u8],
    mode: u32,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    let scratch = stage(root, name, bytes, mode, checkpoint)?;
    checkpoint()?;
    put(root, &scratch.0, name)?;
    checkpoint()?; // after rename
    checkpoint()?; // before directory sync
    sync_dir(scratch.0.parent().ok_or("file has no parent")?)?;
    checkpoint()
}

/// Give a staged file its name.
fn put(root: &Path, staged: &Path, name: &str) -> Result<()> {
    match name {
        master::NAME => master::install(root, staged),
        "group" if master::used(root) => master::put_locked(root, staged, name),
        _ => io(fs::rename(staged, root.join("etc").join(name))),
    }
}

/// The staged copy of a file under etc. That of a database has the name that every
/// program gives it, and the lock that they share guards it. Nothing guards those of
/// the other files, so theirs have the number of their process.
pub fn staged(root: &Path, name: &str, pid: u32) -> PathBuf {
    let own = if name.starts_with("default/") {
        pid.to_string()
    } else {
        String::new()
    };
    root.join("etc").join(format!("{name}+{own}"))
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Hold the writer lock throughout. Stage each file before publishing,
/// and restore the original bytes on a reported rename or sync failure.
pub fn replace_set(
    root: &Path,
    writes: &[(&'static str, u32, Vec<u8>, Vec<u8>)],
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<()> {
    let mut staged = Vec::new();
    for (name, mode, bytes, original) in writes {
        let scratch = stage(root, name, bytes, *mode, checkpoint)?;
        staged.push((scratch, original));
    }
    for (i, (scratch, _)) in staged.iter().enumerate() {
        let mut count = i;
        let mut publish = || {
            checkpoint()?;
            // Of this one, a failure can leave some of what is made of it.
            count += usize::from(writes[i].0 == master::NAME);
            put(root, &scratch.0, writes[i].0)?;
            crate::journal::finished(root, writes[i].0, true);
            count = i + 1;
            checkpoint()?;
            sync_dir(scratch.0.parent().ok_or("file has no parent")?)?;
            checkpoint()
        };
        if let Err(error) = publish() {
            let mut failures = error;
            for j in (0..count).rev() {
                let (name, mode, ..) = writes[j];
                match replace(root, name, staged[j].1, mode, &mut || Ok(())) {
                    Ok(()) => crate::journal::finished(root, name, false),
                    Err(e) => failures = failures + ", " + tr!("failed to restore %s: %s", name, e),
                }
            }
            return Err(failures);
        }
    }
    Ok(())
}

fn stage(
    root: &Path,
    name: &str,
    bytes: &[u8],
    mode: u32,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<Scratch> {
    if !matches!(
        (name, mode),
        ("passwd" | "group", 0o644) | ("shadow" | "gshadow" | master::NAME, 0o600) | ("sudoers", 0o440)
            | ("subuid" | "subgid" | "default/useradd" | "default/useradd-", 0o644)
    ) {
        return Err(tr!("invalid account file"));
    }
    let etc = root.join("etc");
    let scratch = staged(root, name, std::process::id());
    let step = |op: &mut dyn FnMut() -> Result<()>,
                action: &mut dyn FnMut() -> Result<()>|
     -> Result<()> {
        op()?;
        action()?;
        op()
    };
    if io(scratch.try_exists())? || fs::symlink_metadata(&scratch).is_ok() {
        // Stale scratch belongs to the previous lock holder. Unlink it rather than
        // following a link or truncating a possibly aliased inode.
        step(checkpoint, &mut || io(fs::remove_file(&scratch)))?;
    }
    checkpoint()?;
    let mut f = io(OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&scratch))?;
    let cleanup = Scratch(scratch);
    checkpoint()?;
    step(checkpoint, &mut || place(&f, placement(&etc, name, mode)))?;
    step(checkpoint, &mut || io(f.write_all(bytes)))?;
    step(checkpoint, &mut || io(flush(&f)))?;
    drop(f);
    Ok(cleanup)
}
/// Keep `old`, a saved copy of a database that was just replaced, as `NAME-`
/// beside it. shadow(5) and gshadow(5) keep their group and mode, without a right
/// that Debian's own files lack. A passwd(5) or group(5) with a password in it is
/// for root alone. A link in the place of the copy goes, and what it leads to stays.
pub(crate) fn keep_old(etc: &Path, name: &str, mode: u32, old: &Path) -> Result<()> {
    let public = matches!(name, "passwd" | "group");
    let (group, mode) = placement(etc, name, mode);
    let mode = match public && has_password(&io(fs::read(old))?) {
        true => 0o600,
        false => mode,
    };
    place(&io(File::open(old))?, (group, mode))?;
    io(fs::rename(old, etc.join(format!("{name}-"))))
}
/// Whether a line of passwd(5) or group(5) has a password, which others cannot see
/// once it has moved to the file for root.
pub fn has_password(text: &[u8]) -> bool {
    let field = |line: &[u8]| {
        let field = line.split(|b| *b == b':').nth(1).unwrap_or_default();
        !field.iter().all(|b| matches!(b, b'x' | b'*' | b'!'))
    };
    text.split(|b| *b == b'\n').any(field)
}
/// The number of a process that runs with a user ID, if there is one.
pub fn user_process(root: &Path, uid: u32) -> Result<Option<u32>> {
    // There is no /proc there, unless somebody mounts it.
    #[cfg(target_os = "freebsd")]
    {
        use bu_sys::procinfo::{pids, task};
        let _ = root;
        let failed = |e: std::io::Error| tr!("cannot check processes: %s", reason(&e));
        let mut own = pids().map_err(failed)?.into_iter().filter_map(|pid| task(pid).ok());
        Ok(own.find(|task| task.state != b'Z' && task.uid.contains(&uid)).map(|task| task.pid))
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        user_of_proc(root, uid)
    }
}
#[cfg(not(target_os = "freebsd"))]
fn user_of_proc(root: &Path, uid: u32) -> Result<Option<u32>> {
    for e in io(fs::read_dir(root.join("proc")))? {
        let e = io(e)?;
        let Some(pid) = parse::id(e.file_name().as_encoded_bytes()) else {
            continue;
        };
        let mut status = Vec::new();
        match File::open(e.path().join("status")) {
            Ok(f) => {
                io(f.take(65537).read_to_end(&mut status))?;
                if status.len() > 65536 {
                    return Err("oversized process status".into());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(tr!("cannot check processes: %s", reason(&e))),
        };
        let field = |name: &[u8]| {
            let mut lines = status.split(|&b| b == b'\n');
            lines.find_map(|l| l.strip_prefix(name))
        };
        // One that has ended, and whose parent has not asked how, runs no more,
        // unless only its first thread has ended.
        let ended = field(b"State:").is_some_and(|state| state.trim_ascii().starts_with(b"Z"));
        let threads = field(b"Threads:").and_then(|count| parse::id(count.trim_ascii()));
        if ended && threads.is_none_or(|count| count < 2) {
            continue;
        }
        let ids = field(b"Uid:").ok_or("process status has no user IDs")?;
        if ids
            .split(u8::is_ascii_whitespace)
            .filter_map(parse::id)
            .any(|id| id == uid)
        {
            return Ok(Some(pid));
        }
    }
    Ok(None)
}
/// The directories whose files a new home gets.
pub const SKELETONS: [&str; 2] = ["/etc/skel", "/usr/etc/skel"];
/// Make a home directory from skeletons, of which the first has priority and
/// any may be missing. A name in a skeleton that is `ignored` is left out.
pub fn fill_home(
    root: &Path,
    home: &Path,
    (uid, gid): crate::Ids,
    mode: u32,
    skeletons: &[&Path],
    ignored: &dyn Fn(&Path) -> bool,
) -> Result<()> {
    let path = home_path(root, home)?;
    io(fs::create_dir(&path))?;
    let result = (|| {
        io(fs::set_permissions(&path, fs::Permissions::from_mode(0o700)))?;
        // Keep the top directory private until the last file has been copied.
        for dir in skeletons {
            let skel = root.join(dir.strip_prefix("/").map_err(|_| "invalid skeleton")?);
            if io(skel.try_exists())? {
                let names = Names { dir, home, inner: Path::new(""), ignored };
                copy_skel(&skel, &path, uid, gid, 0, &names)?;
            }
        }
        io(fs::set_permissions(&path, fs::Permissions::from_mode(mode)))?;
        io(std::os::unix::fs::chown(&path, Some(uid), Some(gid)))?;
        sync_dir(&path)?;
        sync_dir(path.parent().ok_or("home has no parent")?)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&path);
    }
    result
}
/// The skeleton and the home as links in the skeleton name them. A link into the
/// skeleton leads to the same file in the home.
struct Names<'a> {
    dir: &'a Path,
    home: &'a Path,
    /// The directory below the skeleton that is copied now.
    inner: &'a Path,
    ignored: &'a dyn Fn(&Path) -> bool,
}
fn copy_skel(
    from: &Path,
    to: &Path,
    uid: u32,
    gid: u32,
    depth: u32,
    names: &Names,
) -> Result<()> {
    if depth > 64 {
        return Err(tr!("skeleton nesting exceeds 64 directories"));
    }
    let m = io(fs::symlink_metadata(from))?;
    if !m.is_dir() || m.uid() != owner() || m.mode() & 0o022 != 0 {
        return Err(tr!("unsafe skeleton directory"));
    }
    for e in io(fs::read_dir(from))? {
        let e = io(e)?;
        let inner = names.inner.join(e.file_name());
        if (names.ignored)(&inner) {
            continue;
        }
        let src = e.path();
        let dest = to.join(e.file_name());
        let m = io(fs::symlink_metadata(&src))?;
        let link = m.file_type().is_symlink();
        if m.uid() != owner() || !link && m.mode() & 0o022 != 0 {
            return Err(tr!("unsafe skeleton entry"));
        }
        let known = fs::symlink_metadata(&dest).ok();
        if known.is_some() && !m.is_dir() {
            // An earlier skeleton has a file of this name.
            continue;
        }
        if link {
            let target = io(fs::read_link(&src))?;
            let target = match target.strip_prefix(names.dir) {
                Ok(inner) => names.home.join(inner),
                Err(_) => target,
            };
            io(std::os::unix::fs::symlink(target, &dest))?;
            io(std::os::unix::fs::lchown(&dest, Some(uid), Some(gid)))?;
            continue;
        }
        if m.is_dir() {
            if known.is_none() {
                io(fs::create_dir(&dest))?;
            } else if !known.is_some_and(|m| m.is_dir()) {
                continue;
            }
            copy_skel(&src, &dest, uid, gid, depth + 1, &Names { inner: &inner, ..*names })?;
        } else if m.is_file() {
            let mut source = io(File::open(&src))?;
            let mut f = io(OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&dest))?;
            io(std::io::copy(&mut source, &mut f))?;
            // The time of the original is of use, and not worth a failure.
            if let Ok(time) = m.modified() {
                let _ = f.set_modified(time);
            }
            io(f.sync_all())?;
        } else {
            return Err(tr!("special files in a skeleton are refused"));
        }
        io(std::os::unix::fs::chown(&dest, Some(uid), Some(gid)))?;
        io(fs::set_permissions(
            &dest,
            fs::Permissions::from_mode(m.mode() & 0o777),
        ))?;
        if m.is_dir() {
            sync_dir(&dest)?;
        } else {
            io(io(File::open(&dest))?.sync_all())?;
        }
    }
    Ok(())
}
/// Remove a home at a place that `home_path` gave.
pub fn remove_home(path: &Path) -> Result<()> {
    // Freeze the directory against the deleted user before traversing it.
    io(std::os::unix::fs::chown(
        path,
        Some(owner()),
        Some(group_owner()),
    ))?;
    io(fs::set_permissions(path, fs::Permissions::from_mode(0o700)))?;
    io(fs::remove_dir_all(path))?;
    sync_dir(path.parent().ok_or("home has no parent")?)
}

/// Append a bounded audit record, omitting passwords and hashes. Site-specific
/// target names are runtime data only. By now the accounts have changed, or the
/// change has failed and is reported, so a record that cannot be written is
/// only a warning.
pub fn audit(root: &Path, program: &str, target: &str, success: bool) {
    let user = bu_sys::accounts::session::caller_uid().to_string();
    let record = crate::session::Record {
        program,
        user: &user,
        target,
        tty: "-",
        refused: (!success).then_some("operation"),
        cmd: "",
    };
    if let Err(why) = log(root, &record) {
        let why = tr!("no record of this in the auth log: %s", why.why);
        // The name of the command itself.
        text!("%s\n", tr!("%s: warning: %s", raw(program), why)).tell();
    }
}

/// Create a missing auth log, as mode 0640 whatever the umask is. The group is
/// root's even when su runs set-user-ID for a caller in another group. Nothing
/// that exists is opened, not even through a symbolic link.
fn create_log(path: &Path) -> std::io::Result<()> {
    let file = match OpenOptions::new()
        .append(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        // Another program made it meanwhile.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        file => file?,
    };
    let group = if owner() == 0 { 0 } else { group_owner() };
    std::os::unix::fs::fchown(&file, Some(owner()), Some(group))?;
    file.set_permissions(fs::Permissions::from_mode(0o640))
}

/// A record that the auth log does not have.
#[derive(Debug)]
pub struct Missed {
    /// The path of the log, and what is wrong.
    pub why: Message,
    /// Whether syslogd or `/dev/kmsg` has the record.
    pub elsewhere: bool,
}
impl std::fmt::Display for Missed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why.lossy())
    }
}

/// How long syslogd may take to accept a record.
const PATIENCE: Duration = Duration::from_secs(5);
/// The facility authpriv, and the priority notice.
const SECOND: u8 = 10 * 8 + 5;

/// Append `record` to `/var/log/auth.log` (fsynced) and send it to the
/// root-only `/dev/kmsg` audit sink. Each field keeps only printable ASCII
/// without `=`, so a record stays one line that cannot forge another field.
/// Debian no longer installs the file, so a missing one is created.
///
/// If the file cannot be written, as on a full disk, syslogd gets the record. This is the
/// only way into the log, so that a refusal is on record as surely as a session. The error
/// tells a program whether to go on, and what to tell its user.
pub fn log(
    root: &Path,
    record: &crate::session::Record<'_>,
) -> std::result::Result<(), Missed> {
    let path = root.join("var/log/auth.log");
    let line = line(record);
    let written = append(&path, &line);
    let sent = OpenOptions::new()
        .write(true)
        .open(root.join("dev/kmsg"))
        .and_then(|mut kmsg| kmsg.write_all(line.as_bytes()));
    // The kernel keeps it in memory, which has room when no disk has any.
    let kept = sent.is_ok();
    // Containers and other systems have no /dev/kmsg, or refuse writes to it.
    // The file has the record.
    let sent = if cfg!(target_os = "breenix") {
        io(sent)
    } else {
        Ok(())
    };
    written.and(sent).map_err(|why| {
        let told = tell_syslogd(root, record.program, line.trim_end());
        Missed {
            why: text!("%s: %s", shown_path(&path), why),
            elsewhere: told.is_ok() || kept,
        }
    })
}

fn tell_syslogd(root: &Path, program: &str, line: &str) -> std::io::Result<()> {
    let stamp = bu_syslog::stamp(false)?;
    let message = bu_syslog::Message {
        pri: SECOND,
        stamp: stamp.as_bytes(),
        host: b"",
        tag: program.as_bytes(),
        pid: b"",
        modern: false,
    };
    let message = message.encode(line.as_bytes());
    let socket = UnixDatagram::unbound()?;
    socket.set_write_timeout(Some(PATIENCE))?;
    let place = root.join(bu_syslog::SOCKET.trim_start_matches('/'));
    socket.send_to(&message, place).map(drop)
}

fn append(path: &Path, line: &str) -> Result<()> {
    let m = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            io(create_log(path))?;
            io(fs::symlink_metadata(path))?
        }
        found => io(found)?,
    };
    if !m.is_file() || m.uid() != owner() || !matches!(m.mode() & 0o7777, 0o600 | 0o640) {
        return Err("not a regular file of root's with mode 0640 or 0600".into());
    }
    let mut f = io(OpenOptions::new().append(true).open(path))?;
    io(f.write_all(line.as_bytes()))?;
    io(f.sync_all())
}

fn line(record: &crate::session::Record<'_>) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = now / 86400;
    // Gregorian civil date from elapsed days, using 400-year eras.
    let z = days as i64 + 719468;
    let era = z / 146097;
    let doe = z % 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    y += i64::from(month <= 2);
    let word = |s: &str, n: usize| -> String {
        let w: String = s
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || "_-/.:".contains(*c))
            .take(n)
            .collect();
        if w.is_empty() { "-".into() } else { w }
    };
    let cmd: String = record
        .cmd
        .chars()
        .map(|c| if c.is_ascii_graphic() && c != '=' { c } else { ' ' })
        .take(256)
        .collect();
    let result = match record.refused {
        None => "ok".to_string(),
        Some(reason) => format!("refused:{}", word(reason, 48)),
    };
    format!(
        "{y:04}-{month:02}-{d:02}T{:02}:{:02}:{:02}Z {}[{}] user={} target={} tty={} result={} cmd={}\n",
        now % 86400 / 3600,
        now % 3600 / 60,
        now % 60,
        word(record.program, 32),
        std::process::id(),
        word(record.user, 64),
        word(record.target, 64),
        word(record.tty, 16),
        result,
        cmd.trim_end()
    )
}

/// Add required factory system entries through the same lock and publication
/// protocol as the tools. Existing lines, including disabled ones, win.
pub fn reconcile_system(root: &Path, checkpoint: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    let _lock = Lock::acquire(root)?;
    // Shadow first for new entries, just as useradd; this also seeds an absent
    // database before the general factory reconciler handles ordinary defaults.
    for (name, mode) in [("shadow", 0o600), ("group", 0o644), ("passwd", 0o644)] {
        let factory = root.join("usr/share/factory/etc").join(name);
        if !factory.exists() {
            continue;
        }
        let incoming = io(fs::read_to_string(&factory))?;
        let path = root.join("etc").join(name);
        let present = match fs::symlink_metadata(&path) {
            Ok(_) if name == "passwd" => Some(read_bytes(root, name, mode)?),
            Ok(_) => Some(read_file(root, name, mode)?.into_bytes()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(reason(&e)),
        };
        let mut merged = present.clone().unwrap_or_default();
        for line in incoming.lines() {
            let valid = match name {
                "passwd" => parse::Passwd::parse(line.as_bytes()).is_some(),
                "group" => {
                    parse::Group::parse(line.as_bytes()).is_some_and(|row| row.fields[1] == b"x")
                }
                _ => parse::Shadow::parse(line.as_bytes()).is_some(),
            };
            if !valid {
                return Err(text!("invalid factory %s entry", name));
            }
            // Existing display names may contain arbitrary non-UTF-8 bytes.
            let key = line_name(line).as_bytes();
            if !merged
                .split(|&b| b == b'\n')
                .any(|old| old.split(|&b| b == b':').next() == Some(key))
            {
                if !merged.is_empty() && !merged.ends_with(b"\n") {
                    merged.push(b'\n');
                }
                merged.extend_from_slice(line.as_bytes());
                merged.push(b'\n');
            }
        }
        if present.as_ref() != Some(&merged) {
            replace(root, name, &merged, mode, checkpoint)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// chage(1) is often set-group-ID. When it makes the lock file, the file has that group.
    #[test]
    fn the_group_of_the_lock_does_not_count() {
        let root = std::env::temp_dir().join(format!("accounts-lock-{}", std::process::id()));
        fs::create_dir_all(root.join("etc")).unwrap();
        fs::set_permissions(root.join("etc"), fs::Permissions::from_mode(0o755)).unwrap();
        let own = fs::metadata(root.join("etc")).unwrap();
        let path = root.join("etc/.pwd.lock");
        fs::write(&path, "").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let groups = bu_sys::accounts::session::groups();
        let other = groups.into_iter().find(|group| *group != own.gid()).or((own.uid() == 0).then_some(42));
        if let Some(other) = other {
            std::os::unix::fs::chown(&path, None, Some(other)).unwrap();
            assert!(Lock::acquire_as(&root, (own.uid(), own.gid())).is_ok());
        }
        // Everybody who can open it can hold it, and then no account changes.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(Lock::acquire_as(&root, (own.uid(), own.gid())).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
