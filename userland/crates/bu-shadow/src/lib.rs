//! Account administration. Reads and updates share the
//! lckpwdf record lock, including operations on an offline prefix.
#![forbid(unsafe_code)]
mod age;
mod check;
mod cleanup;
mod command_options;
mod commands;
mod defaults;
mod edit;
mod failure;
mod options;
mod others;
mod store;
mod subids;
use bu_accounts::{self as ac, parse};
pub use commands::{first_password, renew, sha_rounds, store_hash, yescrypt_cost};

use bu_diag::program;
use bu_messages::{raw, text, tr, Form, Message, Part};
use failure::{denied, named, Failure, Kind, Result, Words};
use std::{
    ffi::{OsStr, OsString},
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
};
use store::*;

fn ioerr(e: std::io::Error) -> Message {
    bu_diag::reason(&e)
}
fn path(v: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(v))
}
/// The day recorded as a password's last change. A caller whose real user ID
/// is 0 may pin it with SOURCE_DATE_EPOCH (seconds) for reproducible files.
/// A caller with another real user ID gets today, so a user who is not root
/// cannot move the aging of their own password with the variable, whether or
/// not the program runs set-ID.
fn change_day() -> u32 {
    if bu_sys::accounts::session::caller_uid() != 0 {
        return ac::today();
    }
    source_day()
}

fn source_day() -> u32 {
    let pinned = std::env::var_os("SOURCE_DATE_EPOCH")
        .and_then(|v| std::str::from_utf8(v.as_bytes()).ok()?.parse::<u64>().ok());
    match pinned {
        Some(seconds) => u32::try_from(seconds / 86400).unwrap_or(u32::MAX),
        None => ac::today(),
    }
}
fn number(v: &[u8]) -> Result<u32> {
    parse::id(v).ok_or_else(|| Kind::Value.with(tr!("invalid number")))
}
/// A name that a record may have.
fn name(v: &[u8]) -> Result<&[u8]> {
    if parse::known_name(v) {
        Ok(v)
    } else {
        Err(Kind::Value.with(tr!("invalid name")))
    }
}
/// A name for a new account.
fn new_user(v: &[u8]) -> Result<&[u8]> {
    if parse::valid_name(v) {
        Ok(v)
    } else {
        Err(Kind::Login.with(named!("%s: invalid user name '%s'", shown(v))))
    }
}
/// A name for a new group.
fn new_group(v: &[u8]) -> Result<&[u8]> {
    if parse::valid_name(v) && v.len() <= 32 {
        Ok(v)
    } else {
        Err(Kind::Value.with(named!("%s: invalid group name '%s'", shown(v))))
    }
}
/// The message for a value that cannot be what it is for.
type Wrong = fn(Shown) -> Words;
fn bad_base(v: Shown) -> Words {
    named!("%s: invalid base directory '%s'", v)
}
fn bad_home(v: Shown) -> Words {
    named!("%s: invalid home directory '%s'", v)
}
fn bad_shell(v: Shown) -> Words {
    named!("%s: invalid shell '%s'", v)
}
fn bad_skeleton(v: Shown) -> Words {
    tr!("invalid skeleton directory '%s'", v).into()
}
/// A home directory or a shell for a new or changed account.
fn absolute(wrong: Wrong, v: &[u8]) -> Result<&[u8]> {
    if parse::absolute(v) {
        Ok(v)
    } else {
        Err(Kind::Value.with(wrong(shown(v))))
    }
}
struct Args<'a>(bu_opt::Parsed<'a>);
impl Args<'_> {
    fn none() -> Self {
        Self(bu_opt::Parsed {
            options: vec![],
            operands: vec![],
        })
    }
    fn get(&self, key: &str) -> Option<&[u8]> {
        self.0
            .options
            .iter()
            .rev()
            .find(|o| o.name == key)?
            .value
            .map(OsStrExt::as_bytes)
    }
    /// Every value of an option that may repeat, in order.
    fn all<'b>(&'b self, key: &'b str) -> impl DoubleEndedIterator<Item = &'b [u8]> {
        let options = self.0.options.iter().filter(move |o| o.name == key);
        options.filter_map(|o| o.value.map(OsStrExt::as_bytes))
    }
    fn has(&self, key: &str) -> bool {
        self.0.options.iter().any(|o| o.name == key)
    }
}
fn root_path(args: &Args) -> Result<PathBuf> {
    if args.has("prefix") && args.has("root") {
        return Err(Kind::Combination.with(tr!("choose one root")));
    }
    let root = args.get("prefix").or(args.get("root")).map(path);
    behind_links(root.unwrap_or(Path::new("/")))
}

