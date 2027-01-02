//! Debian adduser(8) policy on the shared useradd and groupadd edits.
use super::policy::{Level, Policy, Pool, DISAGREE};
use super::*;
use bu_pcre::Regex;
use std::collections::BTreeSet;
use std::ops::RangeInclusive;
use std::os::unix::fs::PermissionsExt;

const EXCLUSIVE: &str =
    "fatal: The --group, --ingroup, and --gid options are mutually exclusive.";
// The exit values of adduser(8).
const EXISTS: u8 = 11;
const MISSING: u8 = 12;
const WRONG_KIND: u8 = 13;
const ID_USED: u8 = 21;
const NO_FREE_ID: u8 = 22;
const NO_GROUP: u8 = 23;
const BAD_NAME: u8 = 31;
const BAD_HOME: u8 = 32;
const USAGE: u8 = 51;
const CONFLICT: u8 = 53;
/// adduser stopped, and took back its changes.
const ABORTED: u8 = 61;
const NO_SKELETON: u8 = 75;
/// useradd refused, and the original relays it.
const FAILED: u8 = 82;

/// Refuse with the reference's text.
fn fatal<T>(status: u8, text: impl Into<Words>) -> Result<T> {
    Err(Failure::whole(status, text))
}
fn free(db: &Db, kind: &str, id: u32) -> bool {
    let rows = if kind == "UID" { &db.users } else { &db.groups };
    !rows.iter().any(|r| parse::id(&r[2]) == Some(id)) && !db.others.has(kind, id)
}
/// The first ID in a range that nobody has, and that no pool keeps for another name.
fn allocate(db: &Db, range: RangeInclusive<u32>, kinds: &[&str], pools: &[&Pool]) -> Option<u32> {
    let rows = kinds.iter().flat_map(|kind| if *kind == "UID" { &db.users } else { &db.groups });
    let used: BTreeSet<u32> = rows.filter_map(|row| parse::id(&row[2])).collect();
    let mut free = range.filter(|id| !used.contains(id) && !pools.iter().any(|pool| pool.keeps(*id)));
    free.find(|id| !kinds.iter().any(|kind| db.others.has(kind, *id)))
}
const BAD_NAMES: [&str; 4] = ["allow-bad-names", "allow-badname", "force-badname", "allow-all-names"];
/// The names that adduser(8) and addgroup(8) take, fewer than useradd does.
fn check_name(a: &Args, policy: &Policy, user: &[u8]) -> Result<()> {
    let system = a.has("system");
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
         letters, digits, underscores, periods, at signs and dashes, and\n            \
         not start with a dash (as defined by IEEE Std 1003.1-2001). For\n            \
         compatibility with Samba machine accounts, $ is also supported\n            \
         at the end of the username.  (Use the `--allow-all-names' option\n            \
         to bypass this restriction.)"
    };
    if user.len() > 32 || !parse::valid_name(user) {
        return fatal(BAD_NAME, why);
    }
    let key = if system { "SYS_NAME_REGEX" } else { "NAME_REGEX" };
    let fits = |regex: Regex| regex.is_match_bytes(user).map_err(|why| policy.wrong(key, why));
    // A name that only --allow-all-names lets through is one that groupadd(8)
    // refuses, so it permits no more than the others.
    if BAD_NAMES.iter().any(|key| a.has(key)) || fits(policy.pattern(key)?)? {
        return Ok(());
    }
    let text = format!(
        "err: Please enter a username matching the regular expression\n            \
         configured via the {key} configuration variable.  Use the\n            \
         `--allow-bad-names' option to relax this check or reconfigure\n            \
         {key} in configuration."
    );
    fatal(BAD_NAME, text)
}
/// A missing group or user, as adduser(8) says it.
fn existing(rows: &Table, kind: &str, wanted: &[u8]) -> Result<usize> {
    index(rows, wanted).ok_or_else(|| {
        let text = format!("fatal: The {kind} `{}' does not exist.", shown(wanted));
        Failure::whole(MISSING, text)
    })
}
fn option<'a>(key: &'static str, value: Option<&'a [u8]>) -> bu_opt::OptionValue<'a> {
    bu_opt::OptionValue {
        name: key,
        value: value.map(OsStr::from_bytes),
    }
}
/// The number that an option has to be.
fn id(a: &Args, key: &str) -> Result<Option<u32>> {
    let wrong = |value| Kind::Combination.with(format!("--{key} needs a number, not '{}'", shown(value)));
    a.get(key).map(|value| parse::id(value).ok_or_else(|| wrong(value))).transpose()
}

