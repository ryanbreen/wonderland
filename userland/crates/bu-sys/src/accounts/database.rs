//! The accounts and groups of this system, by name and by ID.
//!
//! macOS keeps ordinary accounts in a directory service, not in /etc/passwd
//! and /etc/group, so there the C library is asked: getpwnam_r(3),
//! getpwuid_r(3), getgrnam_r(3), getgrgid_r(3), and getgrouplist(3). Linux and
//! FreeBSD have the two files, and may have a directory such as LDAP behind
//! them. The C library of FreeBSD asks it, and on Linux `sources` does. Breenix has the
//! files alone.
//!
//! A source that cannot be asked may have what the others lack. The functions whose
//! name starts with `find` say so with an error, for a command that acts because an
//! account is not there. The others answer that nobody has it.
//!
//! A command that reads a file or a root folder that its user named does not
//! belong here: that file is not this system's.

use std::io;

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
    /// `id_of`, for a command that takes the name for a number if nobody has it. The error is one
    /// that `is_untold` knows.
    pub fn named_id(self, name: &[u8]) -> io::Result<Option<u32>> {
        settled(self.find_id(name))
    }
    /// The name that an ID has.
    pub fn name_of(self, id: u32) -> Option<Vec<u8>> {
        match self {
            Self::Users => user_by_id(id).map(|user| user.name),
            Self::Groups => group_by_id(id).map(|group| group.name),
        }
    }
    /// `id_of`, with an error if a source could not be asked.
    pub fn find_id(self, name: &[u8]) -> io::Result<Option<u32>> {
        Ok(match self {
            Self::Users => find_user(name)?.map(|user| user.uid),
            Self::Groups => find_group(name)?.map(|group| group.gid),
        })
    }
    /// `name_of`, with an error if a source could not be asked.
    pub fn find_name(self, id: u32) -> io::Result<Option<Vec<u8>>> {
        Ok(match self {
            Self::Users => find_user_by_id(id)?.map(|user| user.name),
            Self::Groups => find_group_by_id(id)?.map(|group| group.name),
        })
    }
}

/// Whether an account can have this name. A colon ends it in the two files.
fn possible(name: &[u8]) -> bool {
    !name.is_empty() && !name.iter().any(|b| matches!(b, b':' | b'\n'))
}
pub fn find_user(name: &[u8]) -> io::Result<Option<User>> {
    if possible(name) { imp::user(name) } else { Ok(None) }
}
pub fn find_user_by_id(uid: u32) -> io::Result<Option<User>> {
    imp::user_by_id(uid)
}
pub fn find_group(name: &[u8]) -> io::Result<Option<Group>> {
    if possible(name) { imp::group(name) } else { Ok(None) }
}
pub fn find_group_by_id(gid: u32) -> io::Result<Option<Group>> {
    imp::group_by_id(gid)
}
/// The account of a name, for a command that takes the name for a number if nobody has it. The
/// error is one that `is_untold` knows.
pub fn named_user(name: &[u8]) -> io::Result<Option<User>> {
    settled(find_user(name))
}
/// A source that cannot be asked counts as one that does not have the entry.
fn settled<T>(found: io::Result<Option<T>>) -> io::Result<Option<T>> {
    match found {
        Err(why) if !is_untold(&why) => Ok(None),
        found => found,
    }
}
/// A source has the name, which is a number too, and does not tell its ID. The number is that of
/// somebody else then.
#[derive(Debug)]
pub(crate) struct Untold(pub String);
impl std::fmt::Display for Untold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Untold {}
/// Whether an error says that somebody has a name, and not the ID.
pub fn is_untold(why: &io::Error) -> bool {
    why.get_ref().is_some_and(|why| why.is::<Untold>())
}
pub fn user(name: &[u8]) -> Option<User> {
    find_user(name).ok().flatten()
}
pub fn user_by_id(uid: u32) -> Option<User> {
    find_user_by_id(uid).ok().flatten()
}
pub fn group(name: &[u8]) -> Option<Group> {
    find_group(name).ok().flatten()
}
pub fn group_by_id(gid: u32) -> Option<Group> {
    find_group_by_id(gid).ok().flatten()
}
/// The names of the services that nsswitch.conf(5) has for a database, or the usual ones if it has
/// no line for that.
pub fn services(config: &[u8], database: &[u8], usual: &[&str]) -> Vec<String> {
    super::switch::services(config, database, usual).into_iter().map(|service| service.name).collect()
}

