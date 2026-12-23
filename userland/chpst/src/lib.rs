//! chpst, and daemontools' envdir, envuidgid, setuidgid, and softlimit: change
//! the process state, then run a program.
#![forbid(unsafe_code)]
use bu_service::{
    account::{self, Identity},
    complain, number, reason, Stop, TROUBLE,
};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::{
        fd::{AsRawFd, IntoRawFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::OpenOptionsExt,
            process::CommandExt,
        },
    },
    path::Path,
    process::{Command, ExitCode},
};

/// The five programs differ in their options, messages, and usage status.
struct Tool {
    name: &'static str,
    usage: &'static str,
    help: &'static str,
    /// The words before the program that aren't options.
    leading: usize,
    flags: &'static [u8],
    values: &'static [u8],
    wrong_use: u8,
}

const TOOLS: [Tool; 5] = [
    Tool {
        name: "chpst",
        usage: "chpst [-vVP012] [-u user[:group]] [-U user[:group]] [-b argv0] [-e dir] [-/ root] [-C pwd] [-n nice] [-l|-L lock] [-m n] [-d n] [-o n] [-p n] [-f n] [-c n] [-t n] prog",
        help: "Change the process state, then run prog.\n\
            \x20 -u USER[:GROUP...]  run as this user and these groups; :UID:GID takes numbers\n\
            \x20 -U USER[:GROUP]     set UID and GID in the environment\n\
            \x20 -b ARGV0            pass this argument zero\n\
            \x20 -e DIR              set the environment from the files in DIR\n\
            \x20 -/ ROOT, -C DIR     change the root and the working directory\n\
            \x20 -n INC              add INC to the nice value\n\
            \x20 -l FILE, -L FILE    hold a lock on FILE; -L fails instead of waiting\n\
            \x20 -m, -d, -f, -c N    limit memory, data, file size, and core size to N bytes\n\
            \x20 -o, -p, -t N        limit open files, processes, and CPU seconds\n\
            \x20 -P                  start a new session and process group\n\
            \x20 -0, -1, -2          close standard input, output, or error\n\
            \x20 -v, -V              be verbose; print the version",
        leading: 0,
        flags: b"vVP012",
        values: b"uUbe/CnlLmdopfctr",
        wrong_use: 100,
    },
    Tool {
        name: "envdir",
        usage: "envdir dir child",
        help: "Run child with the environment that the files in dir describe.",
        leading: 1,
        flags: b"",
        values: b"",
        wrong_use: TROUBLE,
    },
    Tool {
        name: "envuidgid",
        usage: "envuidgid account child",
        help: "Run child with UID and GID set to the account's IDs.",
        leading: 1,
        flags: b"",
        values: b"",
        wrong_use: 100,
    },
    Tool {
        name: "setuidgid",
        usage: "setuidgid account child",
        help: "Run child as the account, with its group and no other.",
        leading: 1,
        flags: b"",
        values: b"",
        wrong_use: 100,
    },
    Tool {
        name: "softlimit",
        usage: "softlimit [-a allbytes] [-c corebytes] [-d databytes] [-f filebytes] [-l lockbytes] [-m membytes] [-o openfiles] [-p processes] [-r residentbytes] [-s stackbytes] [-t cpusecs] child",
        help: "Run child with new soft limits. The value = means the hard limit.",
        leading: 0,
        flags: b"",
        values: b"acdflmoprst",
        wrong_use: 100,
    },
];

/// Limit numbers as Linux has them, which `limits` maps on other systems.
mod limit {
    pub const CPU: i32 = 0;
    pub const FILE_SIZE: i32 = 1;
    pub const DATA: i32 = 2;
    pub const STACK: i32 = 3;
    pub const CORE: i32 = 4;
    pub const RESIDENT: i32 = 5;
    pub const PROCESSES: i32 = 6;
    pub const FILES: i32 = 7;
    pub const LOCKED: i32 = 8;
    pub const ADDRESSES: i32 = 9;
}

fn limited(option: u8) -> &'static [i32] {
    use limit::*;
    match option {
        b'a' => &[ADDRESSES],
        b'c' => &[CORE],
        b'd' => &[DATA],
        b'f' => &[FILE_SIZE],
        b'l' => &[LOCKED],
        b'm' => &[DATA, STACK, LOCKED, ADDRESSES],
        b'o' => &[FILES],
        b'p' => &[PROCESSES],
        b'r' => &[RESIDENT],
        b's' => &[STACK],
        b't' => &[CPU],
        _ => &[],
    }
}