/// Add a user to a group.
pub(super) fn enroll(db: &mut Db, a: &Args, policy: &Policy, user: &[u8], group: &[u8]) -> Result<()> {
    if a.has("system") || a.has("group") {
        return fatal(USAGE, "fatal: Specify only one name in this mode.");
    }
    existing(&db.users, "user", user)?;
    existing(&db.groups, "group", group)?;
    let (level, text) = join(db, user, group)?;
    policy.say(level, &text);
    Ok(())
}
/// The answer is what to say about it.
fn join(db: &mut Db, user: &[u8], group: &[u8]) -> Result<(Level, String)> {
    let row = existing(&db.groups, "group", group)?;
    if members(&db.groups[row][3]).any(|member| member == user) {
        let text = format!("The user `{}' is already a member of `{}'.", shown(user), shown(group));
        return Ok((Level::Warn, text));
    }
    let add = Args(bu_opt::Parsed {
        options: vec![option("add", Some(user))],
        operands: vec![],
    });
    groups::manage(Path::new("/"), db, &add, 0, group)?;
    Ok((Level::Info, format!("Adding user `{}' to group `{}' ...", shown(user), shown(group))))
}

/// Say that all IDs of a range are taken.
fn exhausted(kind: &str, ids: &RangeInclusive<u32>, end: &str, system: bool) -> String {
    let middle = if system { "SYS_" } else { "" };
    format!(
        "warn: No {kind} is available in the range {}-{} (FIRST_{middle}{end} - LAST_{middle}{end}).",
        ids.start(),
        ids.end()
    )
}

/// addgroup, and adduser --group for a group alone.
pub(super) fn add_group(db: &mut Db, a: &Args, policy: &Policy, root: &Path, group: &[u8]) -> Result<()> {
    let system = a.has("system");
    let ids = policy.range(a, "GID", system)?;
    let asked = id(a, "gid")?;
    let name = shown(group);
    let found = match index(&db.groups, group) {
        Some(i) => Some(number(&db.groups[i][2])?),
        None => db.others.gid_of(group),
    };
    if let Some(found) = found {
        if !system {
            return fatal(EXISTS, format!("fatal: The group `{name}' already exists."));
        }
        if !ids.contains(&found) {
            let text = format!("err: The group `{name}' already exists and is not a system group. Exiting.");
            return fatal(WRONG_KIND, text);
        }
        if asked.is_some_and(|gid| gid != found) {
            let text = format!("err: The group `{name}' already exists, but has a different GID. Exiting.");
            return fatal(WRONG_KIND, text);
        }
        policy.info(&format!("The group `{name}' already exists as a system group."));
        return Ok(());
    }
    check_name(a, policy, group)?;
    let pool = Pool::load(policy, root, "GID")?;
    let gid = match asked.or(pool.id(group)) {
        Some(gid) if gid == 0 || !free(db, "GID", gid) => {
            return fatal(ID_USED, format!("fatal: The GID `{gid}' is already in use."));
        }
        Some(gid) => gid,
        None => {
            policy.info(&format!("Selecting GID from range {} to {} ...", ids.start(), ids.end()));
            allocate(db, ids.clone(), &["GID"], &[&pool]).ok_or_else(|| {
                let word = if system { "err" } else { "fatal" };
                let first = exhausted("GID", &ids, "GID", system);
                Failure::whole(NO_FREE_ID, format!("{first}\n{word}: The group `{name}' was not created."))
            })?
        }
    };
    policy.info(&format!("Adding group `{name}' (GID {gid}) ..."));
    edit::insert_group(db, group, gid)
}