/// The first entry of each key. The directory service of macOS lists the accounts of the
/// two files a second time.
pub(crate) fn once<T, K: Eq + std::hash::Hash>(entries: impl IntoIterator<Item = T>, key: impl Fn(&T) -> K) -> Vec<T> {
    let mut seen = std::collections::HashSet::new();
    entries.into_iter().filter(|entry| seen.insert(key(entry))).collect()
}
/// Every account once. One that differs in an ID or in its home comes from another source, and
/// stays when the first one goes.
#[cfg(any(test, not(target_os = "breenix")))]
pub(crate) fn distinct(users: impl IntoIterator<Item = User>) -> Vec<User> {
    once(users, |user| (user.name.clone(), user.uid, user.gid, user.home.clone()))
}
/// The first account of each name, in the system's order.
pub fn users() -> Vec<User> {
    once(imp::users().0, |user| user.name.clone())
}
/// Every account that the sources of the system list, and why there can be more, if one of
/// them could not be asked. The C library of the other systems does not tell that.
pub fn find_users() -> (Vec<User>, Option<io::Error>) {
    imp::users()
}
/// Why nobody can be sure that the system lacks an account or a group that it does not find, or
/// nothing: a directory that is down is one without the account.
pub fn doubt(table: Table) -> Option<io::Error> {
    #[cfg(target_os = "linux")]
    return match table {
        Table::Users => super::sources::doubt::<User>(),
        Table::Groups => super::sources::doubt::<Group>(),
    };
    #[cfg(not(target_os = "linux"))]
    {
        let _ = table;
        None
    }
}
/// Every group, in the system's order.
pub fn groups() -> Vec<Group> {
    imp::groups()
}

impl User {
    /// The account's own group, and then each other group that lists it.
    pub fn group_ids(&self) -> Vec<u32> {
        self.find_group_ids().0
    }
    /// The same, and why there can be more, if a source of groups could not be asked.
    pub fn find_group_ids(&self) -> (Vec<u32>, Option<io::Error>) {
        let (more, unasked) = imp::memberships(&self.name, self.gid);
        (first_of_each([vec![self.gid], more].concat()), unasked)
    }
}
/// The same for the name of an account and the ID of its own group.
#[cfg(target_os = "linux")]
pub(crate) fn group_list(name: &[u8], gid: u32) -> Vec<u32> {
    first_of_each([vec![gid], imp::memberships(name, gid).0].concat())
}
fn first_of_each(ids: Vec<u32>) -> Vec<u32> {
    once(ids, |id| *id)
}

/// The lines of the two files. A name and its IDs are enough, as with the
/// original commands on Debian 13. A line without them, and one that `#` turns
/// into a comment, is passed over.
#[cfg(any(test, not(target_os = "macos")))]
mod line {
    use super::{Group, User};
    use crate::identity::parse::id;

    // Blanks before the name, and before that of a member, do not count, as in Debian 13.
    fn name(field: Option<&[u8]>) -> Option<Vec<u8>> {
        field.filter(|name| !name.is_empty() && !name.starts_with(b"#")).map(<[u8]>::to_vec)
    }
    impl User {
        pub(crate) fn parse(line: &[u8]) -> Option<Self> {
            let mut fields = line.trim_ascii_start().split(|&b| b == b':');
            let name = name(fields.next())?;
            let uid = id(fields.nth(1)?)?;
            let gid = id(fields.next()?)?;
            let mut text = || fields.next().unwrap_or_default().to_vec();
            Some(Self { name, uid, gid, gecos: text(), home: text(), shell: text() })
        }
    }
    impl Group {
        pub(crate) fn parse(line: &[u8]) -> Option<Self> {
            let mut fields = line.trim_ascii_start().split(|&b| b == b':');
            let name = name(fields.next())?;
            let gid = id(fields.nth(1)?)?;
            let members = fields.next().unwrap_or_default().split(|&b| b == b',');
            let members = members.map(<[u8]>::trim_ascii_start).filter(|name| !name.is_empty()).map(<[u8]>::to_vec).collect();
            Some(Self { name, gid, members })
        }
    }
}

/// The groups of a file like /etc/group that list a member. As in Debian 13, a login gets
/// those of a line that `#` turns into a comment too. A line of NIS says nothing here.
#[cfg(target_os = "linux")]
pub(super) fn listing(text: &[u8], name: &[u8]) -> Vec<u32> {
    let group = |line: &[u8]| {
        let mut fields = line.trim_ascii_start().splitn(4, |&b| b == b':');
        if matches!(fields.next()?.first(), Some(b'+' | b'-')) {
            return None;
        }
        let gid = crate::identity::parse::id(fields.nth(1)?)?;
        let mut members = fields.next()?.split(|&b| b == b',').map(<[u8]>::trim_ascii_start);
        members.any(|member| member == name).then_some(gid)
    };
    text.split(|&b| b == b'\n').filter_map(group).collect()
}

