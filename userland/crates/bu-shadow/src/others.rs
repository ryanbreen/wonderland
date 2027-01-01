//! The accounts that this system has beside its files, from the other sources of
//! nsswitch.conf(5), such as a directory. An ID or a name that one of them has is not free.
//!
//! One that cannot be asked may have it too. What the others said counts all the same. A
//! command that gives a name or an ID to somebody then goes on, with one warning at its end,
//! as Debian's does without one. A command that removes something gets the reason, and refuses.
use super::{parse::id, path, store::Row};
use bu_messages::Message;
use bu_sys::accounts::{find_users, Table, User};
use std::{io, path::Path, sync::Mutex};

/// Another root has its own files and nothing else, so nobody is asked for one.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Others(bool);

/// Accounts, and why there can be more of them.
pub type Known = (Vec<User>, Option<Message>);

/// Why a source could not be asked, until the warning.
static UNASKED: Mutex<Option<Message>> = Mutex::new(None);

/// The warning of a command that went on without a source.
pub fn warning() -> Option<Message> {
    let why = UNASKED.lock().unwrap_or_else(|held| held.into_inner()).take()?;
    Some(bu_messages::tr!("%s, so the name or the ID can be another account's too", why))
}

impl Others {
    pub fn of(root: &Path) -> Self {
        Self(super::is_live(root).unwrap_or(false))
    }
    fn ask<T>(self, answer: impl FnOnce() -> io::Result<Option<T>>) -> Result<Option<T>, Message> {
        if !self.0 {
            return Ok(None);
        }
        answer().map_err(super::ioerr)
    }
    pub fn find_uid(self, name: &[u8]) -> Result<Option<u32>, Message> {
        self.ask(|| Table::Users.find_id(name))
    }
    /// Whether an ID is taken. `kind` is UID or GID, as in login.defs(5).
    pub fn find(self, kind: &str, id: u32) -> Result<bool, Message> {
        let table = if kind == "UID" { Table::Users } else { Table::Groups };
        Ok(self.ask(|| table.find_name(id))?.is_some())
    }

    /// The answer, or none and a warning if a source could not be asked.
    fn or_warn<T: Default>(answer: Result<T, Message>) -> T {
        answer.unwrap_or_else(|why| {
            UNASKED.lock().unwrap_or_else(|held| held.into_inner()).get_or_insert(why);
            T::default()
        })
    }
    pub fn uid_of(self, name: &[u8]) -> Option<u32> {
        Self::or_warn(self.find_uid(name))
    }
    pub fn gid_of(self, name: &[u8]) -> Option<u32> {
        Self::or_warn(self.ask(|| Table::Groups.find_id(name)))
    }
    pub fn has(self, kind: &str, id: u32) -> bool {
        Self::or_warn(self.find(kind, id))
    }

    /// Every account that is left when the one of this row goes, also those of the files.
    pub fn users(self, gone: Option<&Row>) -> Known {
        if !self.0 {
            return Known::default();
        }
        let (users, unasked) = find_users();
        (beside(users, gone), unasked.map(super::ioerr))
    }
}
/// An account that differs from the row in an ID or in its home is one of another source. It
/// stays, whatever its name is. One that does not differ is the row itself.
fn beside(mut users: Vec<User>, gone: Option<&Row>) -> Vec<User> {
    let is_gone = |user: &User, row: &Row| {
        let ids = (Some(user.uid), Some(user.gid));
        user.name == row[0] && ids == (id(&row[2]), id(&row[3])) && path(&user.home) == path(&row[5])
    };
    users.retain(|user| !gone.is_some_and(|row| is_gone(user, row)));
    users
}

/// The name of an account whose own group has this ID.
pub fn of_group((users, unasked): Known, gid: u32) -> Result<Option<Vec<u8>>, Message> {
    match (users.into_iter().find(|user| user.gid == gid), unasked) {
        (None, Some(why)) => Err(bu_messages::text!("it can be the primary group of another user: %s", why)),
        (user, _) => Ok(user.map(|user| user.name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(name: &str, uid: u32, gid: u32) -> User {
        User { name: name.into(), uid, gid, gecos: vec![], home: b"/home/a".to_vec(), shell: vec![] }
    }

    #[test]
    fn an_account_with_the_same_name_that_differs_counts() {
        let away = User { home: b"/home/b/a".to_vec(), ..user("a", 1, 5) };
        let same = User { home: b"/home/a/".to_vec(), shell: b"/s".to_vec(), ..user("a", 1, 5) };
        let left = [user("a", 2, 5), user("a", 1, 6), away, user("b", 1, 5)];
        let all: Vec<_> = [user("a", 1, 5), same].into_iter().chain(left.clone()).collect();
        let row = ["a", "x", "1", "5", "", "/home/a", ""].map(|field| field.as_bytes().to_vec()).to_vec();
        assert_eq!(beside(all.clone(), Some(&row)), left);
        assert_eq!(beside(all.clone(), None), all);
        // The group of the one that is left is not free.
        assert_eq!(of_group((beside(all, Some(&row)), None), 6), Ok(Some(b"a".to_vec())));
    }

    /// What one source said counts, whatever another one could not say.
    #[test]
    fn of_a_group() {
        let why = || Some("down".into());
        let known = || vec![user("a", 1, 5)];
        assert_eq!(of_group((known(), why()), 5), Ok(Some(b"a".to_vec())));
        assert_eq!(of_group((known(), why()), 6), Err("it can be the primary group of another user: down".into()));
        assert_eq!(of_group((known(), None), 6), Ok(None));
    }

    #[test]
    fn one_warning() {
        for why in ["first", "second"] {
            assert_eq!(Others::or_warn::<Option<u32>>(Err(why.into())), None);
        }
        assert_eq!(warning().unwrap(), "first, so the name or the ID can be another account's too");
        assert_eq!(warning(), None);
    }
}
