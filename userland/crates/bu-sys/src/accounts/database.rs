//! The accounts and groups of this system, by name and by ID.
//!
//! macOS keeps ordinary accounts in a directory service, not in /etc/passwd
//! and /etc/group, so there the C library is asked: getpwnam_r(3),
//! getpwuid_r(3), getgrnam_r(3), getgrgid_r(3), and getgrouplist(3). Linux and
//! FreeBSD have the two files, and may have a directory such as LDAP behind
//! them, which their C library asks. Breenix has the files alone.
//!
//! A command that reads a file or a root folder that its user named does not
//! belong here: that file is not this system's.

/// An account, as passwd(5) describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: Vec<u8>,
    pub uid: u32,
    pub gid: u32,
    pub gecos: Vec<u8>,
    pub home: Vec<u8>,
    pub shell: Vec<u8>,
}

/// A group, as group(5) describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: Vec<u8>,
    pub gid: u32,
    pub members: Vec<Vec<u8>>,
}

/// Which of the two an ID or a name is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    Users,
    Groups,
}

impl Table {
    /// The ID that a name has. A number is a name like any other here.
    pub fn id_of(self, name: &[u8]) -> Option<u32> {
        match self {
            Self::Users => user(name).map(|user| user.uid),
            Self::Groups => group(name).map(|group| group.gid),
        }
    }
    /// The name that an ID has.
    pub fn name_of(self, id: u32) -> Option<Vec<u8>> {
        match self {
            Self::Users => user_by_id(id).map(|user| user.name),
            Self::Groups => group_by_id(id).map(|group| group.name),
        }
    }
}

/// Whether an account can have this name. A colon ends it in the two files.
fn possible(name: &[u8]) -> bool {
    !name.is_empty() && !name.iter().any(|b| matches!(b, b':' | b'\n'))
}
pub fn user(name: &[u8]) -> Option<User> {
    possible(name).then(|| imp::user(name))?
}
pub fn user_by_id(uid: u32) -> Option<User> {
    imp::user_by_id(uid)
}
pub fn group(name: &[u8]) -> Option<Group> {
    possible(name).then(|| imp::group(name))?
}
pub fn group_by_id(gid: u32) -> Option<Group> {
    imp::group_by_id(gid)
}
/// Every account, in the system's order.
pub fn users() -> Vec<User> {
    imp::users()
}
/// Every group, in the system's order.
pub fn groups() -> Vec<Group> {
    imp::groups()
}

impl User {
    /// The account's own group, and then each other group that lists it.
    pub fn group_ids(&self) -> Vec<u32> {
        let mut ids = vec![self.gid];
        for gid in imp::memberships(self) {
            if !ids.contains(&gid) {
                ids.push(gid);
            }
        }
        ids
    }
}

/// The lines of the two files. A name and its IDs are enough, as with the
/// original commands on Debian 13. A line without them, and one that `#` turns
/// into a comment, is passed over.
#[cfg(any(test, not(target_os = "macos")))]
mod line {
    use super::{Group, User};
    use crate::identity::parse::id;

    fn name(field: Option<&[u8]>) -> Option<Vec<u8>> {
        field.filter(|name| !name.is_empty() && !name.starts_with(b"#")).map(<[u8]>::to_vec)
    }
    impl User {
        pub(super) fn parse(line: &[u8]) -> Option<Self> {
            let mut fields = line.split(|&b| b == b':');
            let name = name(fields.next())?;
            let uid = id(fields.nth(1)?)?;
            let gid = id(fields.next()?)?;
            let mut text = || fields.next().unwrap_or_default().to_vec();
            Some(Self { name, uid, gid, gecos: text(), home: text(), shell: text() })
        }
    }
    impl Group {
        pub(super) fn parse(line: &[u8]) -> Option<Self> {
            let mut fields = line.split(|&b| b == b':');
            let name = name(fields.next())?;
            let gid = id(fields.nth(1)?)?;
            let members = fields.next().unwrap_or_default().split(|&b| b == b',');
            let members = members.filter(|name| !name.is_empty()).map(<[u8]>::to_vec).collect();
            Some(Self { name, gid, members })
        }
    }
}