/// The group of all users, by its name, and None if they shall have none.
fn users_group(db: &Db, policy: &Policy, user: &[u8]) -> Result<Option<Vec<u8>>> {
    if policy.sets("USERS_GID") && policy.sets("USERS_GROUP") {
        let text = format!(
            "warn: USERS_GID and USERS_GROUP both given in configuration. This is an error.\n\
             fatal: The user `{}' was not created.",
            shown(user)
        );
        return fatal(DISAGREE, text);
    }
    match (policy.value("USERS_GID"), policy.value("USERS_GROUP")) {
        (b"-1", _) => Ok(None),
        (b"", b"") => Ok(Some(b"users".to_vec())),
        (b"", name) => Ok(Some(name.to_vec())),
        (_, _) => {
            let gid = policy.number("USERS_GID")?;
            let row = db.groups.iter().find(|row| parse::id(&row[2]) == Some(gid));
            Ok(Some(row.map_or_else(|| gid.to_string().into_bytes(), |row| row[0].clone())))
        }
    }
}

/// An account that is new in the databases, and what it needs outside of them.
pub(super) struct Added {
    pub files: edit::Files,
    /// What to say of its groups.
    notes: Vec<(Level, String)>,
    login: Vec<u8>,
    /// The mode that a new home gets, or None for one that is not made.
    home: Option<u32>,
    system: bool,
    /// Whether the user got a password.
    password: bool,
    /// The directory whose files a new home gets, and the names that stay out.
    skeleton: Option<PathBuf>,
    ignored: Regex,
}

