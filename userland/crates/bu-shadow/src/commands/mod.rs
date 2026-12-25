//! Set-ID entry points never follow a caller-selected database path. Ordinary
//! fixture binaries have no authority beyond that of the prefix owner.
use super::*;
use bu_sys::accounts::session::{self, Secret};
use std::io::{self, Write};
pub(super) mod adduser;
mod batch;
mod convert;
pub(super) use batch::aging;
pub(super) mod deluser;
mod editor;
mod faillog;
mod groups;
mod locks;
mod logins;
pub(crate) mod passwords;
pub(super) use locks::locked;
mod porttime;
mod profile;
#[cfg(test)]
mod tests;

// Offline account commands must never consult the host's /etc/localtime.
fn zone(root: &Path) -> bu_time::Zone {
    if root == Path::new("/") {
        return bu_utmp::zone();
    }
    fs::read(root.join("etc/localtime"))
        .ok()
        .and_then(|data| bu_time::Zone::tzif(&data).ok())
        .unwrap_or_else(bu_time::Zone::utc)
}

fn one<'a>(a: &'a Args) -> Result<&'a [u8]> {
    match a.0.operands.as_slice() {
        [login] => name(login.as_bytes()),
        _ => Err(Kind::Combination.with("expected one name")),
    }
}
fn caller(db: &Db, uid: u32) -> Result<&Row> {
    db.users
        .iter()
        .find(|r| parse::id(&r[2]) == Some(uid))
        .ok_or_else(|| "no account for caller".into())
}

fn target<'a>(db: &'a Db, a: &Args, uid: u32) -> Result<&'a [u8]> {
    let user = match a.0.operands.as_slice() {
        [] => caller(db, uid)?,
        [login] => {
            if let Some(id) = parse::id(login.as_bytes()) {
                caller(db, id)?
            } else {
                &db.users[user_row(&db.users, login.as_bytes())?]
            }
        }
        _ => return Err(Kind::Combination.with("expected one name")),
    };
    if uid != 0 && number(&user[2])? != uid {
        return Err("may change only your own account".into());
    }
    Ok(&user[0])
}

fn snapshot(root: &Path) -> Result<Db> {
    let _lock = ac::Lock::acquire_prefix(root)?;
    let db = Db::load(root)?;
    db.validate_edit()?;
    Ok(db)
}

/// Whether the accounts of the running system are in files at all.
pub fn has_account_files() -> Result<()> {
    if cfg!(target_os = "macos") {
        let why = "the accounts of macOS are not in /etc/passwd, so this command cannot read or change them";
        return Err(format!("{why}; use dscl(1) or sysadminctl(8)").into());
    }
    Ok(())
}

