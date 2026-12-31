//! The keyrings of a process, keyrings(7), through keyctl(2). The operations and the names of
//! the special keyrings are those of that page and of keyctl(3)'s pages.
use crate::calls::{call, number};
use std::{ffi::CString, io};

const GET_KEYRING_ID: usize = 0;
const JOIN_SESSION_KEYRING: usize = 1;
const REVOKE: usize = 3;
const DESCRIBE: usize = 6;
const LINK: usize = 8;
const SEARCH: usize = 10;
const READ: usize = 11;
const GET_PERSISTENT: usize = 22;

/// The special keyrings, which each process has by these numbers.
pub const THREAD: i32 = -1;
pub const PROCESS: i32 = -2;
pub const SESSION_RING: i32 = -3;
pub const USER_RING: i32 = -4;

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

/// The number of the key of a type with this name, in a keyring or in one that it has.
pub fn find(ring: i32, kind: &str, name: &[u8]) -> io::Result<i32> {
    let (kind, name) = (CString::new(kind)?, CString::new(name)?);
    let text = [kind.as_ptr() as usize, name.as_ptr() as usize];
    // SAFETY: both names end with a zero and live until the call is over, and the last
    // argument is no keyring to link the key to.
    unsafe { call(number::KEYCTL, [SEARCH, ring as isize as usize, text[0], text[1], 0, 0]) }
        .map(|value| value as i32)
}
/// The keyring of a user that outlasts his sessions, persistent-keyring(7). This process has it
/// from now on.
pub fn persistent(user: u32) -> io::Result<i32> {
    keyctl(GET_PERSISTENT, user as isize, PROCESS as isize)
}
/// Have this process keep a keyring, so that it may do with it, and with what is in it, what the
/// owner may.
pub fn hold(ring: i32) -> io::Result<()> {
    keyctl(LINK, ring as isize, PROCESS as isize).map(drop)
}
/// What a key holds. For a keyring, these are the numbers of its keys.
pub fn read(key: i32) -> io::Result<Vec<u8>> {
    fetch(READ, key)
}
/// The type of a key, and its name.
pub fn describe(key: i32) -> io::Result<(String, Vec<u8>)> {
    let mut text = fetch(DESCRIBE, key)?;
    text.pop_if(|last| *last == 0);
    // type;uid;gid;permissions;name
    let mut parts = text.splitn(5, |byte| *byte == b';');
    let kind = parts.next().unwrap_or_default();
    let name = parts.nth(3).unwrap_or_default();
    Ok((String::from_utf8_lossy(kind).into_owned(), name.to_vec()))
}
/// The answer of an operation that writes into a buffer and says how much there is.
fn fetch(operation: usize, key: i32) -> io::Result<Vec<u8>> {
    // No key is larger than this, and what a server of a realm gives is far smaller.
    const MOST: usize = 1 << 20;
    let mut bytes = vec![0u8; 4096];
    loop {
        let (start, size) = (bytes.as_mut_ptr() as usize, bytes.len());
        // SAFETY: the kernel writes no more than SIZE bytes, all of which the vector has.
        let there = unsafe { call(number::KEYCTL, [operation, key as isize as usize, start, size, 0, 0]) }?;
        let there = there as usize;
        if there <= size {
            bytes.truncate(there);
            return Ok(bytes);
        }
        if there > MOST {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        bytes.resize(there, 0);
    }
}
