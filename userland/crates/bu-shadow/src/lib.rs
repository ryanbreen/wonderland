//! Account administration. Reads and updates share the
//! lckpwdf record lock, including operations on an offline prefix.
#![forbid(unsafe_code)]
mod age;
mod cleanup;
mod command_options;
mod commands;
mod defaults;
mod edit;
mod options;
mod store;
mod subids;
use bu_accounts::{self as ac, parse, Result};
pub use commands::{first_password, renew};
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
    parse::id(v).ok_or_else(|| "invalid number".into())
}
/// A name that a record may have.
fn name(v: &[u8]) -> Result<&[u8]> {
    if parse::known_name(v) {
        Ok(v)
    } else {
        Err("invalid name".into())
    }
}
/// A name for a new account.
fn new_user(v: &[u8]) -> Result<&[u8]> {
    if parse::valid_name(v) {
        Ok(v)
    } else {
        Err(format!("invalid user name '{}'", shown(v)))
    }
}
/// A name for a new group.
fn new_group(v: &[u8]) -> Result<&[u8]> {
    if parse::valid_name(v) && v.len() <= 32 {
        Ok(v)
    } else {
        Err(format!("invalid group name '{}'", shown(v)))
    }
}
/// A home directory or a shell for a new or changed account.
fn absolute<'a>(what: &str, v: &'a [u8]) -> Result<&'a [u8]> {
    if parse::absolute(v) {
        Ok(v)
    } else {
        Err(format!("invalid {what} '{}'", shown(v)))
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
        return Err("choose one root".into());
    }
    let root = args.get("prefix").or(args.get("root")).map(path);
    if matches!(tool, "pwck" | "grpck") && !args.0.operands.is_empty() {
        let [a, b] = args.0.operands.as_slice() else {
            return Err("expected both account files".into());
        };
        // A file that does not open is reported before the paths are compared.
        for file in [a, b] {
            if fs::File::open(file).is_err() {
                return Err(format!("cannot open {}", bu_diag::option_value(file)));
            }
        }
        let dir = Path::new(a)
            .parent()
            .and_then(Path::parent)
            .ok_or("expected paths under etc")?;
        let (first, second) = if tool == "pwck" {
            ("etc/passwd", "etc/shadow")
        } else {
            ("etc/group", "etc/gshadow")
        };
        if root.is_some() || dir.join(first) != Path::new(a) || dir.join(second) != Path::new(b) {
            return Err("expected account files from the same root".into());
        }
        return Ok(if dir.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            dir.to_owned()
        });
    }
    Ok(root.unwrap_or(Path::new("/")).to_owned())
}

