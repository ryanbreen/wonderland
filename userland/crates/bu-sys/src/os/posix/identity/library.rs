//! What the C library of macOS and FreeBSD says of accounts and groups. On Linux the sources of
//! accounts/sources.rs answer, without a library.
use super::User;
use crate::os::abi;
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
    change: i64,
    class: *const c_char,
    gecos: *const c_char,
    home: *const c_char,
    shell: *const c_char,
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

pub fn seek_user(name: &[u8]) -> io::Result<Option<User>> {
    let Ok(name) = CString::new(name) else { return Ok(None) };
    find_user(Some(&name), 0)
}
pub fn seek_user_by_id(uid: u32) -> io::Result<Option<User>> {
    find_user(None, uid)
}
fn find_user(name: Option<&CStr>, uid: u32) -> io::Result<Option<User>> {
    find(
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
    )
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

/// Whole group records and whole tables, for accounts/database.rs.
mod tables {
    use super::*;
    use crate::accounts::{
        database::{distinct, once},
        Group as Entry,
    };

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
        find(
            // SAFETY: the call reads the terminated name and writes only to the entry, the
            // result slot, and buf.len() bytes of buf, which are exclusive borrows.
            |group, buf, result| unsafe { getgrnam_r(name.as_ptr(), group, buf.as_mut_ptr(), buf.len(), result) },
            // SAFETY: find calls this only after success, while buf, which
            // holds the record's strings and list, is still live.
            |group| unsafe { entry(group) },
        )
    }
    pub fn seek_group_by_id(gid: u32) -> io::Result<Option<Entry>> {
        find(
            // SAFETY: the call writes only to the entry, the result slot, and buf.len()
            // bytes of buf, which are exclusive borrows.
            |group, buf, result| unsafe { getgrgid_r(gid, group, buf.as_mut_ptr(), buf.len(), result) },
            // SAFETY: find calls this only after success, while buf, which
            // holds the record's strings and list, is still live.
            |group| unsafe { entry(group) },
        )
    }

    // getpwent(3) and getgrent(3) keep one position for the whole process, and on
    // FreeBSD one record, which getpwnam(3), getpwuid(3), getgrnam(3),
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
        (distinct(users), None)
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
        once(groups, |group: &Entry| group.name.clone())
    }
}
pub use tables::{all_groups, all_users, seek_group, seek_group_by_id};

/// The groups of the account of that name, whose own group is `gid`.
pub fn group_list(name: &[u8], gid: u32) -> io::Result<Vec<u32>> {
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
                crate::user_ids().0,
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