/// What the two files say.
#[cfg(not(target_os = "macos"))]
mod files {
    use super::{Group, User};
    use crate::identity::parse::id;

    const USERS: &str = "/etc/passwd";
    const GROUPS: &str = "/etc/group";

    /// Every line of a file that `parse` accepts. One that cannot be read has none.
    fn all<T>(file: &str, parse: impl Fn(&[u8]) -> Option<T>) -> Vec<T> {
        let text = std::fs::read(file).unwrap_or_default();
        text.split(|&b| b == b'\n').filter_map(parse).collect()
    }
    /// The first line that is `wanted` and that `parse` accepts. Only those are
    /// parsed, because a file can have thousands.
    fn first<T>(file: &str, wanted: impl Fn(&[u8]) -> bool, parse: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
        let text = std::fs::read(file).ok()?;
        text.split(|&b| b == b'\n').filter(|line| wanted(line)).find_map(parse)
    }
    fn named(line: &[u8], name: &[u8]) -> bool {
        line.strip_prefix(name).is_some_and(|rest| rest.starts_with(b":"))
    }
    fn numbered(line: &[u8], number: u32) -> bool {
        line.split(|&b| b == b':').nth(2).and_then(id) == Some(number)
    }

    pub fn user(name: &[u8]) -> Option<User> {
        first(USERS, |line| named(line, name), User::parse)
    }
    pub fn user_by_id(uid: u32) -> Option<User> {
        first(USERS, |line| numbered(line, uid), User::parse)
    }
    pub fn group(name: &[u8]) -> Option<Group> {
        first(GROUPS, |line| named(line, name), Group::parse)
    }
    pub fn group_by_id(gid: u32) -> Option<Group> {
        first(GROUPS, |line| numbered(line, gid), Group::parse)
    }
    pub fn users() -> Vec<User> {
        all(USERS, User::parse)
    }
    pub fn groups() -> Vec<Group> {
        all(GROUPS, Group::parse)
    }
    #[cfg(target_os = "breenix")]
    pub fn memberships(user: &User) -> Vec<u32> {
        groups().iter().filter(|group| group.members.contains(&user.name)).map(|group| group.gid).collect()
    }
}

/// What the C library says.
#[cfg(not(target_os = "breenix"))]
mod library {
    use super::User;
    pub(super) use crate::os::posix::identity::{all_groups as groups, all_users as users, group, group_by_id};
    use crate::os::posix::identity::{group_list, user_by_name, user_by_uid, Account};
    use std::os::unix::ffi::OsStringExt;

    impl From<Account> for User {
        fn from(account: Account) -> Self {
            Self {
                name: account.name.into_vec(),
                uid: account.uid,
                gid: account.gid,
                gecos: account.gecos.into_vec(),
                home: account.home.into_vec(),
                shell: account.shell.into_os_string().into_vec(),
            }
        }
    }
    pub fn user(name: &[u8]) -> Option<User> {
        user_by_name(name).map(User::from)
    }
    pub fn user_by_id(uid: u32) -> Option<User> {
        user_by_uid(uid).map(User::from)
    }
    /// The groups that a login of this system would get, whatever gives them. On
    /// Debian 13 those include one whose line in /etc/group is commented out.
    pub fn memberships(user: &User) -> Vec<u32> {
        #[allow(unused_mut)]
        let mut ids = group_list(&user.name, user.gid).unwrap_or_default();
        // macOS counts an account into its own group though that does not list
        // it. A caller that puts another group in its place gives that one up.
        #[cfg(target_os = "macos")]
        if let Some(own) = self::user(&user.name).map(|found| found.gid).filter(|&own| own != user.gid) {
            if !group_by_id(own).is_some_and(|group| group.members.contains(&user.name)) {
                ids.retain(|&id| id != own);
            }
        }
        ids
    }
}

#[cfg(target_os = "breenix")]
use files as imp;
#[cfg(target_os = "macos")]
use library as imp;
/// Linux and FreeBSD: the files, and then the C library for what they lack. A
/// commented line is no account, though some C libraries take it for one.
#[cfg(not(any(target_os = "breenix", target_os = "macos")))]
mod imp {
    pub use super::library::memberships;
    use super::{files, library, Group, User};
    use crate::os::posix::identity::once;