pub(super) fn execute(tool: &str, a: &Args) -> Result<()> {
    let (real, effective) = bu_sys::user_ids();
    let offline = a.has("root") || a.has("prefix");
    if (real != effective
        && (offline
            || effective != 0
            || !matches!(
                tool,
                "passwd" | "chfn" | "chsh" | "newgrp" | "gpasswd" | "expiry"
            )))
        || bu_sys::real_gid() != bu_sys::effective_gid()
    {
        return Err("elevated invocation refused".into());
    }
    if matches!(tool, "newgrp" | "sg") && !offline {
        groups::require_listed(a)?;
    }
    if !offline {
        has_account_files()?;
    }
    if tool == "sg" {
        return groups::forward(a);
    }
    if tool == "lslogins" {
        return logins::run(&root_path(a)?, a);
    }
    if !offline && effective != 0 {
        return Err("root required".into());
    }
    let root = root_path(a)?;
    let live = is_live(&root)?;
    if live {
        has_account_files()?;
    }
    trusted(&root)?;
    if live && effective != 0 {
        return Err("root required".into());
    }
    let uid = if live { real } else { 0 };
    if matches!(
        tool,
        "pwconv"
            | "pwunconv"
            | "grpconv"
            | "grpunconv"
            | "faillog"
            | "logoutd"
            | "groupmems"
            | "expiry"
            | "chgpasswd"
    ) && !a.0.operands.is_empty()
    {
        return Err(Kind::Combination.with("unexpected operand"));
    }
    match tool {
        "logoutd" => return porttime::run(&root, offline),
        "faillog" => return faillog::run(&root, a),
        "pwconv" | "pwunconv" | "grpconv" | "grpunconv" => return convert::run(&root, tool, live),
        _ => {}
    }
    if tool == "newgrp" {
        return groups::enter(a, uid, None);
    }
    if tool == "chsh" && a.has("list-shells") {
        return profile::list(&root, a);
    }
    bu_sys::replace_umask(0o077);
    // groupmems can supply a missing protected row for its target. Keep the
    // original snapshot intact for the write lock's comparison.
    let old = if tool == "groupmems" && !a.has("list") {
        let _lock = ac::Lock::acquire_prefix(&root)?;
        Db::load(&root)?
    } else {
        snapshot(&root)?
    };
    if matches!(tool, "vipw" | "vigr") {
        return guarded(&root, &old, |dir| editor::edit(&root, tool, a, &old, dir));
    }
    let mut db = old.clone();
    let label = match tool {
        "passwd" if a.has("all") => return passwords::all(&db, a, uid),
        // Only the password itself and the report have the caller as a default,
        // so that a name left out never changes the entry of root.
        "passwd" if passwords::updates(a) && a.0.operands.is_empty() => {
            return Err(Kind::Combination.with("expected one name"));
        }
        "passwd" | "chfn" | "chsh" => target(&old, a, uid)?,
        "chpasswd" | "chgpasswd" | "newusers" => b"-",
        "expiry" => &caller(&old, uid)?[0],
        "groupmems" => match a.get("group") {
            Some(group) => name(group)?,
            None => {
                let gid = &caller(&old, uid)?[3];
                &old.groups
                    .iter()
                    .find(|g| g[2] == *gid)
                    .ok_or("unknown group")?[0]
            }
        },
        "adduser" => name(a.0.operands.first().ok_or(Kind::Combination.with("expected one name"))?.as_bytes())?,
        _ => one(a)?,
    };
    // No terminal, pipe input, or password derivation under the write lock.
    let mut action = || {
        let mut homes = None;
        let mut files = edit::Files::default();
        match tool {
            "passwd" => passwords::change(&mut db, a, uid, label)?,
            "chpasswd" => passwords::batch(&mut db, a)?,
            "chgpasswd" => batch::groups(&mut db, a)?,
            "newusers" => homes = Some(batch::users(&root, &mut db, a)?),
            "groupmems" => batch::membership(&mut db, a, label)?,
            "expiry" => batch::expiry(&mut db, a, uid, label)?,
            "chsh" | "chfn" => profile::change(&root, &mut db, tool, a, uid, label)?,
            "gpasswd" => groups::manage(&mut db, a, uid, label)?,
            "adduser" => files = adduser::prepare(&mut db, a, label)?,
            _ => return Err("unknown account operation".into()),
        }
        // Another program's lock stops passwd also when the entry is as asked.
        let locks = tool == "passwd" && passwords::updates(a);
        if old == db && homes.is_none() && !locks {
            return Ok(());
        }
        guarded(&root, &old, |_| {
            let made = match tool {
                "adduser" => adduser::create(&root, &db, a, label, &files)?,
                _ => match homes {
                    Some(homes) => batch::homes(&root, &db, homes)?,
                    None => ac::Made::default(),
                },
            };
            if old != db {
                publish(&root, &old, &db)?;
            }
            made.keep();
            files.after(&root, tool)
        })
    };
    let result = action();
    let login = std::str::from_utf8(label).unwrap_or("-");
    if live && !a.has("status") {
        ac::audit(&root, tool, login, result.is_ok());
    }
    result?;
    if tool == "gpasswd" {
        let group = shown(label);
        if let Some(user) = a.get("add") {
            bu_sys::println!("Adding user {} to group {group}", shown(user));
        } else if let Some(user) = a.get("delete") {
            bu_sys::println!("Removing user {} from group {group}", shown(user));
        }
    }
    if tool == "passwd" && !a.has("status") {
        if passwords::asks(a) && a.has("stdin") {
            // Like the original, this says only what goes wrong.
        } else if passwords::asks(a) {
            bu_sys::eprintln!("passwd: password updated successfully");
        } else if !a.has("quiet") {
            bu_sys::println!("passwd: password changed.");
        }
    }
    Ok(())
}

