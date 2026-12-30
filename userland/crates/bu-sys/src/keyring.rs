//! The session keyring of a process, session-keyring(7), through keyctl(2). The operations
//! and the names of the special keyrings are those of that page and of keyctl(3)'s pages.
use crate::calls::{call, number};
use std::io;

const GET_KEYRING_ID: usize = 0;
const JOIN_SESSION_KEYRING: usize = 1;
const REVOKE: usize = 3;
const LINK: usize = 8;

const SESSION: isize = -3;
const USER: isize = -4;
const USER_SESSION: isize = -5;

/// An operation whose arguments are integers, or a null pointer for no name.
fn keyctl(operation: usize, a: isize, b: isize) -> io::Result<i32> {
    // SAFETY: the operations above take the IDs of keyrings, a flag, and for a new session
    // keyring a name, for which null stands for none, as keyctl(2) says.
    unsafe { call(number::KEYCTL, [operation, a as usize, b as usize, 0, 0, 0]) }.map(|value| value as i32)
}

/// Whether this process has a session keyring of its own, and not that of its user.
pub fn has_own_session() -> io::Result<bool> {
    let own = keyctl(GET_KEYRING_ID, SESSION, 0)?;
    Ok(own != keyctl(GET_KEYRING_ID, USER_SESSION, 0)?)
}
/// Start a session keyring without a name, with a link to the keyring of the user of this
/// process. The answer is its number.
pub fn start_session() -> io::Result<i32> {
    let own = keyctl(JOIN_SESSION_KEYRING, 0, 0)?;
    keyctl(LINK, USER, SESSION)?;
    Ok(own)
}
/// Make a keyring, and what only it has, useless to everybody.
pub fn revoke(keyring: i32) -> io::Result<()> {
    keyctl(REVOKE, keyring as isize, 0).map(drop)
}
