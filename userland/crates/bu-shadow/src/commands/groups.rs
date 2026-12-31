use super::*;
use std::{os::unix::process::CommandExt, process::Command};

/// The rows of gshadow(5), which start with what group(5) has if there is no such file.
pub(crate) fn protected(db: &mut Db) -> &mut Table {
    let password = |g: &Row| if g[1] == b"x" { b"!".to_vec() } else { g[1].clone() };
    db.secrets.get_or_insert_with(|| {
        db.groups
            .iter()
            .map(|g| vec![g[0].clone(), password(g), vec![], g[3].clone()])
            .collect()
    })
}
fn checked_list(users: &Table, value: &[u8]) -> Result<Vec<u8>> {
    let mut seen = Vec::new();
    if !value.is_empty() {
        for member in value.split(|b| *b == b',') {
            user_row(users, name(member)?)?;
            if !seen.contains(&member) {
                seen.push(member);
            }
        }
    }
    Ok(seen.join(&b','))
}

/// The new password of a group, in the words of gpasswd. An empty one would let anyone
/// into the group.
fn ask(root: &Path, a: &Args, group: &[u8]) -> Result<Vec<u8>> {
    bu_sys::println!("Changing the password for group {}", shown(group));
    for left in (0..3).rev() {
        let first = passwords::answer("New Password: ")?;
        let second = passwords::answer("Re-enter new password: ")?;
        let why = if first.0 != second.0 {
            "They don't match; try again"
        } else if first.0.is_empty() {
            "The password is empty; try again"
        } else {
            let defaults = edit::Defaults::load(root)?;
            return passwords::Method::asked("gpasswd", a, &defaults)?.hash(&first.0);
        };
        if left != 0 {
            passwords::aloud(why);
        }
    }
    Err("Try again later".into())
}

pub(super) fn manage(root: &Path, db: &mut Db, a: &Args, uid: u32, group: &[u8]) -> Result<()> {
    let i = index(&db.groups, group)
        .ok_or_else(|| Kind::Missing.with(format!("group '{}' does not exist in /etc/group", shown(group))))?;
    let bare = db.secrets.is_none();
    let j = db.group_secret(group)?;
    let lists = a.has("administrators") || a.has("members");
    let modes = ["add", "delete", "remove-password", "restrict"]
        .iter()
        .filter(|k| a.has(k))
        .count()
        + usize::from(lists);
    if modes > 1 {
        return Err(Kind::Combination.with("incompatible options"));
    }
    // Neither administrators nor a password have a place there, so a change of them would be lost.
    if bare && ac::master::used(root) && !(a.has("add") || a.has("delete") || a.has("members") && !a.has("administrators")) {
        return Err("a group here has members only, and no administrators or password".into());
    }
    if uid != 0 {
        let login = &caller(db, uid)?[0];
        let admins = &db.secrets.as_ref().ok_or("missing gshadow")?[j][2];
        if lists || !members(admins).any(|m| m == login) {
            return Err(denied("gpasswd"));
        }
    }
    let list = &mut db.groups[i][3];
    let secret = &mut db.secrets.as_mut().ok_or("missing gshadow")?[j];
    if let Some(v) = a.get("administrators") {
        secret[2] = checked_list(&db.users, v)?;
    }
    if let Some(v) = a.get("members") {
        *list = checked_list(&db.users, v)?;
        secret[3].clone_from(list);
    }
    if let Some(v) = a.get("add").or(a.get("delete")) {
        let known = members(list).chain(members(&secret[3])).any(|m| m == v);
        if a.has("delete") && !known {
            return Err(Kind::Missing.with(format!(
                "user '{}' is not a member of '{}'",
                shown(v),
                shown(group)
            )));
        }
        // The name of an account that is gone can go too.
        if a.has("add") {
            user_row(&db.users, name(v)?)?;
        }
        for list in [list, &mut secret[3]] {
            edit::update_list(list, v, Some(v), Some(a.has("add")));
        }
    }
    let hash = if a.has("remove-password") {
        vec![]
    } else if a.has("restrict") {
        b"!".to_vec()
    } else if modes == 0 {
        ask(root, a, group)?
    } else {
        // The members alone are no reason for a new gshadow(5).
        if bare && !a.has("administrators") {
            db.secrets = None;
        }
        return Ok(());
    };
    db.set_group_password(group, &hash)
}

fn operands<'a>(a: &'a Args) -> (bool, &'a [&'a OsStr]) {
    let words = a.0.operands.as_slice();
    if words.first().is_some_and(|w| *w == "-") {
        (true, &words[1..])
    } else {
        (false, words)
    }
}

