//! Starting the program that is to be traced. It waits for its tracer before it runs.
use crate::options::{about, refuse, Config, Refusal};
use bu_privilege::Accounts;
use bu_sys::shell::{Environment, Fork};
use bu_sys::{privilege, process, shell};
use std::ffi::{OsStr, OsString};
use std::io::{self, pipe, PipeReader, PipeWriter, Read, Write};
use std::os::unix::ffi::OsStrExt;

/// A program that waits for [`Program::go`]. It ends without having run if this is dropped before.
pub struct Program {
    pub id: i32,
    go: PipeWriter,
}
impl Program {
    pub fn go(mut self) -> io::Result<()> {
        self.go.write_all(b"g")
    }
}

/// Who the program runs as.
struct User {
    uid: u32,
    gid: u32,
    groups: Vec<u32>,
}

fn user(name: &OsStr) -> Result<User, Refusal> {
    if privilege::ids(false).is_ok_and(|ids| ids[1] != 0) {
        return refuse("You must be root to use the -u/--username option");
    }
    let bytes = name.as_bytes();
    if let Some(at) = bytes.iter().position(|&byte| byte == b':') {
        let id = |part: &[u8]| bu_privilege::id(OsStr::from_bytes(part)).ok();
        return match (id(&bytes[..at]), id(&bytes[at + 1..])) {
            (Some(uid), Some(gid)) => Ok(User { uid, gid, groups: Vec::new() }),
            _ => refuse(about("Invalid UID:GID pair '", bytes, "'")),
        };
    }
    let accounts = bu_privilege::System;
    let Some(user) = accounts.user(name) else {
        return refuse(about("Cannot find user '", bytes, "'"));
    };
    match accounts.groups(&user) {
        Ok(groups) => Ok(User { uid: user.uid, gid: user.gid, groups }),
        Err(error) => refuse(about("Cannot read the groups of '", bytes, &format!("': {}", bu_diag::file_error(&error)))),
    }
}

/// The file of the program: the first in PATH that can be run, or the name itself if it has a slash.
fn find(name: &OsStr) -> Result<Vec<u8>, Refusal> {
    let bytes = name.as_bytes();
    if bytes.contains(&b'/') {
        return match std::fs::metadata(name) {
            Ok(_) => Ok(bytes.to_vec()),
            Err(error) => refuse(about("Cannot stat '", bytes, &format!("': {}", bu_diag::file_error(&error)))),
        };
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut places = path.as_bytes().split(|&byte| byte == b':').map(|place| match place {
        b"" => bytes.to_vec(),
        place => [place, b"/", bytes].concat(),
    });
    let is_program = |file: &Vec<u8>| {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(OsStr::from_bytes(file)).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    };
    match places.find(is_program).filter(|_| !bytes.is_empty()) {
        Some(file) => Ok(file),
        None => refuse(about("Cannot find executable '", bytes, "'")),
    }
}

/// The environment of the program, with what -E changes in it.
fn environment(changes: &[(OsString, Option<OsString>)]) -> Environment {
    let mut entries: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    for (name, value) in changes {
        let at = entries.iter().position(|entry| entry.0 == *name);
        match (value, at) {
            (Some(value), Some(at)) => entries[at].1.clone_from(value),
            (Some(value), None) => entries.push((name.clone(), value.clone())),
            (None, Some(at)) => drop(entries.remove(at)),
            (None, None) => {}
        }
    }
    Environment::new(&entries)
}

/// Everything that is known before the program is forked off.
struct Plan<'a> {
    file: Vec<u8>,
    words: Vec<&'a OsStr>,
    environment: Environment,
    user: Option<User>,
    filter: Option<Vec<privilege::Instruction>>,
}
impl Plan<'_> {
    /// Become the program, after the tracer says so.
    fn run(self, mut go: PipeReader) -> ! {
        if !go.read_exact(&mut [0]).is_ok() {
            // The tracer has said why it gave up.
            std::process::exit(1);
        }
        let error = self.become_program();
        bu_sys::eprintln!("strace: {error}");
        std::process::exit(1);
    }
    fn become_program(&self) -> String {
        // While it still has the rights of root. Without them the kernel takes a filter only from a program that gives up
        // the rights of set-user-ID files, which is not done where it isn't needed.
        if let Some(filter) = &self.filter {
            const EACCES: i32 = 13;
            let result = match privilege::filter_system_calls(filter) {
                Err(error) if error.raw_os_error() == Some(EACCES) => {
                    privilege::set_no_new_privs().and_then(|()| privilege::filter_system_calls(filter))
                }
                result => result,
            };
            if let Err(error) = result {
                return format!("seccomp filter: {}", bu_diag::file_error(&error));
            }
        }
        if let Some(user) = &self.user {
            let steps = [
                ("setgroups", process::setgroups(&user.groups)),
                ("setregid", process::setresgid(user.gid, user.gid, user.gid)),
                ("setreuid", process::setresuid(user.uid, user.uid, user.uid)),
            ];
            for (name, result) in steps {
                if let Err(error) = result {
                    return format!("{name}: {}", bu_diag::file_error(&error.into()));
                }
            }
        }
        bu_sys::restore_sigpipe();
        let error = self.environment.exec_first(std::slice::from_ref(&self.file), &self.words);
        format!("exec: {}", bu_diag::file_error(&error))
    }
}

