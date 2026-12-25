//! deluser, addgroup, and delgroup: Debian's policy layer over the shared
//! account edits. Scripts depend on adduser(8)'s exit values, so each refusal
//! here carries its own.
use super::*;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::ops::RangeInclusive;

const EXISTS: u8 = 11;
const MISSING: u8 = 12;
const WRONG_KIND: u8 = 13;
const ID_USED: u8 = 21;
const NO_FREE_ID: u8 = 22;
const NOT_EMPTY: u8 = 41;
const NOT_A_MEMBER: u8 = 42;
const PRIMARY: u8 = 43;
const USAGE: u8 = 51;
const CONFLICT: u8 = 53;
const NOT_ROOT: u8 = 54;
const IS_ROOT: u8 = 55;
const NOT_INSTALLED: u8 = 56;
pub(crate) const FAILED: u8 = 82;

const SYSTEM: RangeInclusive<u32> = 100..=999;
const REGULAR: RangeInclusive<u32> = 1000..=59999;

const ADDGROUP: &str = "\
Usage: addgroup [OPTION]... GROUP
Create a group with no members.

  --system            create a system group, or accept an existing one
  --gid ID            use this group ID
  --firstgid ID       choose a free ID from here
  --lastgid ID        up to here
  --allow-bad-names   permit periods, and a digit or an underscore in front
  --allow-all-names   the same: other names fit in no account file
  --quiet, --verbose, --debug, --group, --home DIR, --shell PATH,
  --disabled-password, --disabled-login
                      accepted without effect
  -R, --root DIR      use an offline account tree owned by the caller
  -h, --help          show this help and exit
  --version           show version information and exit
";
const DELUSER: &str = "\
Usage: deluser [OPTION]... USER
  or:  deluser [OPTION]... USER GROUP
Remove a user, or take a user out of a group. Use delgroup to remove a group.

  --group             accepted without effect; the name is still a user's
  --system            remove only a system user, and accept that it does not
                        exist
  --remove-home       also remove the user's home directory and mail
  --only-if-empty     accepted with --group, without effect
  --quiet, --verbose, --debug
                      accepted without effect
  -R, --root DIR      use an offline account tree owned by the caller
  -h, --help          show this help and exit
  --version           show version information and exit
";
const DELGROUP: &str = "\
Usage: delgroup [OPTION]... GROUP
Remove a group. A group that is any user's primary group stays.

  --system            remove only a system group, and accept that it does not
                        exist
  --only-if-empty     keep a group that has members
  --quiet, --verbose, --debug, --group, --remove-home
                      accepted without effect
  -R, --root DIR      use an offline account tree owned by the caller
  -h, --help          show this help and exit
  --version           show version information and exit