/// What to change, in the order that `apply` changes it.
#[derive(Default)]
struct Plan<'a> {
    verbose: bool,
    session: bool,
    argv0: Option<&'a OsStr>,
    env_dir: Option<&'a OsStr>,
    env_user: Option<&'a OsStr>,
    root: Option<&'a OsStr>,
    dir: Option<&'a OsStr>,
    nice: Option<i32>,
    user: Option<&'a OsStr>,
    lock: Option<(&'a OsStr, bool)>,
    /// `None` is the hard limit.
    limits: Vec<(i32, Option<u64>)>,
    close: [bool; 3],
    /// An account name only, as daemontools takes it.
    plain: bool,
}

/// A signed increment. The reference reads an empty one as zero.
fn increment(text: &OsStr) -> Option<i32> {
    let text = text.to_str()?;
    if text.is_empty() {
        return Some(0);
    }
    text.parse().ok()
}

enum Bad {
    /// Show the usage message.
    Use,
    Version,
}

fn plan<'a>(tool: &Tool, given: &[(u8, Option<&'a OsStr>)]) -> Result<Plan<'a>, Bad> {
    let mut plan = Plan::default();
    let soft = tool.name == "softlimit";
    for &(option, value) in given {
        let text = value.unwrap_or_default();
        match option {
            _ if soft => {
                let n = match text == "=" {
                    true => None,
                    false => Some(number(text).ok_or(Bad::Use)?),
                };
                plan.limits
                    .extend(limited(option).iter().map(|&id| (id, n)));
            }
            b'v' => plan.verbose = true,
            b'V' => return Err(Bad::Version),
            b'P' => plan.session = true,
            b'0' | b'1' | b'2' => plan.close[usize::from(option - b'0')] = true,
            b'u' => plan.user = value,
            b'U' => plan.env_user = value,
            b'b' => plan.argv0 = value,
            b'e' => plan.env_dir = value,
            b'/' => plan.root = value,
            b'C' => plan.dir = value,
            b'n' => plan.nice = Some(increment(text).ok_or(Bad::Use)?),
            // One lock only, waited for or not.
            b'l' | b'L' if plan.lock.is_some() => return Err(Bad::Use),
            b'l' | b'L' => plan.lock = Some((text, option == b'l')),
            _ => {
                let n = number(text).ok_or(Bad::Use)?;
                plan.limits
                    .extend(limited(option).iter().map(|&id| (id, Some(n))));
            }
        }
    }
    Ok(plan)
}

/// An error in changing the state: what failed, on what, and why.
struct Failure {
    what: &'static str,
    operand: Option<Vec<u8>>,
    why: Option<String>,
}

fn failed(what: &'static str, error: io::Error) -> Failure {
    Failure {
        what,
        operand: None,
        why: Some(reason(&error)),
    }
}

fn failed_on(what: &'static str, operand: impl AsRef<OsStr>, error: io::Error) -> Failure {
    Failure {
        operand: Some(operand.as_ref().as_bytes().to_vec()),
        ..failed(what, error)
    }
}

/// The variables that a directory's files describe. `None` removes one.
fn read_dir(dir: &OsStr, skip_dirs: bool) -> Result<BTreeMap<OsString, Option<OsString>>, Failure> {
    const SWITCH: &str = "unable to switch to directory";
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(dir).map_err(|e| failed_on(SWITCH, dir, e))? {
        let entry = entry.map_err(|e| failed_on("unable to read directory", dir, e))?;
        let name = entry.file_name();
        if name.as_bytes().starts_with(b".") {
            continue;
        }
        let path = entry.path();
        let trouble = |e| failed_on("unable to read", &path, e);
        let mut data = Vec::new();
        let read = File::open(&path).and_then(|mut f| f.read_to_end(&mut data));
        match read {
            Ok(_) => (),
            // The file went away, or it is a link to nothing.
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) if skip_dirs && e.kind() == io::ErrorKind::IsADirectory => continue,
            Err(e) => return Err(trouble(e)),
        }
        let value = (!data.is_empty()).then(|| {
            let line = data.split(|&b| b == b'\n').next().unwrap_or_default();
            let end = line
                .iter()
                .rposition(|b| !matches!(b, b' ' | b'\t'))
                .map_or(0, |last| last + 1);
            // The environment cannot hold a null.
            let text = line[..end].iter().map(|&b| if b == 0 { b'\n' } else { b });
            OsString::from_vec(text.collect())
        });
        found.insert(name, value);
    }
    Ok(found)
}