/// Whether `root` is this system's own. One that cannot be reached is refused.
fn is_live(root: &Path) -> Result<bool> {
    let found = fs::canonicalize(root).map_err(|e| {
        let root = shown(root.as_os_str().as_bytes());
        Kind::Status(3).with(named!("%s: cannot access chroot directory %s: %s", root, e))
    })?;
    Ok(found == Path::new("/"))
}

fn run(tool: &str, args: &Args, root: &Path, target: &[u8], live: bool) -> Result<()> {
    let _lock = ac::Lock::acquire_prefix(root)?;
    if tool == "chage" && args.has("list") {
        return edit_files(tool, args, root, target, live);
    }
    commands::locked(root, |_| edit_files(tool, args, root, target, live))
}

/// Under the locks, make one change of the databases and of the files that
/// belong to it.
fn edit_files(tool: &str, args: &Args, root: &Path, target: &[u8], live: bool) -> Result<()> {
    let old = Db::load(root)?;
    let mut db = old.clone();
    let mut files = edit::Files::default();
    edit::every_value(tool, args, &old)?;
    match tool {
        "chage" => age::change(&mut db, args, target)?,
        "groupadd" | "groupdel" | "groupmod" => edit::group(&mut db, tool, args, root, target)?,
        _ => files = edit::user(&mut db, tool, args, root, target, live)?,
    }
    let writes = db.writes(root, &old)?;
    // The original looks at the plain fields only.
    let fields = [
        "comment",
        "expiredate",
        "gid",
        "home",
        "inactive",
        "login",
        "move-home",
        "non-unique",
        "prefix",
        "root",
        "shell",
        "uid",
    ];
    let field = |o: &bu_opt::OptionValue| fields.contains(&o.name);
    if tool == "usermod" && writes.is_empty() && args.0.options.iter().all(field) {
        bu_sys::println!("usermod: no changes");
    }
    let mut made = files.before(root)?;
    if !writes.is_empty() {
        commands::replace(root, &writes, &db.renamed, &mut ac::journal::no_hook)?;
    }
    let kept = made.leave_old_home(root);
    made.keep();
    files.left_behind(tool, &kept);
    files.after(root, tool)
}

/// The signals that can be blocked, held off through a commit and its audit.
fn deferred() -> Result<bu_sys::SignalSet> {
    Ok(bu_sys::rights::all_signals().block().map_err(ioerr)?)
}

