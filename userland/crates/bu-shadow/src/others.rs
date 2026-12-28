//! The accounts that this system has beside its files, from the other sources of
//! nsswitch.conf(5), such as a directory. An ID or a name that one of them has is not free. One
//! that cannot be asked may have it, so that is an error.
use super::Result;
use bu_sys::accounts::{find_users, Table, User};
use std::{io, path::Path};

/// Another root has its own files and nothing else, so nobody is asked for one.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Others(bool);

impl Others {
    pub fn of(root: &Path) -> Self {
        Self(super::is_live(root).unwrap_or(false))
    }
    fn ask<T>(self, answer: impl FnOnce() -> io::Result<Option<T>>) -> Result<Option<T>> {
        if !self.0 {
            return Ok(None);
        }
        answer().map_err(|why| bu_diag::file_error(&why).into())
    }
    pub fn uid_of(self, name: &[u8]) -> Result<Option<u32>> {
        self.ask(|| Table::Users.find_id(name))
    }
    pub fn gid_of(self, name: &[u8]) -> Result<Option<u32>> {
        self.ask(|| Table::Groups.find_id(name))
    }
    /// Whether an ID is taken. `kind` is UID or GID, as in login.defs(5).
    pub fn has(self, kind: &str, id: u32) -> Result<bool> {
        let table = if kind == "UID" { Table::Users } else { Table::Groups };
        Ok(self.ask(|| table.find_name(id))?.is_some())
    }
    /// Every account, also those of the files, beside `except`.
    pub fn users(self, except: &[u8]) -> Result<Vec<User>> {
        let mut users = self.ask(|| find_users().map(Some))?.unwrap_or_default();
        users.retain(|user| user.name != except);
        Ok(users)
    }
    /// An account beside `except` whose own group has this ID.
    pub fn of_group(self, gid: u32, except: &[u8]) -> Result<Option<User>> {
        Ok(self.users(except)?.into_iter().find(|user| user.gid == gid))
    }
}
