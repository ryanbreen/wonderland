//! Set-ID entry points never follow a caller-selected database path. Ordinary
//! fixture binaries have no authority beyond that of the prefix owner.
use super::*;
use bu_sys::accounts::session::{self, Secret};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};
pub(super) mod adduser;
mod batch;
mod convert;
pub(super) use batch::{aging, undated};
pub(crate) use groups::protected;
pub(super) mod deluser;
mod editor;
mod faillog;
mod groups;
mod locks;
mod logins;
pub(crate) mod passwords;
mod policy;
mod sweep;
pub(super) use locks::locked;
mod porttime;
pub(super) mod profile;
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
        _ => Err(Kind::Names.with("expected one name")),
    }
}
fn caller(db: &Db, uid: u32) -> Result<&Row> {
    db.users
        .iter()
        .find(|r| parse::id(&r[2]) == Some(uid))
        .ok_or_else(|| "no account for caller".into())
}

fn target<'a>(db: &'a Db, tool: &str, a: &Args, uid: u32) -> Result<&'a [u8]> {
    let user = match a.0.operands.as_slice() {
        [] => caller(db, uid)?,
        [login] => match index(&db.users, login.as_bytes()) {
            Some(i) => &db.users[i],
            // A number is a slip and names no account, also not the one with this user ID.
            None if parse::id(login.as_bytes()).is_some() => {
                return Err("Provided user name is not a valid name".into());
            }
            None => return Err(absent("user", login.as_bytes())),
        },
        _ => return Err(Kind::Names.with("expected one name")),
    };
    if uid != 0 && number(&user[2])? != uid {
        let user = shown(&user[0]);
        return Err(match tool {
            "chsh" => Failure::whole(1, format!("You may not change the shell for '{user}'.")),
            "passwd" if a.has("status") || !passwords::updates(a) => {
                format!("You may not view or modify password information for {user}.").into()
            }
            _ => denied(tool),
        });
    }
    Ok(&user[0])
}

pub(super) fn snapshot(root: &Path) -> Result<Db> {
    // Nor does the terminal stop this while it has the lock.
    let waiting = deferred()?;
    let db = ac::Lock::acquire_prefix(root).map_err(Failure::from).and_then(|_lock| Db::load(root));
    waiting.restore().map_err(ioerr)?;
    db
}

/// How long `peek` waits for a moment when nobody writes.
const GLANCE: Duration = Duration::from_secs(2);

