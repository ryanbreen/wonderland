//! Debian adduser(8) policy on the shared useradd and groupadd edits.
use super::*;
use std::os::unix::fs::PermissionsExt;

const EXCLUSIVE: &str =
    "fatal: The --group, --ingroup, and --gid options are mutually exclusive.";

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
/// The exit values of adduser(8).
pub(crate) fn status(error: &str) -> Option<u8> {
    let last = error.lines().last()?;
    Some(match last {
        _ if last.ends_with("' already exists.") => 11,
        _ if last.starts_with("fatal: The ") && last.ends_with("' does not exist.") => 12,
        _ if last.ends_with(", but is not a system user. Exiting.") => 13,
        _ if last.ends_with("' already exists with a different UID. Exiting.") => 13,
        _ if last.starts_with("fatal: The GID ") => 21,
        _ if last.ends_with("' was not created.") => 22,
        _ if error.starts_with("err: ") => 31,
        _ if last.ends_with(" must be an absolute path.") => 32,
        _ if last.ends_with(" are mutually exclusive.") => 53,
        // The original relays this refusal of useradd.
        _ if last.starts_with("UID ") && last.ends_with(" is not unique") => 82,
        _ => return None,
    })
}
/// The names that adduser(8) takes, fewer than useradd does.
fn check_name(user: &[u8], system: bool, bad: bool) -> Result<()> {
    if !parse::valid_name(user) {
        return Err("err: To avoid problems, the username should consist only of\n            \
             letters, digits, underscores, periods, and dashes, and\n            \
             not start with a dash."
            .into());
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
    Err(format!(
        "err: Please enter a username matching the regular expression\n            \
         configured via the {key} configuration variable.  Use the\n            \
         `--allow-bad-names' option to relax this check or reconfigure\n            \
         {key} in configuration."
    ))
}
/// A missing group or user, as adduser(8) says it.
fn existing(rows: &Table, kind: &str, wanted: &[u8]) -> Result<()> {
    if rows.iter().any(|r| r[0] == wanted || kind == "group" && r[2] == wanted) {
        return Ok(());
    }
    Err(format!("fatal: The {kind} `{}' does not exist.", shown(wanted)))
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
            return Err("incompatible options".into());
        }
        existing(&db.users, "user", user)?;
        existing(&db.groups, "group", name(group.as_bytes())?)?;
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
        return Err(EXCLUSIVE.into());
    }
    if index(&db.users, user).is_none() {
        check_name(user, system, a.has("allow-bad-names") || a.has("force-badname"))?;
    }
    if a.has("group") && !system {
        if a.0
            .options
            .iter()
            .any(|o| !matches!(o.name, "root" | "group" | "quiet" | "allow-bad-names" | "force-badname"))
        {
            return Err("incompatible options".into());
        }
        if index(&db.groups, user).is_some() {
            return Err(format!("fatal: The group `{}' already exists.", shown(user)));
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
            return Err(format!(
                "fatal: The user `{}' already exists, but is not a system user. Exiting.",
                shown(user)
            ));
        }
        return Err(format!("fatal: The user `{}' already exists.", shown(user)));
    }
    db.reserve_login(user)?;
    let private = a.has("group") || !system && !a.has("ingroup") && !a.has("gid");
    if let Some(group) = a.get("ingroup").or(a.get("gid")) {
        existing(&db.groups, "group", group)?;
    }
    if a.get("home").is_some_and(|home| !home.starts_with(b"/")) {
        return Err("fatal: The home dir must be an absolute path.".into());
    }
    let ids = range(a, system)?;
    let kind = if system { "SYSTEM_" } else { "" };
    let uid = match a.get("uid") {
        Some(uid) if system && !free(&db.users, number(uid)?) => {
            return Err(format!(
                "fatal: The user `{}' already exists with a different UID. Exiting.",
                shown(user)
            ));
        }
        Some(uid) => number(uid)?,
        // The group of a system user takes the same ID only when it is free.
        None => allocate(&db.users, (private && !system).then_some(&db.groups), ids).ok_or_else(
            || {
                format!(
                    "warn: No {} is available in the range {}-{} (FIRST_{kind}UID - LAST_{kind}UID).\n\
                     fatal: The user `{}' was not created.",
                    if private { "UID/GID pair" } else { "UID" },
                    ids.0,
                    ids.1,
                    shown(user)
                )
            },
        )?,
    };
    let gid: &[u8] = if private {
        if !system && index(&db.groups, user).is_some() {
            return Err(format!("fatal: The group `{}' already exists.", shown(user)));
        }
        if index(&db.groups, user).is_none() {
            let gid = if free(&db.groups, uid) {
                uid
            } else if system {
                allocate(&db.groups, None, ids).ok_or("ID range exhausted")?
            } else {
                return Err(format!("fatal: The GID {uid} is already in use."));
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
    } else {
        eprintln!("warn: The group `users' does not exist.");
    }
    if let Some(v) = a.get("comment").or(a.get("gecos")) {
        options.push(option("comment", Some(v)))
    }
    let args = Args(bu_opt::Parsed {
        options,
        operands: vec![],
    });
    let files = edit::add(db, &args, &root_path("adduser", a)?, user)?;
    if !system && !a.has("disabled-password") && !a.has("disabled-login") {
        let n = lookup(&db.passwords, user)?;
        db.passwords[n][1] = passwords::new_password(1)?;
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
    db.preflight()?;
    let mut made = files.before(root)?;
    if a.0.operands.len() != 1 || a.has("no-create-home") || a.has("group") && !a.has("system") {
        return Ok(made);
    }
    let row = &db.users[lookup(&db.users, user)?];
    if row[5] == b"/nonexistent" {
        return Ok(made);
    }
    let home = path(&row[5]);
    let dest = ac::home_path(root, home)?;
    match fs::symlink_metadata(&dest) {
        Ok(m) if m.is_dir() => return Ok(made),
        Ok(_) => return Err("unsafe home".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(ioerr(e)),
    }
    let (uid, gid) = (number(&row[2])?, number(&row[3])?);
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
