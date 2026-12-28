//! The accounts that this system has beside its files, from the other sources of
//! nsswitch.conf(5), such as a directory. An ID or a name that one of them has is not free.
//!
//! One that cannot be asked may have it too. What the others said counts all the same. A
//! command that gives a name or an ID to somebody then goes on, with one warning at its end,
//! as Debian's does without one. A command that removes something gets the reason, and refuses.
use bu_sys::accounts::{find_users, Table, User};
use std::{io, path::Path, sync::Mutex};

/// Another root has its own files and nothing else, so nobody is asked for one.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Others(bool);

/// Accounts, and why there can be more of them.
pub type Known = (Vec<User>, Option<String>);

/// Why a source could not be asked, until the warning.
static UNASKED: Mutex<Option<String>> = Mutex::new(None);

/// The warning of a command that went on without a source.
pub fn warning() -> Option<String> {
    let why = UNASKED.lock().unwrap_or_else(|held| held.into_inner()).take()?;
    Some(format!("{why}, so the name or the ID can be another account's too"))
}

impl Others {
    pub fn of(root: &Path) -> Self {
        Self(super::is_live(root).unwrap_or(false))
    }
    fn ask<T>(self, answer: impl FnOnce() -> io::Result<Option<T>>) -> Result<Option<T>, String> {
        if !self.0 {
            return Ok(None);
        }
        answer().map_err(|why| bu_diag::file_error(&why))
    }
    pub fn find_uid(self, name: &[u8]) -> Result<Option<u32>, String> {
        self.ask(|| Table::Users.find_id(name))
    }
    /// Whether an ID is taken. `kind` is UID or GID, as in login.defs(5).
    pub fn find(self, kind: &str, id: u32) -> Result<bool, String> {
        let table = if kind == "UID" { Table::Users } else { Table::Groups };
        Ok(self.ask(|| table.find_name(id))?.is_some())
    }

    /// The answer, or none and a warning if a source could not be asked.
    fn or_warn<T: Default>(answer: Result<T, String>) -> T {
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

    /// Every account beside the one with this name and this ID, also those of the files. The
    /// same name with another ID is another account.
    pub fn users(self, name: &[u8], uid: u32) -> Known {
        if !self.0 {
            return Known::default();
        }
        let (users, unasked) = find_users();
        (beside(users, name, uid), unasked.map(|why| bu_diag::file_error(&why)))
    }
}
fn beside(mut users: Vec<User>, name: &[u8], uid: u32) -> Vec<User> {
    users.retain(|user| (&user.name[..], user.uid) != (name, uid));
    users
}

/// The name of an account whose own group has this ID.
pub fn of_group((users, unasked): Known, gid: u32) -> Result<Option<Vec<u8>>, String> {
    match (users.into_iter().find(|user| user.gid == gid), unasked) {
        (None, Some(why)) => Err(format!("it can be the primary group of another user: {why}")),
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
    fn an_account_with_the_same_name_and_another_id_counts() {
        let all = vec![user("a", 1, 5), user("a", 2, 6), user("b", 1, 5)];
        assert_eq!(beside(all, b"a", 1), [user("a", 2, 6), user("b", 1, 5)]);
    }

    /// What one source said counts, whatever another one could not say.
    #[test]
    fn of_a_group() {
        let why = || Some("down".to_string());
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
