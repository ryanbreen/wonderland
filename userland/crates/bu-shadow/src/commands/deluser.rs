//! adduser, addgroup, deluser, and delgroup: Debian's policy layer over the shared
//! account edits. Scripts depend on adduser(8)'s exit values, so each refusal
//! here carries its own.
use super::adduser::Added;
use super::policy::Policy;
use super::sweep::{self, Kept, Sweep};
use super::*;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};

const MISSING: u8 = 12;
const WRONG_KIND: u8 = 13;
const NOT_EMPTY: u8 = 41;
const NOT_A_MEMBER: u8 = 42;
const PRIMARY: u8 = 43;
const USAGE: u8 = 51;
const CONFLICT: u8 = 53;
const NOT_ROOT: u8 = 54;
const IS_ROOT: u8 = 55;
pub(crate) const FAILED: u8 = 82;

const ADDUSER: &str = "\
Usage: adduser [OPTION]... USER
  or:  adduser --group [OPTION]... GROUP
  or:  adduser [OPTION]... USER GROUP
Create a user or a group, or put a user into a group.

  --system            create a system user, without a password
  --group             create a group, or with --system a user with a group of
                        its own
  --home DIR          the home directory
  --no-create-home    do not make it
  --shell PATH        the login shell
  --comment TEXT, --gecos TEXT
                      the public profile; without it adduser asks
  --disabled-password do not ask for a password, and leave it locked
  --disabled-login    the same, with the login shell /usr/sbin/nologin
  --uid ID            use this user ID
  --firstuid ID       choose a free user ID from here
  --lastuid ID        up to here
  --firstgid ID, --lastgid ID
                      the same for a group ID
  --gid ID            the primary group by its ID, or the ID of a new group
  --ingroup GROUP     the primary group by its name
  --add-extra-groups  put the user into the groups of EXTRA_GROUPS as well
  --allow-bad-names   permit names that NAME_REGEX does not
  --allow-all-names   the same: other names fit in no account file
  --conf FILE         read the settings here, not in /etc/adduser.conf
  -q, --quiet         print warnings and errors only, the default
  --verbose, --debug  say what is done as well
  --stdoutmsglevel LEVEL, --stderrmsglevel LEVEL, --logmsglevel LEVEL
                      the least level of what goes to standard output,
                        standard error, or the log: trace, debug, info, warn,
                        err, or fatal
  -R, --root DIR      use an offline account tree owned by the caller
  -h, --help          show this help and exit
  -v, --version       show version information and exit
";
const ADDGROUP: &str = "\
Usage: addgroup [OPTION]... GROUP
Create a group with no members.

  --system            create a system group, or accept an existing one
  --gid ID            use this group ID
  --firstgid ID       choose a free ID from here
  --lastgid ID        up to here
  --allow-bad-names   permit names that NAME_REGEX does not
  --allow-all-names   the same: other names fit in no account file
  --conf FILE         read the settings here, not in /etc/adduser.conf
  -q, --quiet         print warnings and errors only, the default
  --verbose, --debug  say what is done as well
  --stdoutmsglevel LEVEL, --stderrmsglevel LEVEL, --logmsglevel LEVEL
                      the least level of what goes to standard output,
                        standard error, or the log: trace, debug, info, warn,
                        err, or fatal
  --group, --home DIR, --shell PATH, --uid ID, --comment TEXT,
  --no-create-home, --disabled-password, --disabled-login
                      accepted without effect
  -R, --root DIR      use an offline account tree owned by the caller
  -h, --help          show this help and exit
  -v, --version       show version information and exit
";
const DELUSER: &str = "\
Usage: deluser [OPTION]... USER
  or:  deluser [OPTION]... USER GROUP
Remove a user, or take a user out of a group. Use delgroup to remove a group.

  --group             accepted without effect; the name is still a user's
  --system            remove only a system user, and accept that it does not
                        exist
  --remove-home       also remove the user's home directory and mail
  --remove-all-files  also remove every file that the user owns, except in the
                        places of NO_DEL_PATHS
  --backup            first write what these two remove to USER.tar.gz
  --backup-to DIR     the same, in this directory
  --backup-suffix .gz|.bz2|.xz|.lzma|.zst
                      how to compress the backup
  --only-if-empty     accepted without effect
  --conf FILE         read the settings here, not in /etc/deluser.conf and
                        /etc/adduser.conf
  -q, --quiet         print warnings and errors only, the default
  --verbose, --debug  say what is done as well
  --stdoutmsglevel LEVEL, --stderrmsglevel LEVEL, --logmsglevel LEVEL
                      the least level of what goes to standard output,
                        standard error, or the log: trace, debug, info, warn,
                        err, or fatal
  -R, --root DIR      use an offline account tree owned by the caller
  -h, --help          show this help and exit
  -v, --version       show version information and exit