/// What the two files say.
#[cfg(not(target_os = "macos"))]
mod files {
    use super::{Group, User};
    use crate::identity::parse::id;
    use std::io;

    const USERS: &str = "/etc/passwd";
    const GROUPS: &str = "/etc/group";

    /// Every line of a file that `parse` accepts. One that cannot be read has none, and the
    /// error says so.
    fn all<T>(file: &str, parse: impl Fn(&[u8]) -> Option<T>) -> (Vec<T>, Option<io::Error>) {
        match std::fs::read(file) {
            Ok(text) => (text.split(|&b| b == b'\n').filter_map(parse).collect(), None),
            Err(e) => (Vec::new(), Some(e).filter(|e| e.kind() != io::ErrorKind::NotFound)),
        }
    }
    /// The first line that is `wanted` and that `parse` accepts. Only those are
    /// parsed, because a file can have thousands.
    /// A file that is not there has none.
    fn first<T>(
        file: &str,
        wanted: impl Fn(&[u8]) -> bool,
        parse: impl Fn(&[u8]) -> Option<T>,
    ) -> io::Result<Option<T>> {
        let text = match std::fs::read(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            text => text?,
        };
        Ok(text.split(|&b| b == b'\n').filter(|line| wanted(line)).find_map(parse))
    }
    fn named(line: &[u8], name: &[u8]) -> bool {
        line.trim_ascii_start().strip_prefix(name).is_some_and(|rest| rest.starts_with(b":"))
    }
    fn numbered(line: &[u8], number: u32) -> bool {
        line.split(|&b| b == b':').nth(2).and_then(id) == Some(number)
    }

    pub fn user(name: &[u8]) -> io::Result<Option<User>> {
        first(USERS, |line| named(line, name), User::parse)
    }
    pub fn user_by_id(uid: u32) -> io::Result<Option<User>> {
        first(USERS, |line| numbered(line, uid), User::parse)
    }
    pub fn group(name: &[u8]) -> io::Result<Option<Group>> {
        first(GROUPS, |line| named(line, name), Group::parse)
    }
    pub fn group_by_id(gid: u32) -> io::Result<Option<Group>> {
        first(GROUPS, |line| numbered(line, gid), Group::parse)
    }
    pub fn users() -> (Vec<User>, Option<io::Error>) {
        all(USERS, User::parse)
    }
    pub fn groups() -> Vec<Group> {
        all(GROUPS, Group::parse).0
    }
    #[cfg(target_os = "breenix")]
    pub fn memberships(name: &[u8], _: u32) -> (Vec<u32>, Option<io::Error>) {
        let is_in = |group: &&Group| group.members.iter().any(|member| member == name);
        let (groups, unread) = all(GROUPS, Group::parse);
        (groups.iter().filter(is_in).map(|group| group.gid).collect(), unread)
    }
}

/// What the other sources of Linux say.
#[cfg(target_os = "linux")]
mod library {
    use super::super::sources::{list, memberships as listing, seek, Key};
    use super::{Group, User};
    use std::io;

    pub fn user(name: &[u8]) -> io::Result<Option<User>> {
        seek(Key::Name(name))
    }
    pub fn user_by_id(uid: u32) -> io::Result<Option<User>> {
        seek(Key::Id(uid))
    }
    pub fn group(name: &[u8]) -> io::Result<Option<Group>> {
        seek(Key::Name(name))
    }
    pub fn group_by_id(gid: u32) -> io::Result<Option<Group>> {
        seek(Key::Id(gid))
    }
    pub fn users() -> (Vec<User>, Option<io::Error>) {
        list()
    }
    pub fn groups() -> Vec<Group> {
        list().0
    }
    /// The groups that a login of this system would get, whatever gives them.
    pub fn memberships(name: &[u8], _: u32) -> (Vec<u32>, Option<io::Error>) {
        listing(name)
    }
}
/// What the C library says.
#[cfg(not(any(target_os = "breenix", target_os = "linux")))]
mod library {
    use crate::os::posix::identity::library::group_list;
    pub(super) use crate::os::posix::identity::library::{
        all_groups as groups, all_users as users, seek_group as group, seek_group_by_id as group_by_id,
        seek_user as user, seek_user_by_id as user_by_id,
    };

