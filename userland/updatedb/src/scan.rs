//! A search by find, as this user or as another one.
use bu_accounts::{lookup, Account};
use bu_sys::shell::{fork, wait, Fork};
use std::{
    ffi::{OsStr, OsString},
    io::{self, BufWriter, Read, Write},
};

/// The reference runs this program, whose name is then in its messages.
const FIND: &str = "/usr/bin/find";
const REFUSED: &str = "the search could not start, so the database stays as it was";

/// The account to change to, or none for the user who runs this.
fn account(name: &OsStr) -> Result<Option<Account>, String> {
    if name.is_empty() {
        return Ok(None);
    }
    let read = |path: &str| match std::fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) => Err(format!("{path}: {}", bu_diag::file_error(&e))),
    };
    let (users, groups) = (read("/etc/passwd")?, read("/etc/group")?);
    let shown = name.to_string_lossy();
    let account =
        lookup(&users, &groups, &shown).ok_or_else(|| format!("user {shown} does not exist"))?;
    let (real, effective) = bu_sys::user_ids();
    Ok((account.uid != real || account.uid != effective).then_some(account))
}

/// The user for the local paths. Only root can be another one.
pub fn local_user(name: &OsStr) -> Result<Option<Account>, String> {
    match account(name)? {
        Some(account) if bu_sys::user_ids().1 != 0 => Err(format!(
            "only root can search as another user, such as {}",
            account.name
        )),
        account => Ok(account),
    }
}

/// The user for the network paths, which others than root search as themselves.
pub fn net_user(name: &OsStr) -> Result<Option<Account>, String> {
    if bu_sys::user_ids().1 != 0 {
        return Ok(None);
    }
    account(name)
}

/// Add what find prints with these words. It starts in the root directory. A
/// path that it cannot read is no failure, because it says so itself.
pub fn scan(args: &[OsString], user: Option<Account>, found: &mut Vec<u8>) -> Result<(), String> {
    let failed = |e: io::Error| format!("cannot search: {}", bu_diag::file_error(&e));
    std::env::set_current_dir("/").map_err(failed)?;
    // The reference gives find no other locale.
    std::env::set_var("LC_ALL", "C");
    let Some(user) = user else {
        return match find::search_as(FIND, args, found).map_err(failed)? {
            Some(_) => Ok(()),
            None => Err(REFUSED.into()),
        };
    };
    // A child takes on the user for good, so nothing that find runs can go back.
    let (mut reader, writer) = io::pipe().map_err(failed)?;
    let child = match fork().map_err(failed)? {
        Fork::Child => {
            drop(reader);
            std::process::exit(search(args, &user, writer).unwrap_or_else(|text| {
                bu_diag::Diagnostics("updatedb").error(text, 1);
                1
            }))
        }
        Fork::Parent(child) => child,
    };
    drop(writer);
    let read = reader.read_to_end(found);
    let status = wait(child, true, false).map_err(failed)?;
    read.map_err(failed)?;
    if status.is_some_and(|(_, status)| status.success()) {
        Ok(())
    } else {
        Err(REFUSED.into())
    }
}

/// The child's part: the status to end with.
fn search(args: &[OsString], user: &Account, writer: io::PipeWriter) -> Result<i32, String> {
    let failed = |e: io::Error| format!("cannot search: {}", bu_diag::file_error(&e));
    let Account {
        name,
        uid,
        gid,
        groups,
        ..
    } = user;
    bu_sys::accounts::session::take_identity(name, *uid, *gid, groups)?;
    let mut out = BufWriter::new(writer);
    let searched = find::search_as(FIND, args, &mut out).map_err(failed)?;
    out.flush().map_err(failed)?;
    Ok(i32::from(searched.is_none()))
}