/// The accounts as they are, for a caller who has still to show who they are, or to answer. This
/// takes no lock, so that others never wait for such a caller. `guarded` finds out later if
/// somebody has changed them.
fn peek(root: &Path) -> Result<Db> {
    let end = Instant::now() + GLANCE;
    while Instant::now() < end {
        // Two readings that are the same, with no writer in the middle of a set, are one set.
        if !ac::journal::unfinished(root) {
            let first = Db::load(root);
            if !ac::journal::unfinished(root) {
                match (first, Db::load(root)) {
                    (Ok(first), Ok(second)) if first == second => return Ok(first),
                    (Err(why), Err(_)) => return Err(why),
                    _ => {}
                }
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // A writer was lost halfway, and only the holder of the lock can put the files back.
    snapshot(root)
}

/// Whether the accounts of the running system are in files at all.
pub fn has_account_files() -> Result<()> {
    if cfg!(target_os = "macos") {
        let why = "the accounts of macOS are not in /etc/passwd, so this command cannot read or change them";
        return Err(format!("{why}; use dscl(1) or sysadminctl(8)").into());
    }
    Ok(())
}

pub(super) fn execute(tool: &str, a: &Args, rules: Rules) -> Result<()> {
    let (real, effective) = bu_sys::user_ids();
    let offline = a.has("root") || a.has("prefix");
    if tool == "expiry" {
        if !offline {
            has_account_files()?;
        }
        return age::expiry(a);
    }
    if (real != effective
        && (offline
            || effective != 0
            || !matches!(
                tool,
                "passwd" | "chfn" | "chsh" | "newgrp" | "gpasswd"
            )))
        || bu_sys::real_gid() != bu_sys::effective_gid()
    {
        return Err("elevated invocation refused".into());
    }
    if tool == "passwd" {
        passwords::check(a)?;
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
        return Err(denied(tool));
    }
    let root = root_path(a)?;
    let live = is_live(&root)?;
    if live {
        has_account_files()?;
    }
    trusted(&root)?;
    if live && effective != 0 {
        return Err(denied(tool));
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
            | "chgpasswd"
    ) && !a.0.operands.is_empty()
    {
        return Err(Kind::Combination.with("unexpected operand"));
    }
    match tool {
        "logoutd" => return porttime::run(&root, offline),
        "faillog" => return faillog::run(&root, a),
        "pwconv" | "pwunconv" | "grpconv" | "grpunconv" if ac::master::used(&root) => {
            return Err("FreeBSD keeps the passwords in /etc/master.passwd, so there is nothing to convert".into());
        }
        "pwconv" | "pwunconv" | "grpconv" | "grpunconv" => return convert::run(&root, tool, live),
        _ => {}
    }
    if tool == "chsh" && a.has("list-shells") {
        return profile::list(&root, a);
    }
    // From here on the caller has no signals for a set-user-ID program, which would let anybody
    // stop it while it has the lock of all accounts, or while a module looks at a secret.
    if live && real != 0 && matches!(tool, "passwd" | "chfn" | "chsh" | "gpasswd" | "newgrp") {
        bu_sys::accounts::session::become_root().map_err(ioerr)?;
        // No limit of theirs ends it in the middle of a file either. newgrp writes none, and its
        // shell keeps the limits that the caller has.
        if tool != "newgrp" {
            bu_sys::rights::raise_limits();
        }
    }
    if tool == "newgrp" {
        return groups::enter(a, uid, None);
    }
    bu_sys::replace_umask(0o077);
    // groupmems can supply a missing protected row for its target. Keep the
    // original snapshot intact for the write lock's comparison.
    let mut old = if tool == "groupmems" && !a.has("list") {
        let _lock = ac::Lock::acquire_prefix(&root)?;
        Db::load(&root)?
    } else if uid != 0 {
        peek(&root)?
    } else {
        snapshot(&root)?
    };
    if tool == "vipw" && !a.has("group") && ac::master::used(&root) || tool == "vigr" && a.has("passwd") && ac::master::used(&root) {
        return guarded(&root, &old, |dir| editor::edit_master(&root, tool, a, dir));
    }
    if matches!(tool, "vipw" | "vigr") {
        return guarded(&root, &old, |dir| editor::edit(&root, tool, a, &old, dir));
    }
    let mut db = old.clone();
    let label = match tool {
        "passwd" if a.has("all") => return passwords::all(&db, a, uid),
        // Only the password itself and the report have the caller as a default,
        // so that a name left out never changes the entry of root.
        "passwd" if passwords::updates(a) && a.0.operands.is_empty() => {
            return Err(Kind::Names.with("expected one name"));
        }
        "passwd" | "chfn" | "chsh" => target(&old, tool, a, uid)?,
        "chpasswd" | "chgpasswd" | "newusers" => b"-",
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
        _ => one(a)?,
    };
    let label = &label.to_vec()[..];
    // Another tree has no part in the rules of this system.
    let rules = if live && !offline { rules } else { no_rules };
    if tool == "passwd" && passwords::asks(a) {
        if let Some(changed) = passwords::by_rules(a, uid, label, rules) {
            if changed.is_err() {
                ac::audit(&root, tool, std::str::from_utf8(label).unwrap_or("-"), false);
            } else if !a.has("stdin") {
                bu_sys::eprintln!("passwd: password updated successfully");
            }
            return changed;
        }
    }
    // No terminal, pipe input, or password derivation under the write lock.
    let mut action = || {
        let mut homes = None;
        match tool {
            "passwd" => {
                passwords::change(&root, &mut db, a, uid, label)?;
                if passwords::asks(a) {
                    rebase(&root, &mut old, &mut db, label)?;
                }
            }
            "chpasswd" => passwords::batch(&root, &mut db, a)?,
            "chgpasswd" => batch::groups(&root, &mut db, a)?,
            "newusers" => homes = Some(batch::users(&root, &mut db, a)?),
            "groupmems" => batch::membership(&mut db, a, label)?,
            "chsh" | "chfn" => {
                let caller = caller(&old, uid).ok().map(|row| &row[0][..]);
                let may_use = || rules(Question::MayUse { tool, caller });
                profile::change(&root, &mut db, tool, a, uid, label, may_use)?
            },
            "gpasswd" => groups::manage(&root, &mut db, a, uid, label)?,
            _ => return Err("unknown account operation".into()),
        }
        // Another program's lock stops passwd also when the entry is as asked.
        let locks = tool == "passwd" && passwords::updates(a);
        if old == db && homes.is_none() && !locks {
            return Ok(());
        }
        guarded(&root, &old, |_| {
            db.check(&old)?;
            let made = match homes {
                Some(homes) => batch::homes(&root, &db, homes)?,
                None => ac::Made::default(),
            };
            if old != db {
                publish(&root, &old, &db)?;
            }
            made.keep();
            Ok(())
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

/// Have the owner of an account choose a new password, during a login for which the
/// old one is too old. A change of the entry in the meantime fails the update. `ask`
/// shows a prompt and gives the answer, or nothing if there is none. With `quiet`,
/// for a caller that serves somebody without a terminal, nothing goes to its own
/// output, and the error is the last reason. The log gets its record either way.
pub fn renew(
    login: &str,
    quiet: bool,
    ask: &mut dyn FnMut(&str) -> std::result::Result<Secret, ()>,
) -> std::result::Result<(), String> {
    let root = Path::new("/");
    trusted(root).map_err(english)?;
    let mask = bu_sys::replace_umask(0o077);
    let mut update = || {
        let mut before = peek(root)?;
        let mut db = before.clone();
        renew_row(root, &mut db, login, quiet, &mut |prompt| ask(prompt).map_err(|()| Kind::Ended.with("")))?;
        rebase(root, &mut before, &mut db, login.as_bytes())?;
        guarded(root, &before, |_| publish(root, &before, &db))
    };
    let result = update();
    bu_sys::replace_umask(mask);
    ac::audit(root, "passwd", login, result.is_ok());
    result.map_err(english)
}

/// For the programs that let users in, which speak English.
fn english(why: impl Into<Message>) -> String {
    why.into().lossy()
}

fn renew_row(
    root: &Path,
    db: &mut Db,
    login: &str,
    quiet: bool,
    ask: &mut dyn FnMut(&str) -> Result<Secret>,
) -> Result<()> {
    let c = edit::Defaults::load(root)?;
    let row = db.password(name(login.as_bytes())?, |user| undated(&c, user, b""))?;
    let mut last = String::from("Authentication token manipulation error");
    let mut say = |why: &str| match quiet {
        true => last = why.into(),
        false => passwords::aloud(why),
    };
    let new = if db.passwords[row][1].is_empty() {
        // Nobody has shown whose account it is, so the first one to come would have it.
        say("The account has no password, and only root can give it one.");
        Err(Failure::from(""))
    } else {
        let hash: passwords::Hash = &|new| passwords::Method::usual("passwd", root, &c).hash(new);
        passwords::own(&db.passwords[row], quiet, hash, &mut say, ask)
    };
    db.passwords[row][1] = new.map_err(|_| Failure::from(last))?;
    db.passwords[row][2] = ac::today().to_string().into_bytes();
    Ok(())
}

/// Somebody may have changed other accounts while a password was typed. Move the new
/// one to the files as they are now, if this account is as it was.
fn rebase(root: &Path, old: &mut Db, db: &mut Db, login: &[u8]) -> Result<()> {
    let now = snapshot(root)?;
    let entry = |db: &Db| {
        let own = |rows: &Table| index(rows, login).map(|at| rows[at].clone());
        (own(&db.users), own(&db.passwords))
    };
    if now == *old || entry(&now) != entry(old) {
        return Ok(());
    }
    let mut next = now.clone();
    let (user, password) = entry(db);
    if let (Some(at), Some(row)) = (index(&now.users, login), user) {
        next.users[at] = row;
    }
    match (index(&now.passwords, login), password) {
        (Some(at), Some(row)) => next.passwords[at] = row,
        (None, Some(row)) => next.passwords.push(row),
        _ => {}
    }
    (*old, *db) = (now, next);
    Ok(())
}

/// Set the first password of an account without one yet: its shadow field is
/// empty or exactly `!`, the lock an install leaves. Any other field (a hash,
/// `*`, or an administrator's lock in front of a hash) is left alone. A change
/// of the account files after they were read fails the update, so it keeps a
/// password set meanwhile.
pub fn first_password(login: &str, new: &Secret) -> std::result::Result<(), String> {
    let root = Path::new("/");
    trusted(root).map_err(english)?;
    let mask = bu_sys::replace_umask(0o077);
    let update = || {
        let before = snapshot(root)?;
        let mut db = before.clone();
        first_row(root, &mut db, login, new)?;
        guarded(root, &before, |_| publish(root, &before, &db))
    };
    let result = update();
    bu_sys::replace_umask(mask);
    ac::audit(root, "passwd", login, result.is_ok());
    result.map_err(english)
}

/// Give an account a new password, whose hash the caller made. Who may do that, the
/// caller found out. An entry that is not as the caller saw it, with the hash `old`, stays.
pub fn store_hash(login: &str, old: Option<&[u8]>, new: &str) -> ac::Result<()> {
    let root = Path::new("/");
    trusted(root)?;
    let mask = bu_sys::replace_umask(0o077);
    let update = || {
        let before = snapshot(root)?;
        let mut db = before.clone();
        let c = edit::Defaults::load(root)?;
        let row = db.password(name(login.as_bytes())?, |user| undated(&c, user, b""))?;
        if old.is_some_and(|old| old != db.passwords[row][1]) {
            return Err("the entry changed in the meantime".into());
        }
        db.passwords[row][1] = new.into();
        db.passwords[row][2] = change_day().to_string().into_bytes();
        guarded(root, &before, |_| publish(root, &before, &db))
    };
    let result = update();
    bu_sys::replace_umask(mask);
    ac::audit(root, "passwd", login, result.is_ok());
    Ok(result?)
}

/// The cost of yescrypt for a new password of this system, which login.defs(5) can set.
pub fn yescrypt_cost() -> u32 {
    passwords::Costs(None, &edit::Defaults::load(Path::new("/")).unwrap_or_default()).yescrypt()
}
/// The same for the rounds of the SHA methods.
pub fn sha_rounds() -> u32 {
    passwords::Costs(None, &edit::Defaults::load(Path::new("/")).unwrap_or_default()).sha()
}

fn first_row(root: &Path, db: &mut Db, login: &str, new: &Secret) -> Result<()> {
    let c = edit::Defaults::load(root)?;
    let row = db.password(name(login.as_bytes())?, |user| aging(&c, user, b""))?;
    if !matches!(db.passwords[row][1].as_slice(), b"" | b"!") {
        return Err("the account already has a password or is locked".into());
    }
    db.passwords[row][1] = passwords::chosen(new, &|new| passwords::Method::usual("passwd", root, &c).hash(new))?;
    db.passwords[row][2] = ac::today().to_string().into_bytes();
    Ok(())
}

fn publish(root: &Path, old: &Db, db: &Db) -> Result<()> {
    publish_at(root, old, db, &mut ac::journal::no_hook)
}

/// Run under `guarded`. Until the commit, the loss of this process leads to
/// the original files.
fn publish_at(root: &Path, old: &Db, db: &Db, hook: ac::journal::Hook) -> Result<()> {
    db.check(old)?;
    let mut old = old.clone();
    if old.secrets.is_none() && db.secrets.is_some() && !ac::master::used(root) {
        // First use on a system without gshadow. This locked mirror of the
        // old groups stays if the edit is undone.
        let bytes = encode(groups::protected(&mut old));
        ac::replace(root, "gshadow", &bytes, 0o600, &mut || {
            hook("publish").map_err(ioerr)
        })?;
    }
    replace(root, &db.writes(root, &old)?, &db.renamed, hook)
}

/// Under the locks, replace a set of databases with a journal.
pub(super) fn replace(
    root: &Path,
    writes: &[Change],
    renamed: &[ac::master::Rename],
    hook: ac::journal::Hook,
) -> Result<()> {
    let writes = &ac::master::changes(root, writes, renamed)?[..];
    ac::journal::begin(root, writes, hook)?;
    ac::replace_set(root, writes, &mut || hook("publish").map_err(ioerr))?;
    ac::journal::commit(root, hook)?;
    for why in ac::journal::keep_originals(root) {
        // login(1) and su(1) change a password too.
        let tool = std::env::args_os().next().unwrap_or_default();
        let tool = Path::new(&tool).file_name().unwrap_or_default();
        edit::warning(&tool.to_string_lossy(), &[b"warning: ", &why]);
    }
    Ok(())
}

fn guarded(root: &Path, old: &Db, op: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let saved = deferred()?;
    let result = locks::write(root, old, op);
    saved.restore().map_err(ioerr)?;
    result
}
