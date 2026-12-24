//! The files of an account outside /etc: its home directory's parents and
//! owners, its mailbox, and its entry in the log of failed logins.
use crate::store::{io, owner, sync_dir};
use crate::{Result, home_path, parse};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{
    DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, fchown, lchown,
};
use std::path::{Component, Path, PathBuf};

/// The files that an edit makes, or the home that it moves, before the databases
/// change. All of that is undone again unless `keep` says that they did.
#[derive(Default)]
pub struct Made {
    /// The directories above the home.
    parents: Vec<PathBuf>,
    home: Option<PathBuf>,
    mailbox: Option<PathBuf>,
    moved: Option<(PathBuf, PathBuf)>,
}
impl Drop for Made {
    fn drop(&mut self) {
        if let Some((from, to)) = self.moved.take() {
            let _ = fs::rename(to, from);
        }
        if let Some(path) = self.mailbox.take() {
            let _ = fs::remove_file(path);
        }
        if let Some(path) = self.home.take() {
            let _ = fs::remove_dir_all(path);
        }
        for path in self.parents.drain(..).rev() {
            let _ = fs::remove_dir(path);
        }
    }
}
impl Made {
    pub fn keep(mut self) {
        self.parents.clear();
        (self.home, self.mailbox, self.moved) = (None, None, None);
    }

    /// Make the missing directories above a home, for root and with mode 0755.
    /// Those that exist are held to the rules of `home_path`.
    pub fn create_parents(&mut self, root: &Path, home: &Path) -> Result<()> {
        if !parse::absolute(home.as_os_str().as_encoded_bytes()) {
            return Err("invalid home".into());
        }
        let inner = home.strip_prefix("/").map_err(|_| "invalid home")?;
        let mut above = PathBuf::from("/");
        for part in inner.parent().into_iter().flat_map(Path::components) {
            above.push(part);
            // This checks what is above the directory, before anything is made in it.
            let path = home_path(root, &above)?;
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    io(fs::create_dir(&path))?;
                    self.parents.push(path.clone());
                    io(fs::set_permissions(
                        &path,
                        fs::Permissions::from_mode(0o755),
                    ))?;
                    sync_dir(path.parent().ok_or("home has no parent")?)?;
                }
                found => drop(io(found)?),
            }
        }
        Ok(())
    }

    /// Make a home, which `fill_home` removes itself if it fails.
    pub fn fill_home(
        &mut self,
        root: &Path,
        home: &Path,
        ids: Ids,
        mode: u32,
        skeletons: &[&Path],
    ) -> Result<()> {
        crate::fill_home(root, home, ids, mode, skeletons)?;
        self.home = Some(home_path(root, home)?);
        Ok(())
    }

    /// Make a home without files, for root until the caller gives it away.
    pub fn empty_home(&mut self, path: &Path) -> Result<()> {
        io(fs::DirBuilder::new().mode(0o700).create(path))?;
        self.home = Some(path.to_owned());
        Ok(())
    }

    pub fn move_home(&mut self, from: PathBuf, to: PathBuf) -> Result<()> {
        io(fs::rename(&from, &to))?;
        self.moved = Some((from, to));
        Ok(())
    }

    /// Make an empty mailbox, for the user and the mail group. One that exists
    /// stays.
    pub fn create_mailbox(
        &mut self,
        root: &Path,
        user: &Path,
        uid: u32,
        mail: Option<u32>,
    ) -> Result<()> {
        let path = mailbox(root, user)?;
        let new = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        let file = match new {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(()),
            file => io(file)?,
        };
        self.mailbox = Some(path);
        io(fchown(&file, Some(uid), mail))?;
        let mode = if mail.is_some() { 0o660 } else { 0o600 };
        io(file.set_permissions(fs::Permissions::from_mode(mode)))?;
        io(file.sync_all())
    }
}

/// The user and the group of an account.
pub type Ids = (u32, u32);

/// A directory that is root's alone until everything in it is done.
struct Frozen {
    path: PathBuf,
    /// What it was before.
    was: fs::Metadata,
    names: Vec<OsString>,
}
impl Frozen {
    /// Take a directory from everyone else, and only then list it.
    fn new(path: PathBuf, was: fs::Metadata) -> std::io::Result<Self> {
        lchown(&path, Some(owner()), None)?;
        let list = || {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            let entries = fs::read_dir(&path)?;
            entries.map(|entry| Ok(entry?.file_name())).collect()
        };
        match list() {
            Ok(names) => Ok(Self { path, was, names }),
            Err(why) => {
                give_back(&path, &was, (was.uid(), was.gid()))?;
                Err(why)
            }
        }
    }
}
fn give_back(path: &Path, was: &fs::Metadata, (user, group): Ids) -> std::io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(was.mode() & 0o7777))?;
    lchown(path, Some(user), Some(group))
}

