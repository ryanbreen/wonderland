//! POSIX account queries return owned bytes before releasing the lookup buffer.
pub mod parse;

use super::{abi, checked};
use crate::accounts::User;
use std::{
    ffi::{c_char, CStr, CString, OsString},
    io,
    os::unix::ffi::OsStringExt,
    ptr,
};

// getpwnam(3) and getpwent(3), LP64. accounts checks the UID, name, and
// home directory. memberships checks the GID and reverse lookup.
#[repr(C)]
#[derive(Default)]
struct Passwd {
    name: *const c_char,
    password: *const c_char,
    uid: u32,
    gid: u32,
    #[cfg(not(target_os = "linux"))]
    change: i64,
    #[cfg(not(target_os = "linux"))]
    class: *const c_char,
    gecos: *const c_char,
    home: *const c_char,
    shell: *const c_char,
    #[cfg(not(target_os = "linux"))]
    expire: i64,
    #[cfg(target_os = "freebsd")]
    fields: i32,
}

// getgrnam(3) and getgrent(3), LP64. accounts and memberships check
// the name and numeric ID in both directions.
#[repr(C)]
#[derive(Default)]
struct Group {
    name: *const c_char,
    password: *const c_char,
    gid: u32,
    members: *const *const c_char,
}

extern "C" {
    fn getpwuid_r(
        uid: u32,
        entry: *mut Passwd,
        buf: *mut u8,
        len: usize,
        result: *mut *mut Passwd,
    ) -> i32;
    fn getpwnam_r(
        name: *const c_char,
        entry: *mut Passwd,
        buf: *mut u8,
        len: usize,
        result: *mut *mut Passwd,
    ) -> i32;
    fn getgrgid_r(
        gid: u32,
        entry: *mut Group,
        buf: *mut u8,
        len: usize,
        result: *mut *mut Group,
    ) -> i32;
    fn getgrnam_r(
        name: *const c_char,
        entry: *mut Group,
        buf: *mut u8,
        len: usize,
        result: *mut *mut Group,
    ) -> i32;
    // getgrouplist(3), memberships. Darwin spells the 32-bit group slots int.
    fn getgrouplist(name: *const c_char, base: u32, groups: *mut u32, count: *mut i32) -> i32;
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

// The database can have long member lists. Size the scratch space on
// ERANGE, keeping pointers into it live until the record has been copied.
// An error is a database that cannot be read, and not an account that is not
// there. getpwnam(3) names ENOENT and ESRCH for the second one too.
fn find<T: Default, U>(
    read: impl Fn(&mut T, &mut [u8], &mut *mut T) -> i32,
    copy: impl FnOnce(&T) -> U,
) -> io::Result<Option<U>> {
    let mut buf = vec![0; 1024];
    loop {
        let mut entry = T::default();
        let mut found = ptr::null_mut();
        let code = read(&mut entry, &mut buf, &mut found);
        if code != abi::ERANGE {
            if code == 0 {
                return Ok((!found.is_null()).then(|| copy(&entry)));
            }
            let error = io::Error::from_raw_os_error(code);
            let is_absent = code == abi::ESRCH || error.kind() == io::ErrorKind::NotFound;
            return if is_absent { Ok(None) } else { Err(error) };
        }
        let size = buf.len();
        buf.try_reserve_exact(size)?;
        buf.resize(size * 2, 0);
    }
}

/// Copy one string field, where null means empty.
///
/// # Safety
/// `value` must be null or point to a NUL-terminated string that stays live
/// and unchanged during the call.
unsafe fn field(value: *const c_char) -> OsString {
    if value.is_null() {
        return OsString::new();
    }
    // SAFETY: the caller vouches for a non-null pointer.
    OsString::from_vec(unsafe { CStr::from_ptr(value) }.to_bytes().to_vec())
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
pub fn user_by_uid(uid: u32) -> Option<Account> {
    seek_user_by_id(uid).ok().flatten().map(Account::from)
}
pub fn user_by_name(name: &[u8]) -> Option<Account> {
    seek_user(name).ok().flatten().map(Account::from)
}
/// Add what the C library does not ask. Only that of musl leaves sources out.
#[cfg(all(target_os = "linux", target_env = "musl"))]
fn complete<T: crate::accounts::sources::Entry>(
    found: io::Result<Option<T>>,
    name: Option<&CStr>,
    id: u32,
) -> io::Result<Option<T>> {
    use crate::accounts::sources::{complete, Key};
    complete(found, name.map_or(Key::Id(id), |name| Key::Name(name.to_bytes())))
}
#[cfg(not(all(target_os = "linux", target_env = "musl")))]
fn complete<T>(found: io::Result<Option<T>>, _: Option<&CStr>, _: u32) -> io::Result<Option<T>> {
    found
}
pub(crate) fn seek_user(name: &[u8]) -> io::Result<Option<User>> {
    let Ok(name) = CString::new(name) else { return Ok(None) };
    find_user(Some(&name), 0)
}
pub(crate) fn seek_user_by_id(uid: u32) -> io::Result<Option<User>> {
    find_user(None, uid)
}
fn find_user(name: Option<&CStr>, uid: u32) -> io::Result<Option<User>> {
    let found = find(
        // SAFETY: the call reads the terminated name and writes only to the entry, the
        // result slot, and buf.len() bytes of buf, which are exclusive borrows.
        |entry, buf, result| unsafe {
            match name {
                Some(n) => getpwnam_r(n.as_ptr(), entry, buf.as_mut_ptr(), buf.len(), result),
                None => getpwuid_r(uid, entry, buf.as_mut_ptr(), buf.len(), result),
            }
        },
        // SAFETY: find calls this only after success, while buf, which holds the terminated
        // strings, is still live.
        |p| unsafe { user(p) },
    );
    complete(found, name, uid)
}
/// Copy one account record.
///
/// # Safety
/// `entry` must come from a successful getpwnam_r(3), getpwuid_r(3), or
/// getpwent(3), with the storage behind its pointers still unchanged.
unsafe fn user(entry: &Passwd) -> User {
    // SAFETY: the caller vouches for the record, whose strings are null or
    // terminated.
    unsafe {
        User {
            name: field(entry.name).into_vec(),
            uid: entry.uid,
            gid: entry.gid,
            gecos: field(entry.gecos).into_vec(),
            home: field(entry.home).into_vec(),
            shell: field(entry.shell).into_vec(),
        }
    }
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

/// Whole group records and whole tables, for accounts/database.rs.
mod tables {
    use super::*;
    use crate::accounts::Group as Entry;

    /// Copy one group record.
    ///
    /// # Safety
    /// `group` must come from a successful getgrnam_r(3), getgrgid_r(3), or
    /// getgrent(3), with the storage behind its pointers still unchanged.
    unsafe fn entry(group: &Group) -> Entry {
        let mut members = Vec::new();
        let mut next = group.members;
        // SAFETY: the list is null, or ends in a null pointer, so each step stays
        // inside it. Each pointer before that one is to a terminated string. macOS puts the list
        // anywhere in the buffer, so it is not aligned.
        unsafe {
            while !next.is_null() {
                let member = next.read_unaligned();
                if member.is_null() {
                    break;
                }
                members.push(field(member).into_vec());
                next = next.add(1);
            }
            Entry { name: field(group.name).into_vec(), gid: group.gid, members }
        }
    }
    pub fn seek_group(name: &[u8]) -> io::Result<Option<Entry>> {
        let Ok(name) = CString::new(name) else { return Ok(None) };
        let found = find(
            // SAFETY: the call reads the terminated name and writes only to the entry, the
            // result slot, and buf.len() bytes of buf, which are exclusive borrows.
            |group, buf, result| unsafe { getgrnam_r(name.as_ptr(), group, buf.as_mut_ptr(), buf.len(), result) },
            // SAFETY: find calls this only after success, while buf, which
            // holds the record's strings and list, is still live.
            |group| unsafe { entry(group) },
        );
        complete(found, Some(&name), 0)
    }
    pub fn seek_group_by_id(gid: u32) -> io::Result<Option<Entry>> {
        let found = find(
            // SAFETY: the call writes only to the entry, the result slot, and buf.len()
            // bytes of buf, which are exclusive borrows.
            |group, buf, result| unsafe { getgrgid_r(gid, group, buf.as_mut_ptr(), buf.len(), result) },
            // SAFETY: find calls this only after success, while buf, which
            // holds the record's strings and list, is still live.
            |group| unsafe { entry(group) },
        );
        complete(found, None, gid)
    }

    // getpwent(3) and getgrent(3) keep one position for the whole process, and on
    // Linux and FreeBSD one record, which getpwnam(3), getpwuid(3), getgrnam(3),
    // and getgrgid(3) also use. So one listing runs at a time, and nothing here
    // calls those four: a lookup calls the form that ends in _r.
    static LISTING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    extern "C" {
        fn setpwent();
        fn getpwent() -> *const Passwd;
        fn endpwent();
        // No result, as in <grp.h>. The getgrent(3) of macOS says int.
        fn setgrent();
        fn getgrent() -> *const Group;
        fn endgrent();
    }
    /// Every account, and why there can be more.
    pub fn all_users() -> (Vec<User>, Option<io::Error>) {
        let _one = LISTING.lock().unwrap_or_else(|held| held.into_inner());
        let mut users = Vec::new();
        // SAFETY: until endpwent, LISTING keeps every other listing out, and no other
        // call of this family is made. So each record stays unchanged until the next getpwent, and
        // it has been copied by then.
        unsafe {
            setpwent();
            while let Some(entry) = getpwent().as_ref() {
                users.push(user(entry));
            }
            endpwent();
        }
        #[cfg(all(target_os = "linux", target_env = "musl"))]
        let unasked = {
            let (more, why) = crate::accounts::sources::list();
            users.extend(more);
            why
        };
        #[cfg(not(all(target_os = "linux", target_env = "musl")))]
        let unasked = None;
        (once(users, |user: &User| &user.name), unasked)
    }
    /// The first entry of each name. The directory service of macOS lists the
    /// accounts of the two files a second time.
    pub fn once<T>(entries: impl IntoIterator<Item = T>, name: impl Fn(&T) -> &Vec<u8>) -> Vec<T> {
        let mut seen = std::collections::HashSet::new();
        entries.into_iter().filter(|entry| seen.insert(name(entry).clone())).collect()
    }
    pub fn all_groups() -> Vec<Entry> {
        let _one = LISTING.lock().unwrap_or_else(|held| held.into_inner());
        let mut groups = Vec::new();
        // SAFETY: as in all_users, for getgrent and endgrent.
        unsafe {
            setgrent();
            while let Some(group) = getgrent().as_ref() {
                groups.push(entry(group));
            }
            endgrent();
        }
        #[cfg(all(target_os = "linux", target_env = "musl"))]
        groups.extend(crate::accounts::sources::list().0);
        once(groups, |group: &Entry| &group.name)
    }
}
#[cfg(not(target_os = "macos"))]
pub(crate) use tables::once;
pub(crate) use tables::{all_groups, all_users, seek_group, seek_group_by_id};

/// The groups of the account of that name, whose own group is `gid`.
pub(crate) fn group_list(name: &[u8], gid: u32) -> io::Result<Vec<u32>> {
    // More than any of these systems lets an account have.
    const MOST: usize = 1 << 20;
    let name = CString::new(name)?;
    let mut ids = vec![0; 128];
    loop {
        let mut n = ids.len() as i32;
        // SAFETY: getgrouplist(3) reads the terminated name and writes at most n IDs, the
        // length of ids, and then n itself.
        let rc = unsafe { getgrouplist(name.as_ptr(), gid, ids.as_mut_ptr(), &mut n) };
        if rc >= 0 {
            ids.truncate(n as usize);
            #[cfg(all(target_os = "linux", target_env = "musl"))]
            for id in crate::accounts::sources::memberships(name.to_bytes()) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            return Ok(ids);
        }
        if ids.len() >= MOST {
            return Err(io::Error::other("cannot determine group list"));
        }
        // macOS 27.3 leaves the count as it was, and the others say how many
        // there are.
        ids.resize((n.max(0) as usize).clamp(ids.len() * 2, MOST), 0);
    }
}
impl Account {
    pub fn group_list(&self) -> io::Result<Vec<u32>> {
        group_list(self.name.as_encoded_bytes(), self.gid)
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
#[test]
fn short_account_buffers() {
    let mut user = Passwd::default();
    let mut group = Group::default();
    let mut byte = 0;
    // SAFETY: each call writes only to its record, its result slot, and one byte, which
    // are separate locals.
    unsafe {
        assert_eq!(
            getpwuid_r(
                session::real_uid(),
                &mut user,
                &mut byte,
                1,
                &mut ptr::null_mut()
            ),
            abi::ERANGE
        );
        assert_eq!(
            getgrgid_r(
                crate::real_gid(),
                &mut group,
                &mut byte,
                1,
                &mut ptr::null_mut()
            ),
            abi::ERANGE
        );
    }
}