/// Edit the databases for a new user, and say what else the account needs.
pub(super) fn add_user(db: &mut Db, a: &Args, policy: &Policy, root: &Path, user: &[u8]) -> Result<Option<Added>> {
    let system = a.has("system");
    let who = shown(user);
    if ["group", "ingroup", "gid"].iter().filter(|key| a.has(key)).count() > 1 {
        return fatal(CONFLICT, EXCLUSIVE);
    }
    let ids = policy.range(a, "UID", system)?;
    let asked = id(a, "uid")?;
    let found = match index(&db.users, user) {
        Some(i) => Some(number(&db.users[i][2])?),
        None => db.others.uid_of(user),
    };
    if let Some(found) = found {
        if system && ids.contains(&found) && asked.is_none_or(|id| id == found) {
            policy.info(&format!("The system user `{who}' already exists. Exiting.\n"));
            return Ok(None);
        }
        let more = if system { ", but is not a system user. Exiting." } else { "." };
        let text = format!("fatal: The user `{who}' already exists{more}");
        return fatal(if system { WRONG_KIND } else { EXISTS }, text);
    }
    check_name(a, policy, user)?;
    db.reserve_login(user)?;
    let (uids, gids) = (Pool::load(policy, root, "UID")?, Pool::load(policy, root, "GID")?);
    let [comment, home, shell] = uids.get(user).fields;

    // The group: one of the user's own, or one that is there.
    let everybody = if system { None } else { users_group(db, policy, user)? };
    let mut group = match (a.get("ingroup"), id(a, "gid")?) {
        (Some(name), _) => {
            if name.iter().all(u8::is_ascii_digit) {
                check_name(a, policy, name)?;
            }
            Some(existing(&db.groups, "group", name)?)
        }
        (None, Some(gid)) => {
            let row = db.groups.iter().position(|row| parse::id(&row[2]) == Some(gid));
            let none = || Failure::whole(MISSING, format!("fatal: No group with GID {gid} found."));
            Some(row.ok_or_else(none)?)
        }
        (None, None) if system || policy.yes("USERGROUPS") => None,
        (None, None) => match &everybody {
            Some(name) => Some(existing(&db.groups, "group", name)?),
            None => {
                let text = "fatal: no primary GID for user set. User not created.";
                return fatal(NO_GROUP, text);
            }
        },
    };
    let private = group.is_none() && (!system || a.has("group"));

    if a.get("home").is_some_and(|home| !home.starts_with(b"/")) {
        return fatal(BAD_HOME, "fatal: The home dir must be an absolute path.");
    }
    if !system {
        policy.info(&format!("Adding user `{who}' ..."));
        if let Some(home) = a.get("home").filter(|home| *home != b"/nonexistent") {
            match ac::reach_home(root, path(home)) {
                Ok(()) if !a.has("no-create-home") => {
                    policy.warn(&format!("The home dir {} you specified already exists.\n", shown(home)));
                }
                Err(e) if a.has("no-create-home") => {
                    let (home, why) = (shown(home), bu_diag::file_error(&e));
                    policy.warn(&format!("The home dir {home} you specified can't be accessed: {why}\n"));
                }
                _ => {}
            }
        }
    }
    // The group of a system user has an ID of its own, unless the user's was asked for.
    // The original looks for a pair also when --gid names a group that is there.
    let pair = !system && !a.has("ingroup");
    let spent = || {
        let kind = if pair { "UID/GID pair" } else { "UID" };
        let first = exhausted(kind, &ids, "UID", system);
        Failure::whole(NO_FREE_ID, format!("{first}\nfatal: The user `{who}' was not created."))
    };
    let uid = match asked.or(uids.id(user)) {
        Some(uid) if system && !free(db, "UID", uid) => {
            let text = format!("fatal: The user `{who}' already exists with a different UID. Exiting.");
            return fatal(WRONG_KIND, text);
        }
        // An ID of the pool that another account has.
        Some(uid) if asked.is_none() && !free(db, "UID", uid) => return Err(spent()),
        Some(uid) => uid,
        None => {
            let kind = if pair { "UID/GID" } else { "UID" };
            let end = if pair { "" } else { "\n" };
            policy.info(&format!("Selecting {kind} from range {} to {} ...{end}", ids.start(), ids.end()));
            let (kinds, pools): (&[&str], &[&Pool]) = match pair {
                true => (&["UID", "GID"], &[&uids, &gids]),
                false => (&["UID"], &[&uids]),
            };
            allocate(db, ids.clone(), kinds, pools).ok_or_else(spent)?
        }
    };
    let taken = |gid| fatal(ID_USED, format!("fatal: The GID {gid} is already in use."));
    if private && system {
        let there = index(&db.groups, user);
        let gid = match asked.or(gids.id(user)) {
            _ if there.is_some() => None,
            Some(gid) if !free(db, "GID", gid) => return taken(gid),
            Some(gid) => Some(gid),
            None => {
                let ids = policy.range(a, "GID", true)?;
                policy.info(&format!("Selecting GID from range {} to {} ...", ids.start(), ids.end()));
                Some(allocate(db, ids.clone(), &["GID"], &[&gids]).ok_or_else(|| {
                    let first = exhausted("GID", &ids, "GID", true);
                    Failure::whole(NO_FREE_ID, format!("{first}\nfatal: The user `{who}' was not created."))
                })?)
            }
        };
        policy.info(&format!("Adding system user `{who}' (UID {uid}) ..."));
        if let Some(gid) = gid {
            policy.info(&format!("Adding new group `{who}' (GID {gid}) ..."));
            edit::insert_group(db, user, gid)?;
        }
        group = index(&db.groups, user);
    } else if private {
        if index(&db.groups, user).is_some() || db.others.gid_of(user).is_some() {
            return fatal(EXISTS, format!("fatal: The group `{who}' already exists."));
        }
        if !free(db, "GID", uid) {
            return taken(uid);
        }
        policy.info(&format!("Adding new group `{who}' ({uid}) ..."));
        edit::insert_group(db, user, uid)?;
        group = index(&db.groups, user);
    } else if system {
        policy.info(&format!("Adding system user `{who}' (UID {uid}) ..."));
        if group.is_none() {
            // Another system calls the group of the user nobody by that name.
            let nobody = db.groups.iter().position(|g| g[0] == b"nobody" && g[2] == b"65534");
            group = index(&db.groups, b"nogroup").or(nobody);
            if group.is_none() {
                edit::insert_group(db, b"nogroup", 65534)?;
                group = index(&db.groups, b"nogroup");
            }
        }
    }
    let group = db.groups[group.ok_or("missing primary group")?].clone();
    let (named, gid) = (shown(&group[0]), shown(&group[2]));
    policy.info(&match system {
        true => format!("Adding new user `{who}' (UID {uid}) with group `{named}' ..."),
        false => format!("Adding new user `{who}' ({uid}) with group `{named} ({gid})' ..."),
    });

    let usual = match system {
        true => b"/nonexistent".to_vec(),
        false => usual_home(policy, user, &group[0]),
    };
    let home = a.get("home").map(<[u8]>::to_vec).or(home).unwrap_or(usual);
    let nologin = (system || a.has("disabled-login")).then(|| b"/usr/sbin/nologin".to_vec());
    let shell = match (a.get("shell"), nologin) {
        (Some(shell), _) => shell.to_vec(),
        (None, Some(nologin)) if !system => nologin,
        (None, nologin) => shell.or(nologin).unwrap_or_else(|| policy.value("DSHELL").to_vec()),
    };
    let uid = uid.to_string();
    let mut options = vec![
        option("uid", Some(uid.as_bytes())),
        option("gid", Some(&group[2])),
        option("home-dir", Some(&home)),
        option("shell", Some(&shell)),
        option("no-create-home", None),
    ];
    if system {
        options.push(option("system", None))
    }
    let comment = a.get("comment").or(a.get("gecos")).map(<[u8]>::to_vec).or(comment);
    if let Some(comment) = &comment {
        options.push(option("comment", Some(comment)))
    }
    let args = Args(bu_opt::Parsed {
        options,
        operands: vec![],
    });
    let files = edit::add(db, &args, root, user).map_err(|why| why.turned(Kind::Status(FAILED)))?;

    let (mut others, mut notes) = (vec![], vec![]);
    if !system {
        if policy.yes("USERGROUPS") {
            others.extend(everybody);
        }
        if policy.either(a, "add-extra-groups", "ADD_EXTRA_GROUPS") || a.has("add_extra_groups") {
            let names = policy.value("EXTRA_GROUPS").split(u8::is_ascii_whitespace);
            others.extend(names.filter(|name| !name.is_empty()).map(<[u8]>::to_vec));
        }
    }
    if !others.is_empty() {
        let all = shown(&others.join(&b", "[..])).to_string();
        notes.push((Level::Info, format!("Adding new user `{who}' to supplemental / extra groups `{all}' ...")));
    }
    for name in others {
        if index(&db.groups, &name).is_none() {
            notes.push((Level::Warn, format!("The group `{}' does not exist.", shown(&name))));
        } else if name != group[0] {
            notes.push(join(db, user, &name)?);
        }
    }
    let password = !system && !a.has("disabled-password") && !a.has("disabled-login");
    if password {
        let n = lookup(&db.passwords, user)?;
        let c = edit::Defaults::load(root)?;
        let Ok(password) = passwords::insisted(&|new| passwords::Method::usual("passwd", root, &c).hash(new)) else {
            return fatal(ABORTED, format!("fatal: The user `{who}' was not created."));
        };
        db.passwords[n][1] = password;
    }
    if !system && comment.is_none() {
        let n = lookup(&db.users, user)?;
        db.users[n][4] = profile::agreed(user)?;
    }

    let mode = match system {
        true => policy.mode("SYS_DIR_MODE"),
        false if policy.yes("SETGID_HOME") => policy.mode("DIR_MODE") | 0o2000,
        false => policy.mode("DIR_MODE"),
    };
    let place = shown(&home);
    let made = if a.has("no-create-home") {
        policy.info(&format!("Not creating home directory `{place}' as requested."));
        None
    } else if home == b"/nonexistent" {
        policy.info(&format!("Not creating `{place}'."));
        None
    } else {
        Some(mode)
    };
    Ok(Some(Added {
        files,
        notes,
        login: user.to_vec(),
        home: made,
        skeleton: skeleton(policy, root, system)?,
        ignored: policy.pattern("SKEL_IGNORE_REGEX")?,
        system,
        password,
    }))
}
/// DHOME, a directory for the group with GROUPHOMES, one for the first letter with
/// LETTERHOMES, and the login.
fn usual_home(policy: &Policy, user: &[u8], group: &[u8]) -> Vec<u8> {
    let mut home = policy.value("DHOME").to_vec();
    while home.last() == Some(&b'/') {
        home.pop();
    }
    let group = policy.yes("GROUPHOMES").then_some(group);
    let letter = policy.yes("LETTERHOMES").then_some(&user[..1]);
    for part in group.into_iter().chain(letter).chain([user]) {
        home.push(b'/');
        home.extend(part);
    }
    home
}
/// The directory of SKEL. One that a file names has to be there.
fn skeleton(policy: &Policy, root: &Path, system: bool) -> Result<Option<PathBuf>> {
    let dir = policy.value("SKEL");
    if system || dir.is_empty() {
        return Ok(None);
    }
    let missing = |why: &str| {
        let text = format!("fatal: The directory `{}' of SKEL {why}.", shown(dir));
        Failure::whole(NO_SKELETON, text)
    };
    if !parse::absolute(dir) {
        return Err(missing("is not an absolute path"));
    }
    if policy.sets("SKEL") && ac::reach_home(root, path(dir)).is_err() {
        return Err(missing("does not exist"));
    }
    Ok(Some(path(dir).to_owned()))
}