/// Set an aged-out password during a login or su. `old` has authenticated the
/// account. A change of the account since then fails the update.
pub fn renew(login: &str, old: &Secret, new: &Secret) -> ac::Result<()> {
    if old.0 == new.0 {
        return Err("the new password must differ from the old one".into());
    }
    let root = Path::new("/");
    trusted(root)?;
    let mask = bu_sys::replace_umask(0o077);
    let update = || {
        let before = snapshot(root)?;
        let mut db = before.clone();
        renew_row(&mut db, login, old, new)?;
        guarded(root, &before, |_| publish(root, &before, &db))
    };
    let result = update();
    bu_sys::replace_umask(mask);
    ac::audit(root, "passwd", login, result.is_ok());
    result.map_err(String::from)
}

fn renew_row(db: &mut Db, login: &str, old: &Secret, new: &Secret) -> Result<()> {
    let row = lookup(&db.passwords, name(login.as_bytes())?)?;
    passwords::verify(&db.passwords[row][1], old)?;
    db.passwords[row][1] = passwords::chosen(new)?;
    db.passwords[row][2] = ac::today().to_string().into_bytes();
    Ok(())
}

/// Set the first password of an account without one yet: its shadow field is
/// empty or exactly `!`, the lock an install leaves. Any other field (a hash,
/// `*`, or an administrator's lock in front of a hash) is left alone. A change
/// of the account files after they were read fails the update, so it keeps a
/// password set meanwhile.
pub fn first_password(login: &str, new: &Secret) -> ac::Result<()> {
    let root = Path::new("/");
    trusted(root)?;
    let mask = bu_sys::replace_umask(0o077);
    let update = || {
        let before = snapshot(root)?;
        let mut db = before.clone();
        first_row(&mut db, login, new)?;
        guarded(root, &before, |_| publish(root, &before, &db))
    };
    let result = update();
    bu_sys::replace_umask(mask);
    ac::audit(root, "passwd", login, result.is_ok());
    result.map_err(String::from)
}

fn first_row(db: &mut Db, login: &str, new: &Secret) -> Result<()> {
    let row = lookup(&db.passwords, name(login.as_bytes())?)?;
    if !matches!(db.passwords[row][1].as_slice(), b"" | b"!") {
        return Err("the account already has a password or is locked".into());
    }
    db.passwords[row][1] = passwords::chosen(new)?;
    db.passwords[row][2] = ac::today().to_string().into_bytes();
    Ok(())
}

fn publish(root: &Path, old: &Db, db: &Db) -> Result<()> {
    publish_at(root, old, db, &mut ac::journal::no_hook)
}

/// Run under `guarded`. Until the commit, the loss of this process leads to
/// the original files.
fn publish_at(root: &Path, old: &Db, db: &Db, hook: ac::journal::Hook) -> Result<()> {
    db.preflight()?;
    let mut old = old.clone();
    if old.secrets.is_none() && db.secrets.is_some() {
        // First use on a system without gshadow. This locked mirror of the
        // old groups stays if the edit is undone.
        let bytes = encode(groups::protected(&mut old), "gshadow")?;
        ac::replace(root, "gshadow", &bytes, 0o600, &mut || {
            hook("publish").map_err(ioerr)
        })?;
    }
    replace(root, &db.writes(root, &old)?, hook)
}

/// Under the locks, replace a set of databases with a journal.
pub(super) fn replace(root: &Path, writes: &[Change], hook: ac::journal::Hook) -> Result<()> {
    ac::journal::begin(root, writes, hook)?;
    ac::replace_set(root, writes, &mut || hook("publish").map_err(ioerr))?;
    ac::journal::commit(root, hook)?;
    for why in ac::journal::keep_originals(root) {
        // login(1) and su(1) change a password too.
        let tool = std::env::args_os().next().unwrap_or_default();
        let tool = Path::new(&tool).file_name().unwrap_or_default();
        edit::warning(&tool.to_string_lossy(), &[b"warning: ", why.as_bytes()]);
    }
    Ok(())
}

fn guarded(root: &Path, old: &Db, op: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let saved = deferred()?;
    let result = locks::write(root, old, op);
    saved.restore().map_err(ioerr)?;
    result
}