/// Give a home directory and what is in it from the old user and group of its
/// account to the new ones. Files of others, and links to other places, stay as
/// they are. A home that does not belong to the account is not touched. The
/// answer is what could not be changed; the rest is.
///
/// The user may have running processes. So each directory belongs to root alone
/// from before it is listed until everything in it is done, and those above it
/// do too. Nobody can then put another file, or a link, in the place of one
/// that is about to change, not even a process that has the directory open.
pub fn rehome(root: &Path, home: &Path, old: Ids, new: Ids) -> Result<Vec<String>> {
    if home == Path::new("/") || home.as_os_str().is_empty() {
        return Ok(vec![]);
    }
    let path = root.join(home.strip_prefix("/").map_err(|_| "invalid home")?);
    let Ok(top) = fs::symlink_metadata(&path) else {
        return Ok(vec![]);
    };
    if !top.is_dir() || top.uid() != old.0 {
        return Ok(vec![]);
    }
    let path = home_path(root, home)?;
    let ids = |m: &fs::Metadata| {
        let user = if m.uid() == old.0 { new.0 } else { m.uid() };
        let group = if m.gid() == old.1 { new.1 } else { m.gid() };
        (user, group)
    };
    let mut failed = Vec::new();
    let mut note = |path: &Path, why| failed.push(format!("{}: {why}", path.display()));
    let mut open = Vec::new();
    match Frozen::new(path.clone(), top) {
        Ok(dir) => open.push(dir),
        Err(why) => note(&path, why),
    }
    while let Some(dir) = open.last_mut() {
        let Some(name) = dir.names.pop() else {
            if let Err(why) = give_back(&dir.path, &dir.was, ids(&dir.was)) {
                note(&dir.path, why);
            }
            open.pop();
            continue;
        };
        let path = dir.path.join(name);
        let change = || {
            let m = fs::symlink_metadata(&path)?;
            if m.is_dir() {
                return Frozen::new(path.clone(), m).map(Some);
            }
            let (user, group) = ids(&m);
            if (user, group) != (m.uid(), m.gid()) {
                lchown(&path, Some(user), Some(group))?;
            }
            Ok(None)
        };
        match change() {
            Ok(inner) => open.extend(inner),
            Err(why) => note(&path, why),
        }
    }
    sync_dir(&path)?;
    Ok(failed)
}

/// The mailbox of a user, in a directory that only root or the mail group can
/// change.
pub fn mailbox(root: &Path, user: &Path) -> Result<PathBuf> {
    let mut parts = user.components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return Err("invalid name".into());
    }
    let mut dir = root.to_path_buf();
    for (part, open) in [("var", 0o022), ("mail", 0o002)] {
        dir.push(part);
        let m = io(fs::symlink_metadata(&dir)).map_err(|e| format!("{}: {e}", dir.display()))?;
        let sticky = part == "mail" && m.mode() & 0o1000 != 0;
        if !m.is_dir() || m.uid() != owner() || m.mode() & open != 0 && !sticky {
            return Err("unsafe mail directory".into());
        }
    }
    Ok(dir.join(user))
}

/// Give a mailbox to the new user ID of its user. The file that is checked is
/// the one that changes, whatever its name leads to by then.
pub fn give_mailbox(root: &Path, user: &Path, old: u32, new: u32) -> Result<()> {
    let Ok(path) = mailbox(root, user) else {
        return Ok(());
    };
    let flags = bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK;
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(flags as i32)
        .open(path)
    {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        file => io(file)?,
    };
    let m = io(file.metadata())?;
    if m.is_file() && m.nlink() == 1 && m.uid() == old {
        io(fchown(&file, Some(new), None))?;
    }
    Ok(())
}

/// The size of an entry of /var/log/faillog, which is at the user ID's place.
const FAILURE: u64 = 32;

/// Clear the count of failed logins that an earlier user of the ID left behind.
pub fn clear_failures(root: &Path, uid: u32) -> Result<()> {
    let path = root.join("var/log/faillog");
    let flags = bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK;
    let file: File = match OpenOptions::new()
        .write(true)
        .custom_flags(flags as i32)
        .open(path)
    {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        file => io(file)?,
    };
    let m = io(file.metadata())?;
    let at = u64::from(uid) * FAILURE;
    if m.is_file() && m.uid() == owner() && at < m.len() {
        io(file.write_all_at(&[0; FAILURE as usize], at))?;
    }
    Ok(())
}
