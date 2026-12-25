//! Account administration. Reads and updates share the
//! lckpwdf record lock, including operations on an offline prefix.
#![forbid(unsafe_code)]
mod age;
mod cleanup;
mod command_options;
mod commands;
mod defaults;
mod edit;
mod failure;
mod options;
mod store;
mod subids;
use bu_accounts::{self as ac, parse};
pub use commands::{first_password, renew};
use failure::{Failure, Kind, Result};
use std::{
    ffi::{OsStr, OsString},
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
};
use store::*;

fn ioerr(e: std::io::Error) -> String {
    bu_diag::file_error(&e)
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
    if bu_sys::user_ids().0 != 0 {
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
    parse::id(v).ok_or_else(|| Kind::Value.with("invalid number"))
}
/// A name that a record may have.
fn name(v: &[u8]) -> Result<&[u8]> {
    if parse::known_name(v) {
        Ok(v)
    } else {
        Err(Kind::Value.with("invalid name"))
    }
}
/// A name for a new account.
fn new_user(v: &[u8]) -> Result<&[u8]> {
    if parse::valid_name(v) {
        Ok(v)
    } else {
        Err(Kind::Login.with(format!("invalid user name '{}'", shown(v))))
    }
}
/// A name for a new group.
fn new_group(v: &[u8]) -> Result<&[u8]> {
    if parse::valid_name(v) && v.len() <= 32 {
        Ok(v)
    } else {
        Err(Kind::Value.with(format!("invalid group name '{}'", shown(v))))
    }
}
/// A home directory or a shell for a new or changed account.
fn absolute<'a>(what: &str, v: &'a [u8]) -> Result<&'a [u8]> {
    if parse::absolute(v) {
        Ok(v)
    } else {
        Err(Kind::Value.with(format!("invalid {what} '{}'", shown(v))))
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
fn root_path(tool: &str, args: &Args) -> Result<PathBuf> {
    if args.has("prefix") && args.has("root") {
        return Err(Kind::Combination.with("choose one root"));
    }
    let root = args.get("prefix").or(args.get("root")).map(path);
    if matches!(tool, "pwck" | "grpck") && !args.0.operands.is_empty() {
        let [a, b] = args.0.operands.as_slice() else {
            return Err(Kind::Combination.with("expected both account files"));
        };
        // A file that does not open is reported before the paths are compared.
        for file in [a, b] {
            if fs::File::open(file).is_err() {
                return Err(Kind::Status(3).with(format!("cannot open {}", bu_diag::option_value(file))));
            }
        }
        let dir = Path::new(a)
            .parent()
            .and_then(Path::parent)
            .ok_or(Kind::Combination.with("expected paths under etc"))?;
        let (first, second) = if tool == "pwck" {
            ("etc/passwd", "etc/shadow")
        } else {
            ("etc/group", "etc/gshadow")
        };
        if root.is_some() || dir.join(first) != Path::new(a) || dir.join(second) != Path::new(b) {
            return Err(Kind::Combination.with("expected account files from the same root"));
        }
        return Ok(if dir.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            dir.to_owned()
        });
    }
    Ok(root.unwrap_or(Path::new("/")).to_owned())
}

/// Whether `root` is this system's own. One that cannot be reached is refused.
fn is_live(root: &Path) -> Result<bool> {
    let found = fs::canonicalize(root).map_err(|e| {
        let (root, why) = (root.as_os_str(), bu_diag::file_error(&e));
        let root = bu_diag::option_value(root);
        Kind::Status(3).with(format!("cannot access chroot directory {root}: {why}"))
    })?;
    Ok(found == Path::new("/"))
}

fn run(tool: &str, args: &Args, root: &Path, target: &[u8], live: bool) -> Result<()> {
    let _lock = ac::Lock::acquire_prefix(root)?;
    if args.has(if tool == "chage" { "list" } else { "read-only" }) {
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
    let check = matches!(tool, "pwck" | "grpck");
    if check {
        if args.has("sort") && args.has("read-only") {
            return Err(Kind::Combination.with("-s and -r are incompatible"));
        }
        edit::check(&mut db, tool, args, root)?;
    } else {
        old.validate_edit()?;
        let user = target;
        match tool {
            "chage" => age::change(&mut db, args, user)?,
            "groupadd" | "groupdel" | "groupmod" => edit::group(&mut db, tool, args, root, user)?,
            _ => files = edit::user(&mut db, tool, args, root, user, live)?,
        }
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
        commands::replace(root, &writes, &mut ac::journal::no_hook)?;
    }
    let kept = made.leave_old_home();
    made.keep();
    files.left_behind(tool, &kept);
    files.after(root, tool)
}

/// The signals that can be blocked, held off through a commit and its audit.
fn deferred() -> Result<bu_sys::SignalSet> {
    let mut blocked = bu_sys::SignalSet::default();
    for n in 1..=bu_sys::signal::LAST_NAMED {
        if let Some(s) = bu_sys::Signal::from_number(n) {
            if !matches!(s, bu_sys::Signal::KILL | bu_sys::Signal::STOP) {
                blocked.insert(s)
            }
        }
    }
    Ok(blocked.block().map_err(ioerr)?)
}

/// useradd, chage, pwck, and the others that share `edit` and `run`.
fn execute(tool: &str, args: &Args) -> Result<()> {
    let root = root_path(tool, args)?;
    let live = is_live(&root)?;
    if args.has("selinux-user") {
        return Err(Kind::Status(3).with(match args.has("prefix") {
            true => "-Z cannot be used with --prefix",
            false => "-Z requires SELinux enabled kernel",
        }));
    }
    let defaults = tool == "useradd" && args.has("defaults");
    if defaults && !defaults::changes(args)? {
        return defaults::show(&root);
    }
    if live {
        commands::has_account_files()?;
    }
    let (real, effective) = bu_sys::user_ids();
    if real != effective || (live && effective != 0) {
        return Err("root required".into());
    }
    let target = if defaults || matches!(tool, "pwck" | "grpck") {
        b"-".as_slice()
    } else {
        let [login] = args.0.operands.as_slice() else {
            return Err(Kind::Combination.with("expected one name"));
        };
        login.as_bytes()
    };
    trusted(&root)?;
    // Defer termination through the commit, directory sync, lock release,
    // and audit. The kernel releases the POSIX lock even on abrupt exit.
    let previous = deferred()?;
    let operation = || match defaults {
        true => defaults::change(&root, args),
        false => run(tool, args, &root, target, live),
    };
    let result = if matches!(tool, "pwck" | "grpck") && !args.has("sort")
        || tool == "chage" && args.has("list")
    {
        operation()
    } else if defaults {
        cleanup::guarded(&root, defaults::FILE, operation)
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

/// Run a shadow tool; `version` is the command's own.
pub fn main(tool: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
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
        Some(_) => commands::execute(tool, &args),
        None => execute(tool, &args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            why.report(tool);
            ExitCode::from(why.kind.status(tool))
        }
    }
}

#[cfg(test)]
mod tests;
