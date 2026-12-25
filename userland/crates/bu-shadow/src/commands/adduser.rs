//! Debian adduser(8) policy on the shared useradd and groupadd edits.
use super::*;
use std::os::unix::fs::PermissionsExt;

const EXCLUSIVE: &str =
    "fatal: The --group, --ingroup, and --gid options are mutually exclusive.";
// The exit values of adduser(8).
const EXISTS: u8 = 11;
const MISSING: u8 = 12;
const WRONG_KIND: u8 = 13;
const ID_USED: u8 = 21;
const NO_FREE_ID: u8 = 22;
const BAD_NAME: u8 = 31;
const BAD_HOME: u8 = 32;
const CONFLICT: u8 = 53;
/// adduser stopped, and took back its changes.
const ABORTED: u8 = 61;
/// useradd refused, and the original relays it.
const FAILED: u8 = 82;

/// Refuse with the reference's text.
fn fatal<T>(status: u8, text: impl Into<String>) -> Result<T> {
    Err(Failure::whole(status, text))
}
fn free(rows: &Table, id: u32) -> bool {
    !rows.iter().any(|r| parse::id(&r[2]) == Some(id))
}
/// The IDs to choose from: those of --firstuid and --lastuid, or the defaults.
fn range(a: &Args, system: bool) -> Result<(u32, u32)> {
    let (first, last) = if system { (100, 999) } else { (1000, 59999) };
    let end = |key, default| a.get(key).map_or(Ok(default), number);
    Ok((end("firstuid", first)?, end("lastuid", last)?))
}
fn allocate(rows: &Table, other: Option<&Table>, (first, last): (u32, u32)) -> Option<u32> {
    (first..=last).find(|id| free(rows, *id) && other.is_none_or(|table| free(table, *id)))
}
/// The name of the user or the group that a command line is about.
pub(super) fn label<'a>(a: &'a Args<'a>) -> Result<&'a [u8]> {
    let missing = Kind::Combination.with("expected one name");
    let name = a.0.operands.first().filter(|name| !name.is_empty()).ok_or(missing)?.as_bytes();
    if !parse::known_name(name) {
        check_name(name, false, true)?;
    }
    Ok(name)
}
pub(super) const BAD_NAMES: [&str; 3] = ["allow-bad-names", "force-badname", "allow-all-names"];
/// The names that adduser(8) and addgroup(8) take, fewer than useradd does.
pub(super) fn check_name(user: &[u8], system: bool, bad: bool) -> Result<()> {
    let why = if user.len() > 32 {
        "err: Usernames must be no more than 32 bytes in length."
    } else if matches!(user, b"." | b"..") {
        "err: Usernames must not be a single or a double period."
    } else if user.first().is_some_and(|b| b"-+~".contains(b)) || user.iter().any(|b| b":,/".contains(b) || b.is_ascii_whitespace()) {
        "err: To avoid problems, the username must not start with a\n            \
         dash, plus sign, or tilde, and it must not contain any of the\n            \
         following: colon, comma, slash, or any whitespace characters\n            \
         including spaces, tabs, and newlines."
    } else if !user.is_empty() && user.iter().all(u8::is_ascii_digit) {
        "err: To avoid ambiguity with numerical UIDs, usernames which\n            \
         resemble numbers or negative numbers are not allowed."
    } else {
        "err: To avoid problems, the username should consist only of\n            \
         letters, digits, underscores, periods, and dashes, and\n            \
         not start with a dash."
    };
    if user.len() > 32 || !parse::valid_name(user) {
        return fatal(BAD_NAME, why);
    }
    let body = user.strip_suffix(b"$").unwrap_or(user);
    let first = user[0].is_ascii_alphabetic() || system && user[0] == b'_';
    if bad
        || first
            && body
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(b))
    {
        return Ok(());
    }
    let key = if system { "SYS_NAME_REGEX" } else { "NAME_REGEX" };
    let text = format!(
        "err: Please enter a username matching the regular expression\n            \
         configured via the {key} configuration variable.  Use the\n            \
         `--allow-bad-names' option to relax this check or reconfigure\n            \
         {key} in configuration."
    );
    fatal(BAD_NAME, text)
}
/// A missing group or user, as adduser(8) says it.
fn existing(rows: &Table, kind: &str, wanted: &[u8]) -> Result<()> {
    if rows.iter().any(|r| r[0] == wanted || kind == "group" && r[2] == wanted) {
        return Ok(());
    }
    let text = format!("fatal: The {kind} `{}' does not exist.", shown(wanted));
    fatal(MISSING, text)
}
fn option<'a>(key: &'static str, value: Option<&'a [u8]>) -> bu_opt::OptionValue<'a> {
    bu_opt::OptionValue {
        name: key,
        value: value.map(OsStr::from_bytes),
    }
}
/// Edit the databases, and say what else the new account needs.
pub(super) fn prepare(db: &mut Db, a: &Args, user: &[u8]) -> Result<edit::Files> {
    let system = a.has("system");
    if let [_, group] = a.0.operands.as_slice() {
        if a.0
            .options
            .iter()
            .any(|o| !matches!(o.name, "root" | "quiet"))
        {
            return Err(Kind::Combination.with("incompatible options"));
        }
        existing(&db.users, "user", user)?;
        existing(&db.groups, "group", name(group.as_bytes())?)?;
        let group_row = index(&db.groups, group.as_bytes()).map(|i| &db.groups[i]);
        if group_row.is_some_and(|row| members(&row[3]).any(|member| member == user)) {
            let (user, group) = (shown(user), shown(group.as_bytes()));
            bu_sys::eprintln!("warn: The user `{user}' is already a member of `{group}'.");
            return Ok(edit::Files::default());
        }
        let add = Args(bu_opt::Parsed {
            options: vec![option("add", Some(user))],
            operands: vec![],
        });
        groups::manage(db, &add, 0, name(group.as_bytes())?)?;
        return Ok(edit::Files::default());
    }
    one(a)?;
    let groups = ["group", "ingroup", "gid"];
    if groups.iter().filter(|key| a.has(key)).count() > 1 {
        return fatal(CONFLICT, EXCLUSIVE);
    }
    if index(&db.users, user).is_none() {
        // A name that only --allow-all-names lets through is one that groupadd(8)
        // refuses, so it permits no more than the others.
        check_name(user, system, BAD_NAMES.iter().any(|key| a.has(key)))?;
    }
    if a.has("group") && !system {
        if a.0
            .options
            .iter()
            .any(|o| !matches!(o.name, "root" | "group" | "quiet") && !BAD_NAMES.contains(&o.name))
        {
            return Err(Kind::Combination.with("incompatible options"));
        }
        if index(&db.groups, user).is_some() {
            let text = format!("fatal: The group `{}' already exists.", shown(user));
            return fatal(EXISTS, text);
        }
        let gid = allocate(&db.groups, None, range(a, false)?).ok_or("ID range exhausted")?;
        edit::insert_group(db, user, gid)?;
        return Ok(edit::Files::default());
    }
    if let Some(i) = index(&db.users, user) {
        if system
            && (100..1000).contains(&number(&db.users[i][2])?)
            && a.get("uid").is_none_or(|id| id == db.users[i][2])
        {
            return Ok(edit::Files::default());
        }
        if system {
            let text = format!(
                "fatal: The user `{}' already exists, but is not a system user. Exiting.",
                shown(user)
            );
            return fatal(WRONG_KIND, text);
        }
        let text = format!("fatal: The user `{}' already exists.", shown(user));
        return fatal(EXISTS, text);
    }
    db.reserve_login(user)?;
    let private = a.has("group") || !system && !a.has("ingroup") && !a.has("gid");
    if let Some(group) = a.get("ingroup").or(a.get("gid")) {
        existing(&db.groups, "group", group)?;
    }
    if a.get("home").is_some_and(|home| !home.starts_with(b"/")) {
        return fatal(BAD_HOME, "fatal: The home dir must be an absolute path.");
    }
    if let Some(home) = a.get("home").filter(|_| !system && a.has("no-create-home") && a.get("home") != Some(b"/nonexistent")) {
        if let Err(e) = fs::metadata(ac::home_path(&root_path(a)?, path(home))?) {
            let (home, why) = (shown(home), bu_diag::file_error(&e));
            bu_sys::eprintln!("warn: The home dir {home} you specified can't be accessed: {why}\n");
        }
    }
    let ids = range(a, system)?;
    let kind = if system { "SYSTEM_" } else { "" };
    let uid = match a.get("uid") {
        Some(uid) if system && !free(&db.users, number(uid)?) => {
            let text = format!(
                "fatal: The user `{}' already exists with a different UID. Exiting.",
                shown(user)
            );
            return fatal(WRONG_KIND, text);
        }
        Some(uid) => number(uid)?,
        // The group of a system user takes the same ID only when it is free.
        None => allocate(&db.users, (private && !system).then_some(&db.groups), ids).ok_or_else(
            || {
                let text = format!(
                    "warn: No {} is available in the range {}-{} (FIRST_{kind}UID - LAST_{kind}UID).\n\
                     fatal: The user `{}' was not created.",
                    if private { "UID/GID pair" } else { "UID" },
                    ids.0,
                    ids.1,
                    shown(user)
                );
                Failure::whole(NO_FREE_ID, text)
            },
        )?,
    };
    let gid: &[u8] = if private {
        if !system && index(&db.groups, user).is_some() {
            let text = format!("fatal: The group `{}' already exists.", shown(user));
            return fatal(EXISTS, text);
        }
        if index(&db.groups, user).is_none() {
            let gid = if free(&db.groups, uid) {
                uid
            } else if system {
                allocate(&db.groups, None, ids).ok_or("ID range exhausted")?
            } else {
                return fatal(ID_USED, format!("fatal: The GID {uid} is already in use."));
            };
            edit::insert_group(db, user, gid)?;
        }
        user
    } else if let Some(group) = a.get("ingroup").or(a.get("gid")) {
        group
    } else if index(&db.groups, b"nogroup").is_none()
        && db
            .groups
            .iter()
            .any(|g| g[0] == b"nobody" && g[2] == b"65534")
    {
        b"nobody"
    } else {
        if index(&db.groups, b"nogroup").is_none() {
            edit::insert_group(db, b"nogroup", 65534)?
        }
        b"nogroup"
    };
    let default_home = [b"/home/".as_slice(), user].concat();
    let home = a.get("home").unwrap_or(if system {
        b"/nonexistent"
    } else {
        &default_home
    });
    let shell = a
        .get("shell")
        .unwrap_or(if system || a.has("disabled-login") {
            b"/usr/sbin/nologin"
        } else if cfg!(target_os = "breenix") {
            b"/bin/bsh"
        } else {
            b"/bin/bash"
        });
    let id = uid.to_string();
    let mut options = vec![
        option("uid", Some(id.as_bytes())),
        option("gid", Some(gid)),
        option("home-dir", Some(home)),
        option("shell", Some(shell)),
        option("no-create-home", None),
    ];
    if system {
        options.push(option("system", None))
    } else if let Some(i) = index(&db.groups, b"users") {
        if gid != b"users" && gid != db.groups[i][2] {
            options.push(option("groups", Some(b"users")));
        }
        if a.has("add-extra-groups") {
            bu_sys::eprintln!("warn: The user `{}' is already a member of `users'.", shown(user));
        }
    } else {
        bu_sys::eprintln!("warn: The group `users' does not exist.");
    }
    if let Some(v) = a.get("comment").or(a.get("gecos")) {
        options.push(option("comment", Some(v)))
    }
    let args = Args(bu_opt::Parsed {
        options,
        operands: vec![],
    });
    let added = edit::add(db, &args, &root_path(a)?, user);
    let files = added.map_err(|why| match why.kind {
        Kind::IdTaken => Kind::Status(FAILED).with(why),
        _ => why,
    })?;
    if !system && !a.has("disabled-password") && !a.has("disabled-login") {
        let n = lookup(&db.passwords, user)?;
        let Ok(password) = passwords::insisted() else {
            return fatal(ABORTED, format!("fatal: The user `{}' was not created.", shown(user)));
        };
        db.passwords[n][1] = password;
    }
    if !system && !a.has("comment") && !a.has("gecos") {
        let n = lookup(&db.users, user)?;
        db.users[n][4] = profile::agreed(user)?;
    }
    Ok(files)
}
/// Make the files of the new account, and its home, before the databases change.
pub(super) fn create(
    root: &Path,
    db: &Db,
    a: &Args,
    user: &[u8],
    files: &edit::Files,
) -> Result<ac::Made> {
    let mut made = files.before(root)?;
    if a.0.operands.len() != 1 || a.has("no-create-home") || a.has("group") && !a.has("system") {
        return Ok(made);
    }
    let row = &db.users[lookup(&db.users, user)?];
    if row[5] == b"/nonexistent" {
        return Ok(made);
    }
    let home = path(&row[5]);
    made.create_parents(root, home)?;
    let dest = ac::home_path(root, home)?;
    let (uid, gid) = (number(&row[2])?, number(&row[3])?);
    if let Some(owner) = edit::home_there(root, home).map_err(|why| Kind::Status(FAILED).with(why))? {
        if a.has("system") {
            return Ok(made);
        }
        let home = shown(&row[5]);
        bu_sys::eprintln!(
            "warn: The home directory `{home}' already exists.  Not touching this directory."
        );
        if owner != uid {
            bu_sys::eprintln!(
                "warn: Warning: The home directory `{home}' does not belong to the user you are \
                 currently creating."
            );
        }
        return Ok(made);
    }
    if !a.has("system") && bu_sys::user_ids().1 == 0 {
        let skeletons = ac::SKELETONS.map(Path::new);
        made.fill_home(root, home, (uid, gid), 0o700, &skeletons)?;
        return Ok(made);
    }
    made.empty_home(&dest)?;
    // The command sets umask 077. Set the final service mode while the
    // newly created directory is still owned by its creator.
    if a.has("system") {
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755)).map_err(ioerr)?;
    }
    if bu_sys::user_ids().1 == 0 {
        std::os::unix::fs::chown(&dest, Some(uid), Some(gid)).map_err(ioerr)?;
    }
    Ok(made)
}