/// The reference names an unknown group before it checks privilege, from the
/// system's groups, which every user may read.
pub(super) fn require_listed(a: &Args) -> Result<()> {
    let Some(group) = operands(a).1.first() else {
        return Ok(());
    };
    match bu_sys::accounts::group(group.as_bytes()) {
        Some(_) => Ok(()),
        None => Err("no such group".into()),
    }
}

// sg has no installed privilege. Reparse only a fixed set of switches in
// the installed newgrp, with the group following the end-of-options marker.
pub(super) fn forward(a: &Args) -> Result<()> {
    let (login, args) = operands(a);
    let (group, command) = match args {
        [g] => (*g, a.get("command")),
        [g, c] if !a.has("command") => (*g, Some(c.as_bytes())),
        _ => return Err(Kind::Combination.with("expected a group and optional command")),
    };
    name(group.as_bytes())?;
    if bu_sys::user_ids() == (0, 0) {
        return enter(a, 0, Some((group, command)));
    }
    // FreeBSD's own newgrp starts a shell, and no command.
    if cfg!(target_os = "freebsd") {
        return Err(denied("sg"));
    }
    let mut cmd = Command::new("/usr/bin/newgrp");
    if let Some(text) = command {
        cmd.arg("-c").arg(OsStr::from_bytes(text));
    }
    cmd.arg("--");
    if login {
        cmd.arg("-");
    }
    Err(ioerr(cmd.arg(group).exec()).into())
}

pub(super) fn enter(a: &Args, uid: u32, sg: Option<(&OsStr, Option<&[u8]>)>) -> Result<()> {
    let (login, args) = operands(a);
    let args = match &sg {
        Some((group, _)) => std::slice::from_ref(group),
        None => args,
    };
    let root = Path::new("/");
    let db = snapshot(root)?;
    let user = caller(&db, uid)?;
    let group = match args {
        [] => db
            .groups
            .iter()
            .find(|g| g[2] == user[3])
            .ok_or("missing primary group")?,
        [g] => &db.groups[lookup(&db.groups, name(g.as_bytes())?)?],
        _ => return Err(Kind::Combination.with("expected at most one group")),
    };
    let gid = number(&group[2])?;
    let protected = db
        .secrets
        .as_ref()
        .and_then(|s| index(s, &group[0]).map(|i| &s[i]));
    let member = group[2] == user[3]
        || members(&group[3]).any(|m| m == user[0])
        || protected.is_some_and(|s| members(&s[2]).any(|m| m == user[0]));
    let hash = protected.map_or(&[][..], |s| s[1].as_slice());
    let empty = db.hash(user).is_empty();
    let secured = bu_crypt::is_hash(hash);
    if uid != 0 && (!member || empty && secured) {
        if !secured {
            return Err("group access denied".into());
        }
        passwords::verify(hash, &passwords::prompt("Password: ")?)?;
    }
    let mut groups = session::groups();
    for id in [bu_sys::real_gid(), gid] {
        if !groups.contains(&id) {
            groups.push(id)
        }
    }
    let user_name = std::str::from_utf8(&user[0]).map_err(|_| "invalid login")?;
    if snapshot(root)? != db {
        return Err("account database changed".into());
    }
    // The lock is free again: with the caller's identity this process can be stopped.
    session::take_identity(user_name, uid, gid, &groups)?;
    // The identity change checks all saved IDs. No program lookup, home
    // traversal, or interpretation of the command happens before that point.
    let command = sg.map_or_else(|| a.get("command"), |(_, cmd)| cmd);
    let shell = if command.is_some() {
        Path::new("/bin/sh")
    } else {
        path(&user[6])
    };
    let mut child = Command::new(shell);
    if login {
        let mut arg0 = OsString::from("-");
        arg0.push(shell.file_name().ok_or("invalid shell")?);
        child
            .arg0(arg0)
            .env_clear()
            .env("HOME", path(&user[5]))
            .env("SHELL", path(&user[6]))
            .env("USER", user_name)
            .env("LOGNAME", user_name)
            .env("PATH", "/usr/bin:/bin")
            .current_dir(path(&user[5]));
        if let Some(term) = std::env::var_os("TERM") {
            child.env("TERM", term);
        }
    }
    if let Some(text) = command {
        child.arg("-c").arg(OsStr::from_bytes(text));
    }
    Err(ioerr(child.exec()).into())
}