/// useradd, chage, and the others that share `edit` and `run`.
fn execute(tool: &str, args: &Args) -> Result<()> {
    let (real, effective) = bu_sys::user_ids();
    // The answer must not tell the caller which files only root can see.
    // Root sees them all, also through Debian's set-group-ID chage.
    let elevated = real != 0
        && (real != effective || bu_sys::real_gid() != bu_sys::effective_gid());
    if elevated && (args.has("root") || args.has("prefix")) {
        return Err(denied(tool));
    }
    let root = root_path(args)?;
    let live = is_live(&root)?;
    if args.has("selinux-user") {
        return Err(Kind::Status(3).with(match args.has("prefix") {
            true => named!("%s: -Z cannot be used with --prefix"),
            false => named!("%s: -Z requires SELinux enabled kernel"),
        }));
    }
    let defaults = tool == "useradd" && args.has("defaults");
    if defaults && !defaults::changes(args)? {
        return defaults::show(&root);
    }
    if live {
        commands::has_account_files()?;
    }
    if tool == "chage" && live && real != 0 {
        return age::own(args);
    }
    if real != effective || (live && effective != 0) {
        return Err(denied(tool));
    }
    if matches!(tool, "useradd" | "usermod") && !defaults {
        trusted(&root)?;
        edit::every_value(tool, args, &Db::load(&root)?)?;
    }
    let target = if defaults {
        b"-".as_slice()
    } else {
        let [login] = args.0.operands.as_slice() else {
            return Err(Kind::Names.with("expected one name"));
        };
        login.as_bytes()
    };
    trusted(&root)?;
    // No question waits for its answer under the locks.
    let answers = match tool == "chage" && age::asks(args) {
        true => age::questions(&root, args, target)?,
        false => vec![],
    };
    let given = args.0.options.iter().map(|o| (o.name, o.value));
    let answered = answers.iter().map(|(name, value)| (*name, Some(value.as_os_str())));
    let options = given.chain(answered).map(|(name, value)| bu_opt::OptionValue { name, value });
    let args = &Args(bu_opt::Parsed {
        options: options.collect(),
        operands: args.0.operands.clone(),
    });
    // Defer termination through the commit, directory sync, lock release,
    // and audit. The kernel releases the POSIX lock even on abrupt exit.
    let previous = deferred()?;
    let operation = || match defaults {
        true => defaults::change(&root, args),
        false => run(tool, args, &root, target, live),
    };
    let result = if tool == "chage" && args.has("list") {
        operation()
    } else if defaults {
        cleanup::guarded(&root, &defaults::FILES, operation)
    } else {
        cleanup::journaled(&root, operation)
    };
    if live {
        let label = if parse::known_name(target) {
            std::str::from_utf8(target).unwrap_or("-")
        } else {
            "-"
        };
        ac::audit(Path::new("/"), tool, label, result.is_ok());
    }
    previous.restore().map_err(ioerr)?;
    result
}

/// deluser, addgroup, and delgroup, which have the exit values of their manuals.
pub fn debian(tool: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    commands::deluser::main(tool, version, &argv.skip(1).collect::<Vec<_>>())
}

/// What passwd, chsh, and chfn ask the rules of pam.d(5), which this crate does not know.
pub enum Question<'a> {
    /// Whether the caller, if they have an account, is who they say, and may use the program.
    MayUse { tool: &'a str, caller: Option<&'a [u8]> },
    /// Have the user of this account choose a new password, and store it.
    NewPassword { user: &'a [u8], expired_only: bool, silent: bool, from_stdin: bool },
}
/// Answers with why not. A system without rules has no answer, and the program then decides itself.
pub type Rules = fn(Question) -> Option<std::result::Result<(), String>>;
fn no_rules(_: Question) -> Option<std::result::Result<(), String>> {
    None
}

/// Run a shadow tool; `version` is the command's own.
pub fn main(tool: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    main_under(no_rules, tool, version, argv)
}
/// The same for one that follows rules.
pub fn main_under(rules: Rules, tool: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::rights::begin();
    bu_sys::quiet_sigpipe();
    if tool == "useradd" {
        bu_messages::begin(&["shadow"]);
    }
    let argv: Vec<_> = argv.skip(1).collect();
    let diag = bu_diag::Diagnostics(tool);
    let shared = command_options::options(tool);
    let (help, specs) = shared.unwrap_or_else(|| options::options(tool));
    let args = match bu_opt::getopt_native(specs, &argv) {
        Ok(parsed) => Args(parsed),
        Err(wrong) => return diag.usage_os(&wrong, Kind::Option.status(tool)),
    };
    if args.has("help") {
        return diag.report_help(help, 0);
    }
    if args.has("version") {
        return diag.report_version(version, 0);
    }
    let result = match shared {
        Some(_) => commands::execute(tool, &args, rules),
        None if matches!(tool, "pwck" | "grpck") => check::run(tool, &args),
        None => execute(tool, &args),
    };
    if let Some(why) = others::warning() {
        tr!("%s: warning: %s", program(tool), why).tell_line();
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            match why.kind {
                Kind::Names => bu_messages::help(help).tell(),
                _ => why.report(tool),
            }
            ExitCode::from(why.kind.status(tool))
        }
    }
}

#[cfg(test)]
mod tests;