    fn real_user(user: &User) -> bool {
        !user.name.starts_with(b"#")
    }
    fn real_group(group: &Group) -> bool {
        !group.name.starts_with(b"#")
    }
    pub fn user(name: &[u8]) -> Option<User> {
        files::user(name).or_else(|| library::user(name).filter(real_user))
    }
    pub fn user_by_id(uid: u32) -> Option<User> {
        files::user_by_id(uid).or_else(|| library::user_by_id(uid).filter(real_user))
    }
    pub fn group(name: &[u8]) -> Option<Group> {
        files::group(name).or_else(|| library::group(name).filter(real_group))
    }
    pub fn group_by_id(gid: u32) -> Option<Group> {
        files::group_by_id(gid).or_else(|| library::group_by_id(gid).filter(real_group))
    }
    pub fn users() -> Vec<User> {
        let all = files::users().into_iter().chain(library::users().into_iter().filter(real_user));
        once(all, |user| &user.name)
    }
    pub fn groups() -> Vec<Group> {
        let all = files::groups().into_iter().chain(library::groups().into_iter().filter(real_group));
        once(all, |group| &group.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_and_ids_are_enough() {
        // What getent(1) and chown(1) of Debian 13 accept.
        let user = User::parse(b"s:x:72:73").unwrap();
        assert_eq!((user.uid, user.gid, &user.home[..]), (72, 73, &b""[..]));
        let user = User::parse(b"a\xff:*:0:5:G:/h:/s").unwrap();
        assert_eq!((&user.name[..], &user.gecos[..], &user.home[..], &user.shell[..]), (&b"a\xff"[..], &b"G"[..], &b"/h"[..], &b"/s"[..]));
        for line in [&b""[..], b"s:x:71", b":x:1:1::/:/", b"s:x::76:g:/h:/s", b"s:x:4294967295:1::/:/", b"#s:x:1:1::/:/"] {
            assert_eq!(User::parse(line), None);
        }
        assert_eq!(Group::parse(b"g:x:71").unwrap().members, [[0u8; 0]; 0]);
        assert_eq!(Group::parse(b"g::74:a,b").unwrap().members, [b"a", b"b"]);
        // sshd's DenyGroups holds for a line like this too.
        assert_eq!(Group::parse(b"dev:*:60:bob,").unwrap().members, [b"bob"]);
        assert_eq!(Group::parse(b"g:x"), None);
        assert_eq!(Group::parse(b"#g:x:71:a"), None);
    }

    #[test]
    fn this_account_by_name_and_by_id() {
        let uid = crate::user_ids().0;
        let user = user_by_id(uid).unwrap();
        assert_eq!(Table::Users.id_of(&user.name), Some(uid));
        assert_eq!(Table::Users.name_of(uid).as_ref(), Some(&user.name));
        assert!(users().contains(&user));
        let group = group_by_id(user.gid).unwrap();
        assert_eq!(Table::Groups.id_of(&group.name), Some(user.gid));
        assert_eq!(user.group_ids()[0], user.gid);
        assert_eq!(super::user(b""), None);
        assert_eq!(super::user(&[&user.name[..], b":x"].concat()), None);
        assert_eq!(super::group(b"no such group"), None);
    }

    /// Another group in the place of an account's own replaces that.
    #[test]
    fn another_group_of_its_own() {
        let user = user_by_id(crate::user_ids().0).unwrap();
        let (own, other) = (user.gid, u32::MAX - 7);
        if group_by_id(own).unwrap().members.contains(&user.name) {
            return;
        }
        let ids = User { gid: other, ..user }.group_ids();
        assert_eq!((ids[0], ids.contains(&own)), (other, false));
    }

    /// macOS writes this account's ID as -2, and the kernel's is unsigned.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_negative_id() {
        assert_eq!(Table::Users.id_of(b"nobody"), Some(u32::MAX - 1));
        assert_eq!(Table::Users.name_of(u32::MAX - 1).as_deref(), Some(&b"nobody"[..]));
        assert_eq!(Table::Groups.id_of(b"nobody"), Some(u32::MAX - 1));
    }
}