    /// The groups that a login of this system would get, whatever gives them.
    pub fn memberships(name: &[u8], gid: u32) -> (Vec<u32>, Option<std::io::Error>) {
        #[allow(unused_mut)]
        let (mut ids, unasked) = group_list(name, gid).map_or_else(|why| (Vec::new(), Some(why)), |ids| (ids, None));
        // macOS counts an account into its own group though that does not list
        // it. A caller that puts another group in its place gives that one up.
        #[cfg(target_os = "macos")]
        if let Some(own) = super::user(name).map(|found| found.gid).filter(|&own| own != gid) {
            if !super::group_by_id(own).is_some_and(|group| group.members.iter().any(|member| member == name)) {
                ids.retain(|&id| id != own);
            }
        }
        (ids, unasked)
    }
}

#[cfg(target_os = "breenix")]
use files as imp;
#[cfg(target_os = "macos")]
use library as imp;
/// Linux and FreeBSD: the files, and then the other sources for what they lack. A
/// commented line is no account, though some C libraries take it for one.
#[cfg(not(any(target_os = "breenix", target_os = "macos")))]
mod imp {
    pub use super::library::memberships;
    use super::{files, library, Group, User};
    use super::{distinct, once};
    use std::io;

    fn real_user(user: &User) -> bool {
        !user.name.starts_with(b"#")
    }
    fn real_group(group: &Group) -> bool {
        !group.name.starts_with(b"#")
    }
    /// What the files say, or else the library.
    fn either<T>(files: io::Result<Option<T>>, library: impl FnOnce() -> io::Result<Option<T>>) -> io::Result<Option<T>> {
        match files {
            Ok(None) => library(),
            // The library of FreeBSD reads the files too, but does not say that it cannot.
            Err(why) => library()?.map_or(Err(why), |found| Ok(Some(found))),
            found => found,
        }
    }
    pub fn user(name: &[u8]) -> io::Result<Option<User>> {
        either(files::user(name), || Ok(library::user(name)?.filter(real_user)))
    }
    pub fn user_by_id(uid: u32) -> io::Result<Option<User>> {
        either(files::user_by_id(uid), || Ok(library::user_by_id(uid)?.filter(real_user)))
    }
    pub fn group(name: &[u8]) -> io::Result<Option<Group>> {
        either(files::group(name), || Ok(library::group(name)?.filter(real_group)))
    }
    pub fn group_by_id(gid: u32) -> io::Result<Option<Group>> {
        either(files::group_by_id(gid), || Ok(library::group_by_id(gid)?.filter(real_group)))
    }
    pub fn users() -> (Vec<User>, Option<io::Error>) {
        let ((own, unread), (more, unasked)) = (files::users(), library::users());
        let all = own.into_iter().chain(more.into_iter().filter(real_user));
        (distinct(all), unread.or(unasked))
    }
    pub fn groups() -> Vec<Group> {
        let all = files::groups().into_iter().chain(library::groups().into_iter().filter(real_group));
        once(all, |group| group.name.clone())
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
        assert_eq!(Group::parse(b" g::74:a, b").unwrap().members, [b"a", b"b"]);
        // sshd's DenyGroups holds for a line like this too.
        assert_eq!(Group::parse(b"dev:*:60:bob,").unwrap().members, [b"bob"]);
        assert_eq!(Group::parse(b"g:x"), None);
        assert_eq!(Group::parse(b"#g:x:71:a"), None);
    }

    /// What Debian 13's getent initgroups says of these lines, but for the one with a plus: that
    /// has no number, and would give the group of root.
    #[cfg(target_os = "linux")]
    #[test]
    fn groups_that_list_a_member() {
        let text = b"a:x:1:b\n#c:x:2:b\n  d:x:3:x, b\ne:x:4:b \nf:x::b\n#\n+:::b\ng:x:5:b:\n:x:6:,,b\nh:x:7:bb\n";
        assert_eq!(listing(text, b"b"), [1, 2, 3, 6]);
    }

    #[test]
    fn an_account_that_differs_is_another_one() {
        let lines = [&b"a:x:1:1::/a:"[..], b"a:x:1:1:A:/a:/s", b"a:x:1:1::/b:", b"a:x:1:2::/a:", b"a:x:2:1::/a:", b"b:x:1:1::/a:"];
        let mut users: Vec<_> = lines.into_iter().filter_map(User::parse).collect();
        let all = distinct(users.clone());
        // Only the second one has nothing of its own that a command could take away.
        users.remove(1);
        assert_eq!(all, users);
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