";
const ADD: &[Spec] = &[
    Spec::new("system", None, Arg::Flag),
    Spec::new("group", None, Arg::Flag),
    Spec::new("gid", None, Arg::Required),
    Spec::new("firstgid", None, Arg::Required),
    Spec::new("lastgid", None, Arg::Required),
    Spec::new("allow-bad-names", None, Arg::Flag),
    Spec::new("allow-all-names", None, Arg::Flag),
    Spec::new("home", None, Arg::Required),
    Spec::new("shell", None, Arg::Required),
    Spec::new("disabled-password", None, Arg::Flag),
    Spec::new("disabled-login", None, Arg::Flag),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("verbose", None, Arg::Flag),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
const DELETE: &[Spec] = &[
    Spec::new("system", None, Arg::Flag),
    Spec::new("group", None, Arg::Flag),
    Spec::new("remove-home", None, Arg::Flag),
    Spec::new("only-if-empty", None, Arg::Flag),
    Spec::new("remove-all-files", None, Arg::Flag),
    Spec::new("backup", None, Arg::Flag),
    Spec::new("backup-to", None, Arg::Required),
    Spec::new("backup-suffix", None, Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("verbose", None, Arg::Flag),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

type Done<T = ()> = Result<T>;
fn refuse<T>(status: u8, why: impl Into<String>) -> Done<T> {
    Err(Kind::Status(status).with(why))
}
pub(super) fn not_root(action: &str) -> Failure {
    let side = if action == "add" { "to" } else { "from" };
    let text = format!("fatal: Only root may {action} a user or group {side} the system.");
    Failure::whole(NOT_ROOT, text)
}
/// Refuse with the reference's text, as in "fatal: The user `ann' does not exist."
fn fatal<T>(status: u8, text: impl Into<String>) -> Done<T> {
    Err(Failure::whole(status, text))
}
/// A name as adduser(8) quotes it: `name'.
fn quoted(name: &[u8]) -> String {
    format!("`{}'", shown(name))
}
fn shown(name: &[u8]) -> impl std::fmt::Display + '_ {
    bu_diag::option_value(OsStr::from_bytes(name))
}

pub(crate) fn main(tool: &str, version: &str, argv: &[OsString]) -> ExitCode {
    let diag = Diagnostics(tool);
    let (help, specs) = match tool {
        "addgroup" => (ADDGROUP, ADD),
        "delgroup" => (DELGROUP, DELETE),
        _ => (DELUSER, DELETE),
    };
    let args = match bu_opt::getopt_native(specs, argv) {
        Ok(args) => Args(args),
        Err(e) => return diag.usage_os(&e, USAGE),
    };
    if args.has("help") {
        return diag.report_help(help, 0);
    }
    if args.has("version") {
        return diag.report_version(version, 0);
    }
    match run(tool, &args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            why.report(tool);
            ExitCode::from(why.kind.status(tool))
        }
    }
}

fn run(tool: &str, a: &Args) -> Done {
    let names = a.0.operands.as_slice();
    if tool == "addgroup" && names.len() == 2 {
        return refuse(USAGE, "two names do not say what to do; see adduser");
    }
    if names.is_empty() || names.len() > 2 || tool == "delgroup" && names.len() == 2 {
        return refuse(USAGE, "expected one name");
    }
    for option in ["remove-all-files", "backup", "backup-to", "backup-suffix"] {
        if a.has(option) {
            return refuse(NOT_INSTALLED, format!("--{option} is not supported"));
        }
    }
    let uid = bu_sys::user_ids();
    let root = root_path(a)?;
    if !a.has("root") {
        super::has_account_files()?;
    }
    let denied = not_root(if tool == "addgroup" { "add" } else { "remove" });
    if !a.has("root") && uid != (0, 0) {
        return Err(denied);
    }
    trusted(&root)?;
    let live = is_live(&root)?;
    if live {
        super::has_account_files()?;
    }
    if uid.0 != uid.1 || live && uid.1 != 0 {
        return Err(denied);
    }
    bu_sys::replace_umask(0o077);
    let old = snapshot(&root)?;
    let mut db = old.clone();
    let word = names[0].as_bytes();
    // adduser 3.152's deluser ignores --group: it removes the user NAME.
    let group = tool == "delgroup";
    let mut files = None;
    let edited = match names {
        [_] if tool == "addgroup" => add_group(&mut db, a, word),
        [_] if group => delete_group(&mut db, a, word),
        [_] => delete_user(&mut db, a, &root, word, live).map(|found| files = found),
        [_, from] => leave(&mut db, a, word, from.as_bytes()),
        _ => return refuse(USAGE, "expected one name"),
    };
    let result = edited.and_then(|()| {
        if old != db {
            guarded(&root, &old, |_| publish(&root, &old, &db))?;
        }
        Ok(())
    });
    if live {
        let label = std::str::from_utf8(word).unwrap_or("-");
        let label = if parse::known_name(word) { label } else { "-" };
        ac::audit(&root, tool, label, result.is_ok());
    }
    result?;
    match files {
        Some(files) => files.run(tool),
        None => Ok(()),
    }
}

fn add_group(db: &mut Db, a: &Args, group: &[u8]) -> Done {
    if index(&db.groups, group).is_none() {
        let bad = adduser::BAD_NAMES.iter().any(|key| a.has(key));
        adduser::check_name(group, a.has("system"), bad)?;
    }
    let id = |key| match a.get(key).map(parse::id) {
        Some(None) => refuse(USAGE, format!("--{key} needs a number")),
        found => Ok(found.flatten()),
    };
    let gid = id("gid")?;
    if let Some(i) = index(&db.groups, group) {
        if !a.has("system") {
            return fatal(
                EXISTS,
                format!("fatal: The group {} already exists.", quoted(group)),
            );
        }
        let found = number(&db.groups[i][2])?;
        if !SYSTEM.contains(&found) || gid.is_some_and(|gid| gid != found) {
            return refuse(
                WRONG_KIND,
                format!("group '{}' exists with other properties", shown(group)),
            );
        }
        return Ok(());
    }
    let range = if a.has("system") { SYSTEM } else { REGULAR };
    let mut range =
        id("firstgid")?.unwrap_or(*range.start())..=id("lastgid")?.unwrap_or(*range.end());
    let used = |gid: &u32| *gid == 0 || db.groups.iter().any(|g| parse::id(&g[2]) == Some(*gid));
    let gid = match gid {
        Some(gid) if used(&gid) => {
            return fatal(
                ID_USED,
                format!("fatal: The GID `{gid}' is already in use."),
            )
        }
        Some(gid) => gid,
        None => match range.find(|gid| !used(gid)) {
            Some(gid) => gid,
            None => return refuse(NO_FREE_ID, "no free group ID in the range"),
        },
    };
    edit::insert_group(db, group, gid)
}

/// With --system, a name that does not exist is already removed. The
/// reference warns about a missing group and says nothing about a user.
fn find(rows: &Table, a: &Args, kind: &str, name: &[u8]) -> Done<Option<usize>> {
    let Some(i) = index(rows, name) else {
        if a.has("system") {
            if kind == "group" {
                bu_sys::eprintln!("warn: The group {} does not exist.", quoted(name));
            }
            return Ok(None);
        }
        let word = if kind == "group" { "warn" } else { "fatal" };
        return fatal(
            MISSING,
            format!("{word}: The {kind} {} does not exist.", quoted(name)),
        );
    };
    if a.has("system") && !SYSTEM.contains(&number(&rows[i][2])?) {
        let word = if kind == "group" { "fatal" } else { "warn" };
        return fatal(
            WRONG_KIND,
            format!(
                "{word}: The {kind} {} is not a system {kind}. Exiting.",
                quoted(name)
            ),
        );
    }
    Ok(Some(i))
}

fn delete_group(db: &mut Db, a: &Args, group: &[u8]) -> Done {
    let Some(i) = find(&db.groups, a, "group", group)? else {
        return Ok(());
    };
    // The reference runs groupdel and relays its refusal and status.
    if let Some(user) = db.users.iter().find(|u| u[3] == db.groups[i][2]) {
        return fatal(
            FAILED,
            format!(
                "groupdel: cannot remove the primary group of user '{}'\n\
                 fatal: `/sbin/groupdel {}' returned error code 8. Exiting.",
                shown(&user[0]),
                shown(group)
            ),
        );
    }
    if a.has("only-if-empty") && members(&db.groups[i][3]).next().is_some() {
        return fatal(
            NOT_EMPTY,
            format!("fatal: The group {} is not empty!", quoted(group)),
        );
    }
    edit::remove_group(db, i);
    Ok(())
}

/// The answer is the files to remove once the account is gone.
fn delete_user(
    db: &mut Db,
    a: &Args,
    root: &Path,
    user: &[u8],
    live: bool,
) -> Done<Option<edit::Removal>> {
    if a.has("only-if-empty") && !a.has("group") {
        return refuse(CONFLICT, "--only-if-empty needs --group");
    }
    let Some(i) = find(&db.users, a, "user", user)? else {
        return Ok(None);
    };
    let uid = number(&db.users[i][2])?;
    if uid == 0 {
        return fatal(
            IS_ROOT,
            "fatal: WARNING: You are just about to delete the root account (uid 0). Usually \
             this is never required as it may render the whole system unusable. If you really \
             want this, call deluser with parameter --no-preserve-root. Stopping now without \
             having performed any action",
        );
    }
    let home = db.users[i][5].clone();
    let none = Args(bu_opt::Parsed::default());
    edit::user(db, "userdel", &none, root, user, live).map_err(|why| match why.kind {
        // The reference runs userdel and relays its refusal and status.
        Kind::InUse => {
            let user = shown(user);
            let text = format!(
                "userdel: {why}\n\
                 fatal: `/usr/sbin/userdel {user}' returned error code 8. Exiting."
            );
            Failure::whole(FAILED, text)
        }
        _ => why,
    })?;
    if !a.has("remove-home") {
        return Ok(None);
    }
    let removal = edit::Removal::find("deluser", root, user, &home, uid)?;
    if let Some(why) = removal.shares_home(db, root)? {
        return refuse(FAILED, format!("shared home: {why}"));
    }
    Ok(Some(removal))
}

fn leave(db: &mut Db, a: &Args, user: &[u8], group: &[u8]) -> Done {
    for option in ["group", "system", "remove-home", "only-if-empty"] {
        if a.has(option) {
            return refuse(CONFLICT, format!("--{option} takes one name"));
        }
    }
    let absent = |kind, name| {
        fatal(MISSING, format!("fatal: The {kind} {} does not exist.", quoted(name)))
    };
    let Some(u) = index(&db.users, user) else {
        return absent("user", user);
    };
    let Some(g) = index(&db.groups, group) else {
        return absent("group", group);
    };
    if db.users[u][3] == db.groups[g][2] {
        return fatal(
            PRIMARY,
            "fatal: You may not remove the user from their primary group.",
        );
    }
    if !members(&db.groups[g][3]).any(|m| m == user) {
        let (user, group) = (quoted(user), quoted(group));
        return fatal(
            NOT_A_MEMBER,
            format!("fatal: The user {user} is not a member of group {group}."),
        );
    }
    let delete = Args(bu_opt::Parsed {
        options: vec![bu_opt::OptionValue {
            name: "delete",
            value: Some(OsStr::from_bytes(user)),
        }],
        operands: vec![],
    });
    groups::manage(db, &delete, 0, group)
}