impl Added {
    /// Make the files of the new account, and its home, before the databases change.
    pub(super) fn create(&self, root: &Path, db: &Db, policy: &Policy) -> Result<ac::Made> {
        let mut made = self.files.before(root)?;
        let Some(mode) = self.home else {
            return Ok(made);
        };
        let row = &db.users[lookup(&db.users, &self.login)?];
        let home = path(&row[5]);
        made.create_parents(root, home)?;
        let dest = ac::home_path(root, home)?;
        let (uid, gid) = (number(&row[2])?, number(&row[3])?);
        let shown = shown(&row[5]);
        if let Some(owner) = edit::home_there(root, home).map_err(|why| why.turned(Kind::Status(FAILED)))? {
            if self.system {
                return Ok(made);
            }
            policy.warn(&format!("The home directory `{shown}' already exists.  Not touching this directory."));
            if owner != uid {
                policy.warn(&format!(
                    "Warning: The home directory `{shown}' does not belong to the user you are \
                     currently creating."
                ));
            }
            return Ok(made);
        }
        policy.info(&format!("Creating home directory `{shown}' ..."));
        if !self.system && bu_sys::user_ids().1 == 0 {
            let mut skeletons = vec![];
            if let Some(dir) = &self.skeleton {
                policy.info(&format!("Copying files from `{}' ...", super::shown(dir.as_os_str().as_bytes())));
                skeletons.push(dir.as_path());
                if !policy.sets("SKEL") {
                    skeletons.push(Path::new(ac::SKELETONS[1]));
                }
            }
            // The original sees the names as find(1) gives them.
            let ignored = |name: &Path| {
                let name = [b"./", name.as_os_str().as_bytes()].concat();
                self.ignored.is_match_bytes(&name).unwrap_or(false)
            };
            made.fill_home(root, home, (uid, gid), mode, &skeletons, &ignored)?;
            return Ok(made);
        }
        made.empty_home(&dest)?;
        // The command sets umask 077. Set the final mode while the newly created
        // directory is still owned by its creator.
        if self.system {
            fs::set_permissions(&dest, fs::Permissions::from_mode(mode)).map_err(ioerr)?;
        }
        if bu_sys::user_ids().1 == 0 {
            std::os::unix::fs::chown(&dest, Some(uid), Some(gid)).map_err(ioerr)?;
        }
        Ok(made)
    }
    /// What comes once the account is there, and no lock is held any more.
    pub(super) fn finish(&self, db: &Db, policy: &Policy) -> Result<()> {
        if self.password {
            bu_sys::eprintln!("passwd: password updated successfully");
        }
        for (level, text) in &self.notes {
            policy.say(*level, text);
        }
        if self.system {
            return Ok(());
        }
        let quota = policy.value("QUOTAUSER");
        // edquota knows only the users of this system.
        if policy.live && !quota.is_empty() {
            policy.info(&format!("Setting quota for user `{}' to values of user `{}' ...", shown(&self.login), shown(quota)));
            policy.helper("edquota", &[b"-p", quota, &self.login])?;
        }
        let row = &db.users[lookup(&db.users, &self.login)?];
        policy.hook("adduser.local", &[&row[0], &row[2], &row[3], &row[5]])
    }
}