fn forked<T>(error: io::Error) -> Result<T, Refusal> {
    refuse(format!("fork: {}", bu_diag::file_error(&error)))
}

pub fn start(config: &Config, operands: &[&OsStr]) -> Result<Program, Refusal> {
    let mut words = operands.to_vec();
    let user = config.user.as_deref().map(user).transpose()?;
    let plan = Plan {
        file: find(words[0])?,
        environment: environment(&config.environment),
        user,
        filter: config.filter.then(|| crate::filter::program(&config.traced)),
        words: {
            if let Some(first) = &config.first_word {
                words[0] = first;
            }
            words
        },
    };
    let (reader, go) = pipe().or_else(forked)?;
    if config.daemon != 0 {
        return behind(config.daemon, plan, reader, go).or_else(forked);
    }
    match shell::fork().or_else(forked)? {
        Fork::Parent(id) => Ok(Program { id, go }),
        Fork::Child => {
            drop(go);
            plan.run(reader)
        }
    }
}

/// Let this process become the program, and trace it from a grandchild, so that whoever started strace waits for the
/// program itself.
fn behind(distance: u8, plan: Plan<'_>, reader: PipeReader, go: PipeWriter) -> io::Result<Program> {
    let program = std::process::id() as i32;
    let (mut names, mut name) = pipe()?;
    let (mut readiness, mut ready) = pipe()?;
    let Fork::Parent(child) = shell::fork()? else {
        // The one between them ends at once, so that the tracer is no child of the program.
        match shell::fork() {
            Ok(Fork::Child) => {}
            Ok(Fork::Parent(_)) => std::process::exit(0),
            Err(_) => std::process::exit(1),
        }
        drop((ready, reader));
        match distance {
            1 => {}
            2 => shell::set_group(0, 0)?,
            _ => drop(process::setsid()?),
        }
        name.write_all(&(std::process::id() as i32).to_ne_bytes())?;
        readiness.read_exact(&mut [0])?;
        return Ok(Program { id: program, go });
    };
    drop((name, readiness, go));
    let _ = shell::wait(child, true, false);
    let mut tracer = [0; 4];
    names.read_exact(&mut tracer)?;
    // Yama allows only an ancestor to trace, unless the program names another one. Without Yama this fails.
    let _ = privilege::set_tracer(i32::from_ne_bytes(tracer));
    ready.write_all(b"r")?;
    plan.run(reader)
}