/// chpst's `[:]USER[:GROUP...]`, or a daemontools account name.
fn identity(spec: &OsStr, plain: bool) -> Result<Identity, Failure> {
    let bytes = spec.as_bytes();
    let unknown = |what| Failure {
        what,
        operand: Some(bytes.to_vec()),
        why: None,
    };
    let lookup = |e| failed("unable to get password/group file entry", e);
    if plain {
        let found = account::user(bytes, false).map_err(lookup)?;
        let found = found.ok_or_else(|| unknown("unknown account"))?;
        return Ok(Identity::alone(found.uid, found.gid));
    }
    if let Some(ids) = bytes.strip_prefix(b":") {
        return account::numeric(ids).ok_or_else(|| Failure {
            operand: Some(ids.to_vec()),
            ..unknown("invalid uid/gids")
        });
    }
    let mut parts = bytes.split(|&b| b == b':');
    let missing = || unknown("unknown user/group");
    let name = parts.next().unwrap_or_default();
    let found = account::user(name, false)
        .map_err(lookup)?
        .ok_or_else(missing)?;
    let mut groups = Vec::new();
    for part in parts {
        groups.push(
            account::group(part, false)
                .map_err(lookup)?
                .ok_or_else(missing)?,
        );
    }
    let gid = groups.first().copied().unwrap_or(found.gid);
    if groups.is_empty() {
        groups.push(gid);
    }
    Ok(Identity {
        uid: found.uid,
        gid,
        groups,
    })
}

/// Set the soft limit, never above the hard one.
fn set_limit(id: i32, wanted: Option<u64>) -> io::Result<()> {
    let [_, hard] = bu_sys::util::limits(0, id, None)?;
    let soft = wanted.map_or(hard, |n| n.min(hard));
    bu_sys::util::limits(0, id, Some([soft, hard])).map(drop)
}

/// Change the state. The environment and the root come first, while root's
/// rights are there to read them, and the user next. The lock and the limits
/// belong to the new user.
fn apply(plan: &Plan, cmd: &mut Command, name: &str) -> Result<(), Failure> {
    if plan.session {
        // A group leader cannot start a session, and already has its group.
        if let Err(e) = bu_sys::launch::session(false) {
            if plan.verbose {
                let why = reason(&e);
                complain(&[
                    name.as_bytes(),
                    b": warning: unable to start new session: ",
                    why.as_bytes(),
                ]);
            }
        }
    }
    if let Some(dir) = plan.env_dir {
        for (name, value) in read_dir(dir, !plan.plain)? {
            match value {
                Some(value) => cmd.env(name, value),
                None => cmd.env_remove(name),
            };
        }
    }
    if let Some(root) = plan.root {
        std::env::set_current_dir(root)
            .map_err(|e| failed_on("unable to change directory", root, e))?;
        std::os::unix::fs::chroot(".")
            .map_err(|e| failed_on("unable to change root directory", root, e))?;
    }
    // Look both users up before a change that could hide the account files.
    let env_user = plan.env_user.map(|spec| identity(spec, plan.plain));
    if let Some(user) = env_user.transpose()? {
        cmd.env("UID", user.uid.to_string());
        cmd.env("GID", user.gid.to_string());
    }
    let user = plan
        .user
        .map(|spec| identity(spec, plan.plain))
        .transpose()?;
    if let Some(dir) = plan.dir {
        std::env::set_current_dir(dir)
            .map_err(|e| failed_on("unable to change directory", dir, e))?;
    }
    if let Some(more) = plan.nice {
        use bu_sys::process::{getpriority, setpriority, Scope};
        getpriority(Scope::Process, 0)
            .and_then(|nice| {
                let nice = nice.saturating_add(more);
                setpriority(Scope::Process, 0, nice)
            })
            // Systems disagree on EACCES or EPERM here.
            .map_err(|e| match e.kind() {
                io::ErrorKind::PermissionDenied => io::Error::from_raw_os_error(1),
                _ => e,
            })
            .map_err(|e| failed("unable to set nice level", e))?;
    }
    if let Some(user) = user {
        let what = match plan.plain {
            true => "unable to setgid",
            false => "unable to setgroups",
        };
        user.assume().map_err(|e| failed(what, e))?;
    }
    if let Some((path, wait)) = plan.lock {
        hold(path, wait)?;
    }
    for &(id, n) in &plan.limits {
        match set_limit(id, n) {
            // The system has no such limit, as the man pages allow.
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                if plan.verbose {
                    complain(&[
                        name.as_bytes(),
                        b": warning: a requested limit isn't supported by this system",
                    ]);
                }
            }
            result => result.map_err(|e| failed("unable to set limit", e))?,
        }
    }
    Ok(())
}

