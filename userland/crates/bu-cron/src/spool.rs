//! The folder of personal tables, and the checks on each table before a job runs.
//!
//! The folder is private to root, or it is Debian's: owned by root, closed to
//! others, and writable by one group with the sticky bit, so that a member of the
//! group can add a file but cannot replace another's. A table there belongs to
//! root or to the account it is named after. No component comes from a user's HOME.
//! FreeBSD's own folder is the private kind.
use bu_sys::accounts;
use std::{
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};
const FREEBSD: bool = cfg!(target_os = "freebsd");
/// The folder that `ROOT` is in, and the reference names its files from.
pub const PARENT: &str = if FREEBSD { "/var/cron" } else { "/var/spool/cron" };
pub const ROOT: &str = if FREEBSD { "/var/cron/tabs" } else { "/var/spool/cron/crontabs" };
/// Who may have a table, and who may not when that list is missing.
pub const ALLOW: &str = if FREEBSD { "/var/cron/allow" } else { "/etc/cron.allow" };
pub const DENY: &str = if FREEBSD { "/var/cron/deny" } else { "/etc/cron.deny" };
pub const LIMIT: u64 = 1024 * 1024;
pub fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn unsafe_path(path: &Path, wanted: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{}: not {wanted}", path.display()),
    )
}
pub fn directory(path: &Path, owner: u32) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != owner || meta.mode() & 0o077 != 0 {
        return Err(unsafe_path(path, "a folder of yours with mode 0700"));
    }
    Ok(())
}
/// The installed spool. The group is returned when the folder is shared with it.
pub fn installed() -> io::Result<Option<u32>> {
    let meta = fs::symlink_metadata(ROOT)?;
    let shared = meta.mode() & 0o070 != 0;
    if !meta.is_dir()
        || meta.uid() != 0
        || meta.mode() & 0o007 != 0
        || shared && meta.mode() & 0o1000 == 0
    {
        return Err(refused("not a folder of root's with mode 0700 or 1730"));
    }
    Ok(shared.then_some(meta.gid()))
}
/// The table and the ID of an account, by name or else by `uid`, or `None` when
/// the system has no such account. A name that would lead out of the folder has
/// no table.
pub fn account(wanted: Option<&OsStr>, uid: u32) -> Option<(PathBuf, u32)> {
    let user = match wanted {
        Some(name) => accounts::user(name.as_bytes()),
        None => accounts::user_by_id(uid),
    }?;
    if matches!(&user.name[..], b"." | b"..") || user.name.contains(&b'/') {
        return None;
    }
    Some((
        Path::new(ROOT).join(OsStr::from_bytes(&user.name)),
        user.uid,
    ))
}
/// Why a file is not used, in the reference's words.
#[derive(Debug)]
pub struct Refused(pub &'static str);
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Refused {}
fn refused(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, Refused(why))
}
const OWNER: &str = "WRONG FILE OWNER";
const LINKS: &str = "NUMBER OF HARD LINKS > 1";
/// A system table: a regular file of root's that nobody else can write. A symbolic
/// link to one is followed when the link belongs to root too.
pub fn read_system(path: &Path) -> io::Result<Vec<u8>> {
    if fs::symlink_metadata(path)?.uid() != 0 {
        return Err(refused(OWNER));
    }
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(refused("NOT REGULAR"));
    }
    if m.uid() != 0 {
        return Err(refused(OWNER));
    }
    if m.mode() & 0o022 != 0 {
        return Err(refused("INSECURE MODE (group/other writable)"));
    }
    if m.nlink() != 1 {
        return Err(refused(LINKS));
    }
    bounded(f)
}
/// A table in the installed spool, which belongs to root or to its account.
pub fn read_personal(path: &Path, uid: u32) -> io::Result<Vec<u8>> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags((bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(refused("NOT REGULAR"));
    }
    if m.uid() != uid && m.uid() != 0 {
        return Err(refused(OWNER));
    }
    if m.mode() & 0o177 != 0 {
        return Err(refused("INSECURE MODE (mode 0600 expected)"));
    }
    if m.nlink() != 1 {
        return Err(refused(LINKS));
    }
    bounded(f)
}
pub fn read(path: &Path, owner: u32) -> io::Result<Vec<u8>> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags((bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.uid() != owner || m.nlink() != 1 || m.mode() & 0o177 != 0 {
        return Err(unsafe_path(
            path,
            "a file of its owner's with mode 0600 and one link",
        ));
    }
    bounded(f)
}
pub fn bounded(input: impl Read) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    input.take(LIMIT + 1).read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::other("crontab too large"));
    }
    Ok(data)
}

/// The tables of a folder by name, without the copies that editors and packages leave. A folder
/// that cannot be read is told of on standard error.
pub fn folder(root: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                bu_sys::eprintln!("{root}: {}", bu_diag::file_error(&e));
            }
            return found;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        let copy = [&b"~"[..], b".rpmsave", b".rpmorig", b".rpmnew"];
        if !matches!(name[0], b'.' | b'#')
            && !copy.iter().any(|end| name.ends_with(end))
            && entry.path().is_file()
        {
            found.push(entry.path())
        }
    }
    found.sort();
    found
}