";
const DELGROUP: &str = "\
Usage: delgroup [OPTION]... GROUP
  or:  delgroup [OPTION]... USER GROUP
Remove a group, or take a user out of one. A group that is any user's primary
group stays.

  --system            remove only a system group, and accept that it does not
                        exist
  --only-if-empty     keep a group that has members
  --conf FILE         read the settings here, not in /etc/deluser.conf and
                        /etc/adduser.conf
  -q, --quiet         print warnings and errors only, the default
  --verbose, --debug  say what is done as well
  --stdoutmsglevel LEVEL, --stderrmsglevel LEVEL, --logmsglevel LEVEL
                      the least level of what goes to standard output,
                        standard error, or the log: trace, debug, info, warn,
                        err, or fatal
  --group, --remove-home, --remove-all-files, --backup, --backup-to DIR,
  --backup-suffix SUFFIX
                      accepted without effect
  -R, --root DIR      use an offline account tree owned by the caller
  -h, --help          show this help and exit
  -v, --version       show version information and exit
";
const ADD_USER: &[Spec] = &[
    Spec::new("system", None, Arg::Flag),
    Spec::new("group", None, Arg::Flag),
    Spec::new("home", None, Arg::Required),
    Spec::new("shell", None, Arg::Required),
    Spec::new("disabled-password", None, Arg::Flag),
    Spec::new("disabled-login", None, Arg::Flag),
    Spec::new("no-create-home", None, Arg::Flag),
    Spec::new("comment", None, Arg::Required),
    Spec::new("gecos", None, Arg::Required),
    Spec::new("allow-bad-names", None, Arg::Flag),
    Spec::new("allow-badname", None, Arg::Flag),
    Spec::new("force-badname", None, Arg::Flag),
    Spec::new("allow-all-names", None, Arg::Flag),
    Spec::new("add-extra-groups", None, Arg::Flag),
    Spec::new("add_extra_groups", None, Arg::Flag),
    Spec::new("firstuid", None, Arg::Required),
    Spec::new("lastuid", None, Arg::Required),
    Spec::new("firstgid", None, Arg::Required),
    Spec::new("lastgid", None, Arg::Required),
    Spec::new("ingroup", None, Arg::Required),
    Spec::new("uid", None, Arg::Required),
    Spec::new("gid", None, Arg::Required),
    Spec::new("conf", None, Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("verbose", None, Arg::Flag),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("stdoutmsglevel", None, Arg::Required),
    Spec::new("stderrmsglevel", None, Arg::Required),
    Spec::new("logmsglevel", None, Arg::Required),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];
/// addgroup is adduser --group, and takes the same options.
const ADD_GROUP: &[Spec] = ADD_USER;
const DELETE: &[Spec] = &[
    Spec::new("system", None, Arg::Flag),
    Spec::new("group", None, Arg::Flag),
    Spec::new("remove-home", None, Arg::Flag),
    Spec::new("only-if-empty", None, Arg::Flag),
    Spec::new("remove-all-files", None, Arg::Flag),
    Spec::new("backup", None, Arg::Flag),
    Spec::new("backup-to", None, Arg::Required),
    Spec::new("backup-suffix", None, Arg::Required),
    Spec::new("conf", None, Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("verbose", None, Arg::Flag),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("stdoutmsglevel", None, Arg::Required),
    Spec::new("stderrmsglevel", None, Arg::Required),
    Spec::new("logmsglevel", None, Arg::Required),
    Spec::new("root", Some('R'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];

type Done<T = ()> = Result<T>;
fn refuse<T>(status: u8, why: impl Into<Words>) -> Done<T> {
    Err(Kind::Status(status).with(why))
}
fn not_root(action: &str) -> Failure {
    let side = if action == "add" { "to" } else { "from" };
    let text = format!("fatal: Only root may {action} a user or group {side} the system.");
    Failure::whole(NOT_ROOT, text)
}
/// Refuse with the reference's text, as in "fatal: The user `ann' does not exist."
fn fatal<T>(status: u8, text: impl Into<Words>) -> Done<T> {
    Err(Failure::whole(status, text))
}
/// A name as adduser(8) quotes it: `name'.
fn quoted(name: &[u8]) -> String {
    format!("`{}'", shown(name))
}


/// An option behind --comment or --gecos is no profile, which is empty then.
fn with_profile(argv: &[OsString]) -> Vec<OsString> {
    let end = argv.iter().position(|word| word == "--").unwrap_or(argv.len());
    let value = |word: &OsString| word == "-" || !word.as_bytes().starts_with(b"-");
    let mut out = argv.to_vec();
    for (i, word) in out[..end].iter_mut().enumerate() {
        if (*word == "--comment" || *word == "--gecos") && !argv.get(i + 1).is_some_and(value) {
            word.push("=");
        }
    }
    out
}

#[test]
fn a_profile_is_no_option() {
    let words = |text: &str| text.split(' ').map(OsString::from).collect::<Vec<_>>();
    for (given, taken) in [
        ("--comment --quiet a", "--comment= --quiet a"),
        ("a --gecos", "a --gecos="),
        ("--comment - a", "--comment - a"),
        ("--gecos --comment x --gecos", "--gecos= --comment x --gecos="),
        ("--comment --gecos", "--comment= --gecos="),
        ("--comment a --comment", "--comment a --comment="),
        ("-- --comment --quiet", "-- --comment --quiet"),
    ] {
        assert_eq!(with_profile(&words(given)), words(taken), "{given}");
    }
}

pub(crate) fn main(tool: &str, version: &str, argv: &[OsString]) -> ExitCode {
    let diag = Diagnostics(tool);
    let (help, specs) = match tool {
        "adduser" => (ADDUSER, ADD_USER),
        "addgroup" => (ADDGROUP, ADD_GROUP),
        "delgroup" => (DELGROUP, DELETE),
        _ => (DELUSER, DELETE),
    };
    let argv = &with_profile(argv);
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
    let names: Vec<&[u8]> = a.0.operands.iter().map(|name| name.as_bytes()).collect();
    let adds = matches!(tool, "adduser" | "addgroup");
    if !matches!(names.len(), 1 | 2) {
        return fatal(USAGE, "fatal: Only one or two names allowed.");
    }
    if tool == "addgroup" && names.len() == 2 {
        return fatal(USAGE, "fatal: addgroup with two arguments is an unspecified operation.");
    }
    let uid = bu_sys::user_ids();
    let root = root_path(a)?;
    if !a.has("root") {
        super::has_account_files()?;
    }
    let denied = not_root(if adds { "add" } else { "remove" });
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
    let mask = bu_sys::replace_umask(0o077);
    let policy = Policy::load(tool, a, &root, live)?;
    let work = Work { tool, a, policy: &policy, root: &root, live };
    let done = work.edit(&names);
    if live {
        let label = std::str::from_utf8(names[0]).unwrap_or("-");
        let label = if parse::known_name(names[0]) { label } else { "-" };
        ac::audit(&root, tool, label, done.is_ok());
    }
    bu_sys::replace_umask(mask);
    let result = done.and_then(|(db, next)| match next {
        Next::Nothing => Ok(()),
        Next::Added(added) => added.finish(&db, &policy),
        Next::Removed(removed) => removed.finish(&work),
    });
    result.inspect_err(|why| policy.log_failure(why))
}

struct Work<'a> {
    tool: &'a str,
    a: &'a Args<'a>,
    policy: &'a Policy,
    root: &'a Path,
    live: bool,
}
/// What follows once the databases have changed.
enum Next {
    Nothing,
    Added(Added),
    Removed(Removed),
}
impl Work<'_> {
    fn edit(&self, names: &[&[u8]]) -> Done<(Db, Next)> {
        let Self { tool, policy, root, .. } = *self;
        let old = snapshot(root)?;
        let mut db = old.clone();
        let next = self.change(&mut db, names);
        if let Some(why) = others::warning() {
            policy.warn(&format!("{}.", why.lossy()));
        }
        let next = next?;
        if old != db {
            guarded(root, &old, |_| match &next {
                Next::Added(added) => {
                    db.check(&old)?;
                    let made = added.create(root, &db, policy)?;
                    publish(root, &old, &db)?;
                    made.keep();
                    added.files.after(root, tool)
                }
                _ => publish(root, &old, &db),
            })?;
        }
        Ok((db, next))
    }
    /// What the names ask for, in the copy of the databases.
    fn change(&self, db: &mut Db, names: &[&[u8]]) -> Done<Next> {
        let Self { tool, a, policy, root, .. } = *self;
        match (tool, names) {
            ("adduser", [user, group]) => adduser::enroll(db, a, policy, user, group)?,
            ("adduser", [user]) if a.has("system") || !a.has("group") => {
                return Ok(adduser::add_user(db, a, policy, root, user)?.map_or(Next::Nothing, Next::Added));
            }
            ("adduser" | "addgroup", [group, ..]) => adduser::add_group(db, a, policy, root, group)?,
            (_, [user, group]) => leave(db, a, policy, user, group)?,
            // adduser 3.152's deluser ignores --group: it removes the user NAME.
            ("delgroup", [group]) => self.delete_group(db, group)?,
            (_, [user, ..]) => return Ok(self.delete_user(db, user)?.map_or(Next::Nothing, Next::Removed)),
            (_, []) => {}
        }
        Ok(Next::Nothing)
    }
}

impl Work<'_> {
    /// With --system, a name that does not exist is already removed.
    fn find(&self, rows: &Table, kind: &str, name: &[u8]) -> Done<Option<usize>> {
        let (group, system) = (kind == "group", self.a.has("system"));
        let Some(i) = index(rows, name) else {
            if system {
                let text = format!("The {kind} {} does not exist", quoted(name));
                match group {
                    true => self.policy.warn(&format!("{text}.")),
                    false => self.policy.info(&format!("{text}, but --system was given. Exiting.")),
                }
                return Ok(None);
            }
            let word = if group { "warn" } else { "fatal" };
            return fatal(MISSING, format!("{word}: The {kind} {} does not exist.", quoted(name)));
        };
        if system {
            let ids = self.policy.range(self.a, if group { "GID" } else { "UID" }, true)?;
            if !ids.contains(&number(&rows[i][2])?) {
                let word = if group { "fatal" } else { "warn" };
                let text = format!("{word}: The {kind} {} is not a system {kind}. Exiting.", quoted(name));
                return fatal(WRONG_KIND, text);
            }
        }
        Ok(Some(i))
    }

    fn delete_group(&self, db: &mut Db, group: &[u8]) -> Done {
        let Some(i) = self.find(&db.groups, "group", group)? else {
            return Ok(());
        };
        if self.policy.either(self.a, "only-if-empty", "ONLY_IF_EMPTY")
            && members(&db.groups[i][3]).next().is_some()
        {
            return fatal(NOT_EMPTY, format!("fatal: The group {} is not empty!", quoted(group)));
        }
        // The reference runs groupdel and relays its refusal and status.
        let user = match db.users.iter().find(|u| u[3] == db.groups[i][2]) {
            Some(row) => Some(row[0].clone()),
            None => others::of_group(db.others.users(None), number(&db.groups[i][2])?)
                .map_err(|why| text!("cannot remove group '%s': %s", shown(group), why))?,
        };
        if let Some(user) = user {
            return fatal(
                FAILED,
                format!(
                    "groupdel: cannot remove the primary group of user '{}'\n\
                     fatal: `/sbin/groupdel {}' returned error code 8. Exiting.",
                    shown(&user),
                    shown(group)
                ),
            );
        }
        self.policy.info(&format!("Removing group {} ...", quoted(group)));
        edit::remove_group(db, i);
        Ok(())
    }

    /// The answer is what to remove once the account is gone.
    fn delete_user(&self, db: &mut Db, user: &[u8]) -> Done<Option<Removed>> {
        let Self { a, policy, root, live, .. } = *self;
        let Some(i) = self.find(&db.users, "user", user)? else {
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
        // A pattern that is not valid stops this before anything changes.
        (policy.protected()?, policy.kinds()?);
        let row = db.users[i].clone();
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
        let everything = a.has("remove-all-files") || policy.removes("REMOVE_ALL_FILES");
        let files = match everything || a.has("remove-home") || policy.removes("REMOVE_HOME") {
            true => Some(self.files(db, &row, uid, everything)?),
            false => None,
        };
        policy.info(&format!("Removing user {} ...", quoted(user)));
        Ok(Some(Removed { row, files }))
    }

    /// Find what goes with an account, and back it up if that is asked for.
    fn files(&self, db: &Db, row: &Row, uid: u32, everything: bool) -> Done<Doomed> {
        let Self { a, policy, root, .. } = *self;
        let (user, home) = (&row[0], &row[5]);
        policy.info("Looking for files to backup/remove ...");
        let removal = edit::Removal::find("deluser", root, user, home, uid)?;
        let known = db.others.users(Some(row));
        // The files tell only the ID.
        if everything {
            let same = db.users.iter().find(|other| parse::id(&other[2]) == Some(uid)).map(|other| &other[0]);
            let same = same.or_else(|| Some(&known.0.iter().find(|other| other.uid == uid)?.name));
            if let Some(other) = same {
                return refuse(FAILED, format!("shared user ID {uid}: user '{}' has the same files", shown(other)));
            }
            if let Some(why) = &known.1 {
                return refuse(FAILED, text!("another user can have the user ID %d too: %s", uid, why));
            }
        }
        if let Some(why) = removal.shares_home(db, root, !everything, &known)? {
            return refuse(FAILED, text!("shared home: %s", why));
        }
        let (places, names): (Vec<_>, Vec<_>) = removal.places().into_iter().unzip();
        let names: Vec<_> = names.iter().map(PathBuf::as_path).collect();
        let mut kept = Kept::load(policy, root, &names)?;
        let mut sweep = Sweep::new(root, everything.then_some(uid), &places, &mut kept, policy)?;
        if a.has("backup-to") || policy.either(a, "backup", "BACKUP") {
            let to = path(a.get("backup-to").unwrap_or_else(|| policy.value("BACKUP_TO")));
            let suffix = a.get("backup-suffix").unwrap_or_else(|| policy.value("BACKUP_SUFFIX"));
            if sweep.has(root, to) {
                let to = quoted(to.as_os_str().as_bytes());
                return fatal(FAILED, format!("fatal: The backup cannot go to {to}, which is removed as well."));
            }
            sweep.back_up(policy, root, user, to, suffix)?;
        }
        Ok(Doomed { sweep, removal })
    }
}

/// An account that is gone from the databases, and what goes with it.
struct Removed {
    row: Row,
    files: Option<Doomed>,
}
/// The files one by one, and what the account has for a home and a mailbox.
struct Doomed {
    sweep: Sweep,
    removal: edit::Removal,
}
impl Removed {
    fn finish(self, work: &Work) -> Done {
        let Work { tool, policy, root, .. } = *work;
        let row = &self.row;
        // As bu-cron has them.
        let tables = if cfg!(target_os = "freebsd") { "/var/cron/tabs" } else { "/var/spool/cron/crontabs" };
        let table = Path::new(tables).join(path(&row[0]));
        // What protects a file is looked at again, because the account is gone only now.
        let load = |removal: Option<&edit::Removal>| {
            let mut names: Vec<_> = removal.into_iter().flat_map(edit::Removal::places).map(|(_, name)| name).collect();
            names.push(table.clone());
            Kept::load(policy, root, &names.iter().map(PathBuf::as_path).collect::<Vec<_>>())
        };
        let mut done = vec![];
        if let Some(Doomed { sweep, removal }) = self.files {
            policy.info("Removing files ...");
            done.push(match load(Some(&removal)) {
                Ok(mut kept) => sweep.remove(tool, root, &mut kept, policy),
                Err(why) => Err(Kind::Files.with(format!("the user is gone, and the files are not: {why}"))),
            });
            done.push(removal.refused(tool));
        }
        // A later user of this name must not get it.
        policy.info("Removing crontab ...");
        let name = quoted(table.as_os_str().as_bytes());
        // A link on the way leads below the root, not to a crontab of this system.
        let gone = ac::find_home(root, &table).map_err(Failure::from).and_then(|found| match found {
            Some(found) => sweep::unlink(root, &found.place, &mut load(None)?)
                .map_err(|e| Failure::from(bu_diag::file_error(&e).to_string())),
            None => Ok(Ok(None)),
        });
        match gone {
            Ok(Ok(None)) => {}
            Ok(Ok(Some(why))) => policy.warn(&format!("Not removing {name}, {why}.")),
            Ok(Err(why)) => done.push(Err(Kind::Files.with(format!("cannot remove {name}: {why}")))),
            Err(why) => done.push(Err(Kind::Files.with(format!("cannot remove {name}: {why}")))),
        }
        done.push(policy.hook("deluser.local", &[&row[0], &row[2], &row[3], &row[5]]));
        // The first one gives the status, and the others are told as well.
        let mut wrong: Vec<_> = done.into_iter().filter_map(Result::err).collect();
        let last = match wrong.is_empty() {
            true => return Ok(()),
            false => wrong.remove(0),
        };
        wrong.iter().for_each(|why| why.report(tool));
        Err(last)
    }
}

fn leave(db: &mut Db, a: &Args, policy: &Policy, user: &[u8], group: &[u8]) -> Done {
    for option in ["group", "system"] {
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
    policy.info(&format!("Removing user {} from group {} ...", quoted(user), quoted(group)));
    let delete = Args(bu_opt::Parsed {
        options: vec![bu_opt::OptionValue {
            name: "delete",
            value: Some(OsStr::from_bytes(user)),
        }],
        operands: vec![],
    });
    groups::manage(Path::new("/"), db, &delete, 0, group)
}