/// Take the lock and leave its descriptor open for the program.
fn hold(path: &OsStr, wait: bool) -> Result<(), Failure> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| failed_on("unable to open lock", path, e))?;
    let locked = if wait {
        file.lock()
    } else {
        file.try_lock().map_err(io::Error::from)
    };
    locked
        .and_then(|()| bu_sys::launch::inherit(file.as_raw_fd(), false))
        .map_err(|e| failed_on("unable to lock", path, e))?;
    // The program holds the lock from here on.
    let _ = file.into_raw_fd();
    Ok(())
}

/// Print a failure as the package does: chpst puts a colon before the
/// operand, and daemontools doesn't.
fn report(name: &str, failure: &Failure) -> ExitCode {
    let colon: &[u8] = if name == "chpst" { b": " } else { b" " };
    let mut parts: Vec<&[u8]> = vec![name.as_bytes(), b": fatal: ", failure.what.as_bytes()];
    if let Some(operand) = &failure.operand {
        parts.extend([colon, operand]);
    }
    if let Some(why) = &failure.why {
        parts.extend([b": ".as_slice(), why.as_bytes()]);
    }
    complain(&parts);
    TROUBLE.into()
}

pub fn run_with_args(
    name: &'static str,
    version: &'static str,
    argv: impl Iterator<Item = OsString>,
) -> ExitCode {
    bu_sys::restore_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let tool = TOOLS
        .iter()
        .find(|tool| tool.name == name)
        .unwrap_or(&TOOLS[0]);
    let prefixed = format!("{name}: usage: {}", tool.usage);
    let wrong_use = || {
        if name == "chpst" {
            return bu_service::wrong_use(tool.usage, tool.wrong_use);
        }
        complain(&[prefixed.as_bytes()]);
        ExitCode::from(tool.wrong_use)
    };
    let parsed = match bu_service::options(&args, tool.flags, tool.values) {
        Ok(parsed) => parsed,
        Err(Stop::Bad(message)) => {
            complain(&[name.as_bytes(), b": ", &message]);
            return wrong_use();
        }
        Err(stop) => {
            return bu_service::stop(name, version, tool.usage, tool.help, stop, tool.wrong_use)
        }
    };
    let mut plan = match plan(tool, &parsed.given) {
        Ok(plan) => plan,
        Err(bad) => {
            if matches!(bad, Bad::Version) {
                complain(&[bu_diag::version_line(name, version).as_bytes()]);
            }
            return wrong_use();
        }
    };
    if parsed.operands.len() <= tool.leading {
        return wrong_use();
    }
    let (leading, words) = parsed.operands.split_at(tool.leading);
    plan.plain = name != "chpst";
    match name {
        "envdir" => plan.env_dir = Some(&leading[0]),
        "envuidgid" => plan.env_user = Some(&leading[0]),
        "setuidgid" => plan.user = Some(&leading[0]),
        _ => (),
    }
    let mut cmd = Command::new(&words[0]);
    cmd.args(&words[1..]);
    if let Some(argv0) = plan.argv0 {
        cmd.arg0(argv0);
    }
    if let Err(failure) = apply(&plan, &mut cmd, name) {
        return report(name, &failure);
    }
    // The message for a program that cannot run still needs standard error.
    for fd in [0, 1, 2].into_iter().filter(|&fd| plan.close[fd]) {
        let closed = match fd {
            2 => bu_sys::launch::inherit(2, true),
            fd => {
                bu_sys::shell::close(fd as i32);
                Ok(())
            }
        };
        if let Err(e) = closed {
            return report(name, &failed("unable to close descriptor", e));
        }
    }
    let error = bu_sys::preserve_sigpipe(&mut cmd).exec();
    report(
        name,
        &failed_on("unable to run", Path::new(&words[0]), error),
    )
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_with_args("chpst", env!("CARGO_PKG_VERSION"), argv)
}
