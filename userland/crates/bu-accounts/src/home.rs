//! The files of an account outside /etc: its home directory's parents and
//! owners, its mailbox, and its entry in the log of failed logins.
use crate::store::{io, owner, sync_dir};
use crate::{Result, home_path, parse};
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, fchown, lchown};
use std::path::{Component, Path, PathBuf};

/// Make the missing directories above a home, for root and with mode 0755. Those
/// that exist are held to the rules of `home_path`.
pub fn create_parents(root: &Path, home: &Path) -> Result<()> {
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

/// The user and the group of an account.
pub type Ids = (u32, u32);

/// Give a home directory and what is in it from the old user and group of its
/// account to the new ones. Files of others, and links to other places, stay as
/// they are. A home that does not belong to the account is not touched.
pub fn rehome(root: &Path, home: &Path, old: Ids, new: Ids) -> Result<()> {
    if home == Path::new("/") {
        return Ok(());
    }
    let path = root.join(home.strip_prefix("/").map_err(|_| "invalid home")?);
    let Ok(top) = fs::symlink_metadata(&path) else {
        return Ok(());
    };
    if !top.is_dir() || top.uid() != old.0 {
        return Ok(());
    }
    let path = home_path(root, home)?;
    // Nobody changes the tree through its top while this goes through it.
    io(lchown(&path, Some(owner()), None))?;
    let freeze = fs::set_permissions(&path, fs::Permissions::from_mode(0o700));
    let result = io(freeze).and_then(|()| give(&path, old, new));
    let user = if result.is_ok() { new.0 } else { old.0 };
    let group = if top.gid() == old.1 { new.1 } else { top.gid() };
    io(fs::set_permissions(
        &path,
        fs::Permissions::from_mode(top.mode() & 0o7777),
    ))?;
    io(lchown(&path, Some(user), Some(group)))?;
    result.map_err(|e| format!("cannot change the owner of files in the home directory: {e}"))
}

fn give(top: &Path, old: Ids, new: Ids) -> Result<()> {
    let mut open = vec![top.to_owned()];
    while let Some(dir) = open.pop() {
        for entry in io(fs::read_dir(&dir))? {
            let path = io(entry)?.path();
            let m = io(fs::symlink_metadata(&path))?;
            let user = (m.uid() == old.0 && old.0 != new.0).then_some(new.0);
            let group = (m.gid() == old.1 && old.1 != new.1).then_some(new.1);
            if user.is_some() || group.is_some() {
                io(lchown(&path, user, group))?;
            }
            if m.is_dir() {
                open.push(path);
            }
        }
    }
    sync_dir(top)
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

/// Make an empty mailbox, for the user and the mail group. One that exists stays.
pub fn create_mailbox(root: &Path, user: &Path, uid: u32, mail: Option<u32>) -> Result<()> {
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
    io(fchown(&file, Some(uid), mail))?;
    let mode = if mail.is_some() { 0o660 } else { 0o600 };
    io(file.set_permissions(fs::Permissions::from_mode(mode)))?;
    io(file.sync_all())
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