fn run(tool: &str, args: &Args, root: &Path, target: &[u8], live: bool) -> Result<()> {
    let lock = ac::Lock::acquire_prefix(root)?;
    let old = Db::load(root)?;
    let mut db = old.clone();
    let mut files = edit::Files::default();
    let check = matches!(tool, "pwck" | "grpck");
    if check {
        if args.has("sort") && args.has("read-only") {
            return Err("cannot sort in read-only mode".into());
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
        println!("usermod: no changes");
    }
    let made = files.before(root)?;
    ac::replace_set(root, &writes, &mut || Ok(()))?;
    made.keep();
    let result = files.after(root, tool);
    drop(lock);
    result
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
    blocked.block().map_err(ioerr)
}

fn execute(tool: &str, version: &str, argv: &[OsString]) -> Result<()> {
    if let Some((help, specs)) = command_options::options(tool) {
        let a = Args(match bu_opt::getopt_native(specs, argv) {
            Ok(parsed) => parsed,
            Err(message) if tool == "lslogins" => {
                use std::io::Write;
                let mut stderr = std::io::stderr().lock();
                stderr.write_all(b"lslogins: ").map_err(ioerr)?;
                stderr.write_all(message.as_bytes()).map_err(ioerr)?;
                writeln!(stderr, "\nTry 'lslogins --help' for more information.").map_err(ioerr)?;
                return Err(String::new());
            }
            Err(_) => return Err("invalid option or missing value".into()),
        });
        if a.has("help") {
            print!("{help}");
            return Ok(());
        }
        if a.has("version") {
            println!("{}", bu_diag::version_line(tool, version));
            return Ok(());
        }
        return commands::execute(tool, &a);
    }
    let (help, options) = options::options(tool);
    let args =
        Args(bu_opt::getopt_native(options, argv).map_err(|_| "invalid option or missing value")?);
    if args.has("help") {
        print!("{help}");
        return Ok(());
    }
    if args.has("version") {
        println!("{}", bu_diag::version_line(tool, version));
        return Ok(());
    }
    let root = root_path(tool, &args)?;
    let live = fs::canonicalize(&root).map_err(ioerr)? == Path::new("/");
    let defaults = tool == "useradd" && args.has("defaults");
    if defaults && !defaults::changes(&args)? {
        return defaults::show(&root);
    }
    let (real, effective) = bu_sys::user_ids();
    if real != effective || (live && effective != 0) {
        return Err("root required".into());
    }
    let target = if defaults || matches!(tool, "pwck" | "grpck") {
        b"-".as_slice()
    } else {
        let [login] = args.0.operands.as_slice() else {
            return Err("expected one name".into());
        };
        login.as_bytes()
    };
    trusted(&root)?;
    // Defer termination through the commit, directory sync, lock release,
    // and audit. The kernel releases the POSIX lock even on abrupt exit.
    let previous = deferred()?;
    let operation = || match defaults {
        true => defaults::change(&root, &args),
        false => run(tool, &args, &root, target, live),
    };
    let result = if matches!(tool, "pwck" | "grpck") && !args.has("sort")
        || tool == "chage" && args.has("list")
    {
        operation()
    } else {
        cleanup::guarded(&root, operation)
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
    commands::deluser::main(tool, version, &argv.skip(1).collect::<Vec<_>>())
}

/// Run a shadow tool; `version` is the command's own.
pub fn main(tool: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    match execute(tool, version, &argv.skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // adduser(8) reports as "fatal: ..." without its name.
            if ["fatal: ", "warn: ", "err: "].iter().any(|p| e.starts_with(p)) {
                eprintln!("{e}")
            } else if !e.is_empty() {
                eprintln!("{tool}: {e}")
            }
            ExitCode::from(exit_status(tool, &e))
        }
    }
}

fn exit_status(tool: &str, error: &str) -> u8 {
    if tool == "adduser" {
        if let Some(status) = commands::adduser::status(error) {
            return status;
        }
    }
    if tool == "passwd" {
        return match error {
            commands::passwords::PASSWORDLESS => 3,
            "password file busy" => 5,
            commands::passwords::UNCHANGED => 10,
            "invalid option or missing value"
            | "expected one name"
            | "invalid number"
            | "incompatible options" => 6,
            _ => 1,
        };
    }
    // The reference names the account in these, so they match by shape.
    let named = |kind: &str, tail: &str| {
        error.starts_with(kind) && error.ends_with(tail) && error.contains(" '")
    };
    match error {
        _ if tool == "chpasswd" && error.starts_with("line ") => 1,
        _ if error.starts_with("unsupported crypt method: ") => 2,
        _ if tool == "gpasswd"
            && (error.contains("' is not a member of '")
                || error.ends_with("' does not exist in /etc/group")) =>
        {
            3
        }
        "invalid option or missing value"
        | "expected one name"
        | "incompatible options"
        | "choose one root" => 2,
        _ if matches!(tool, "pwck" | "grpck") && error.starts_with("cannot open ") => 3,
        _ if matches!(tool, "pwck" | "grpck") => 2,
        _ if named("user", "' does not exist") || named("group", "' does not exist") => {
            match tool {
                "chfn" | "chsh" => 1,
                "gpasswd" => 3,
                _ => 6,
            }
        }
        _ if named("user", "' already exists") || named("group", "' already exists") => 9,
        _ if error.starts_with("cannot remove the primary group of user '") => 8,
        _ if error.starts_with("invalid user name '") => {
            if tool == "useradd" { 19 } else { 3 }
        }
        _ if error.starts_with("invalid subordinate ") => 3,
        _ if error.starts_with("configuration error") || error.starts_with("-K ") => 3,
        "-Z requires SELinux enabled kernel" | "homedir must be an absolute path" => 3,
        "no options" => 2,
        edit::UNCHANGED_OWNER => 12,
        _ if error.starts_with(edit::UNREMOVED) || error.contains(edit::KEPT) => 12,
        _ if error.starts_with("options -")
            || error.contains(" flag is only allowed with the -")
            || error.contains(", you cannot use the flags -")
            || error.ends_with(" are mutually exclusive flags")
            || error.ends_with(" flags are exclusive") =>
        {
            2
        }
        _ if error.starts_with("Invalid member username ") => 10,
        _ if ["UID ", "GID "].iter().any(|kind| error.starts_with(kind)) => 4,
        _ if error.starts_with("invalid ") && error.ends_with('\'') => 3,
        _ if error.ends_with("' is not a valid group name") => 3,
        "invalid number" | "invalid name" | "invalid date" => 3,
        "ID reserved or already in use" => 4,
        "unknown account or group" => 6,
        "user has running processes" => 8,
        "group exists"
        | "login already in use" => 9,
        _ => 1,
    }
}

#[cfg(test)]
mod tests;
