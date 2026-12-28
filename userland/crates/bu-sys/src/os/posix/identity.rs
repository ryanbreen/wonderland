//! POSIX account queries return owned bytes before releasing the lookup buffer.
#[cfg(not(target_os = "linux"))]
pub(crate) mod library;
pub mod parse;

use super::checked;
use crate::accounts::User;
use std::{
    ffi::{CStr, OsString},
    io,
    os::unix::ffi::OsStringExt,
    ptr,
};

extern "C" {
    // macOS getgroups(2), _DARWIN_UNLIMITED_GETGROUPS. Like id -G, read
    // the default memberships, which can exceed the process credential limit.
    #[cfg_attr(target_os = "macos", link_name = "getgroups$DARWIN_EXTSN")]
    fn getgroups(count: i32, groups: *mut u32) -> i32;
    fn ttyname_r(fd: i32, buf: *mut u8, len: usize) -> i32;
}

#[derive(Debug, Clone)]
pub struct Account {
    pub name: OsString,
    pub uid: u32,
    pub gid: u32,
    pub gecos: OsString,
    pub home: OsString,
    pub shell: std::path::PathBuf,
    pub groups: Vec<u32>,
}

impl From<User> for Account {
    fn from(user: User) -> Self {
        Self {
            name: OsString::from_vec(user.name),
            uid: user.uid,
            gid: user.gid,
            gecos: OsString::from_vec(user.gecos),
            home: OsString::from_vec(user.home),
            shell: OsString::from_vec(user.shell).into(),
            groups: Vec::new(),
        }
    }
}
#[cfg(target_os = "linux")]
use crate::accounts::{
    find_group as seek_group, find_group_by_id as seek_group_by_id, find_user as seek_user,
    find_user_by_id as seek_user_by_id,
};
#[cfg(not(target_os = "linux"))]
use library::{seek_group, seek_group_by_id, seek_user, seek_user_by_id};

pub fn user_by_uid(uid: u32) -> Option<Account> {
    seek_user_by_id(uid).ok().flatten().map(Account::from)
}
pub fn user_by_name(name: &[u8]) -> Option<Account> {
    seek_user(name).ok().flatten().map(Account::from)
}
pub fn owner_name(uid: u32) -> Option<OsString> {
    find_owner(uid).ok().flatten()
}
pub fn group_name(gid: u32) -> Option<OsString> {
    find_group(gid).ok().flatten()
}
/// Nothing, if this file of accounts is there. The C libraries of Linux take a
/// missing one for a file without any accounts.
fn absent<T>(file: &str) -> io::Result<Option<T>> {
    if cfg!(target_os = "linux") {
        std::fs::metadata(file)?;
    }
    Ok(None)
}
/// The name of a user, or None if no account has the number. Accounts that cannot
/// be read are an error.
pub fn find_owner(uid: u32) -> io::Result<Option<OsString>> {
    match seek_user_by_id(uid)? {
        Some(user) => Ok(Some(OsString::from_vec(user.name))),
        None => absent("/etc/passwd"),
    }
}
/// `find_owner` for a group.
pub fn find_group(gid: u32) -> io::Result<Option<OsString>> {
    let group = seek_group_by_id(gid)?;
    group.map_or_else(|| absent("/etc/group"), |group| Ok(Some(OsString::from_vec(group.name))))
}
pub fn group_id(name: &[u8]) -> Option<u32> {
    seek_group(name).ok().flatten().map(|group| group.gid)
}

impl Account {
    pub fn group_list(&self) -> io::Result<Vec<u32>> {
        #[cfg(target_os = "linux")]
        return Ok(crate::accounts::group_list(self.name.as_encoded_bytes(), self.gid));
        #[cfg(not(target_os = "linux"))]
        library::group_list(self.name.as_encoded_bytes(), self.gid)
    }
}

/// How many groups setgroups(2) takes, the effective one included, though
/// getgrouplist(3) can give more.
#[cfg(target_os = "macos")]
pub(crate) fn credential_limit() -> io::Result<usize> {
    // The key is NGROUPS_MAX in os/config.rs.
    let limit = crate::configuration::system(3)?.and_then(|n| usize::try_from(n).ok());
    limit.ok_or(io::ErrorKind::Unsupported.into())
}

/// Limit automatic memberships only. Explicit lists must reach setgroups intact.
/// The first group is the one to run as.
#[cfg(target_os = "macos")]
pub fn limit_credential_groups(mut groups: Vec<u32>) -> io::Result<Vec<u32>> {
    groups.truncate(credential_limit()?);
    Ok(groups)
}

#[cfg(target_os = "macos")]
#[test]
fn credential_group_limit() {
    let output = std::process::Command::new("/usr/bin/getconf")
        .arg("NGROUPS_MAX")
        .output()
        .unwrap();
    assert!(output.status.success());
    let limit: u32 = std::str::from_utf8(&output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let groups = (0..=limit).collect();
    assert_eq!(
        limit_credential_groups(groups).unwrap(),
        (0..limit).collect::<Vec<_>>()
    );
}

pub mod session {
    use super::*;
    use std::{fs, os::unix::fs::MetadataExt, path::Path};

    pub fn real_uid() -> u32 {
        crate::user_ids().0
    }

    pub fn account_by_uid(root: &Path, uid: u32) -> Option<Account> {
        if root != Path::new("/") {
            return None;
        }
        let mut account = user_by_uid(uid)?;
        account.groups = account.group_list().ok()?;
        Some(account)
    }

    pub fn terminal_name(fd: i32) -> Option<OsString> {
        let mut buf = [0; 4096];
        // SAFETY: ttyname_r(3) checks fd and writes at most buf.len() bytes to that private
        // buffer.
        if unsafe { ttyname_r(fd, buf.as_mut_ptr(), buf.len()) } != 0 {
            return None;
        }
        let path = CStr::from_bytes_until_nul(&buf).ok()?.to_bytes();
        Some(OsString::from_vec(path.strip_prefix(b"/dev/")?.to_vec()))
    }

    pub fn terminal_owner(fd: i32) -> Option<u32> {
        Some(
            fs::metadata(Path::new("/dev").join(terminal_name(fd)?))
                .ok()?
                .uid(),
        )
    }

    pub fn groups() -> io::Result<Vec<u32>> {
        // SAFETY: given a count of 0, getgroups(2) leaves the list alone and returns the
        // number of groups.
        let count = unsafe { getgroups(0, ptr::null_mut()) };
        checked(count)?;
        let mut list = vec![0; count as usize];
        if count > 0 {
            // SAFETY: getgroups(2) writes at most count IDs, the length of the private list.
            let used = unsafe { getgroups(count, list.as_mut_ptr()) };
            checked(used)?;
            list.truncate(used as usize);
        }
        Ok(list)
    }
}
