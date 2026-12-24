//! --start: run the program, in this process or detached from it.
use crate::{
    fatal,
    find::{is_null, Existence, Finder},
    notify::{Listener, VARIABLE},
    options::{Options, Priority},
    say, watch, Failure, Level, FAILED, NOTHING_DONE,
};
use bu_privilege::{Accounts, System};
use bu_sys::{
    launch, process,
    shell::{fork, Environment, Fork},
    Entry,
};
use std::{
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, PipeReader, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
    process::exit,
};

/// errno(3). Every system gives them these numbers.
const EPERM: i32 = 1;
const ENOEXEC: i32 = 8;

pub fn run(options: &Options) -> Result<u8, Failure> {
    let finder = Finder::new(options)?;
    if !finder.find(Existence::Checked)?.is_empty() {
        if options.level > Level::Quiet {
            let what = options.exec.as_deref().unwrap_or(OsStr::new("process"));
            say(&[what.as_bytes(), b" already running.\n"]);
        }
        return Ok(if options.oknodo { 0 } else { NOTHING_DONE });
    }
    // `Options` has checked that there is one.
    let program = options.program.as_deref().unwrap_or_default();
    if options.test {
        if options.level > Level::Quiet {
            say(&[preview(options, program).as_bytes()]);
        }
        return Ok(0);
    }
    let shown = program.to_string_lossy();
    watch(options.level, format_args!("Starting {shown}..."));
    let start = Start {
        options,
        program,
        groups: groups(options)?,
    };
    if !options.background {
        write_pidfile(open_pidfile(options)?, std::process::id() as i32)?;
        return Err(start.become_program(None));
    }
    watch(options.level, format_args!("Detaching to start {shown}..."));
    let listener = start.detach()?;
    watch(options.level, "Detaching complete...");
    if let Some(listener) = &listener {
        listener.wait(options)?;
    }
    Ok(0)
}

/// Every group that lists the user of --chuid, with the group to run as in the
/// place of the user's own. They are looked up before --chroot: what a service
/// can write below its root directory does not decide what root grants it.
fn groups(options: &Options) -> Result<Vec<u32>, Failure> {
    let Some(user) = &options.run_as else {
        return Ok(Vec::new());
    };
    let gid = options.group.as_ref().map_or(user.gid, |group| group.id);
    let what = format!("unable to find the groups of user {}", user.uid);
    let found = System.groups(user);
    let mut groups = found.map_err(|e| fatal(&what, OsStr::new(""), Some(&e)))?;
    groups.retain(|&id| id != gid && id != user.gid);
    groups.insert(0, gid);
    Ok(groups)
}

/// What --test says about a start.
fn preview(options: &Options, program: &OsStr) -> OsString {
    let mut line = OsString::from("Would start ");
    line.push(program);
    for argument in &options.arguments {
        line.push(" ");
        line.push(argument);
    }
    line.push(" ");
    if let Some(user) = &options.run_as {
        let (gid, group) = match &options.group {
            Some(group) => (group.id, group.text.as_os_str()),
            None => (user.gid, OsStr::new("")),
        };
        line.push(" (as user ");
        line.push(&user.name);
        line.push(format!("[{}], and group ", user.uid));
        line.push(group);
        line.push(format!("[{gid}])"));
    }
    if let Some(root) = &options.chroot {
        line.push(" in directory ");
        line.push(root);
    }
    let mut rest = String::new();
    if options.nice != 0 {
        let _ = write!(rest, ", and add {} to the priority", options.nice);
    }
    if let Some(Priority { name, level, .. }) = options.policy {
        let _ = write!(
            rest,
            ", with scheduling policy {name} with priority {level}"
        );
    }
    if let Some(Priority { name, level, .. }) = options.io_class {
        let _ = write!(
            rest,
            ", with IO scheduling class {name} with priority {level}"
        );
    }
    line.push(rest);
    line.push(".\n");
    line
}

/// What a start needs once the files outside --chroot are out of reach.
struct Start<'a> {
    options: &'a Options,
    program: &'a OsStr,
    groups: Vec<u32>,
}

/// Wait until this process may become the program, and give the path of the
/// notification socket. `None` means that the start failed.
fn permission(mut from: PipeReader) -> Option<Option<OsString>> {
    let mut bytes = Vec::new();
    from.read_to_end(&mut bytes).ok()?;
    let (_, path) = bytes.split_first()?;
    Some((!path.is_empty()).then(|| OsString::from_vec(path.to_vec())))
}

impl Start<'_> {
    /// Run the program in a new session, where init adopts it. The process between
    /// writes the PID file, so the number is there when the command returns. The
    /// program starts only after that, when this process says so through a pipe: one
    /// whose number is not recorded could not be stopped again. The original starts
    /// it anyway.
    fn detach(&self) -> Result<Option<Listener>, Failure> {
        let options = self.options;
        let failed = |e: io::Error| fatal("unable to fork", OsStr::new(""), Some(&e));
        let (from, mut to) =
            io::pipe().map_err(|e| fatal("unable to make a pipe", OsStr::new(""), Some(&e)))?;
        let between = match fork().map_err(failed)? {
            Fork::Parent(pid) => pid,
            Fork::Child => {
                drop(to);
                let done = (|| {
                    let inherited = bu_sys::replace_umask(0o022);
                    let pidfile = open_pidfile(options)?;
                    bu_sys::replace_umask(inherited);
                    // The program does not lead the session, so no terminal that it
                    // opens becomes its own.
                    process::setsid().map_err(|e| {
                        fatal("unable to start a session", OsStr::new(""), Some(&e))
                    })?;
                    match fork().map_err(failed)? {
                        Fork::Parent(pid) => write_pidfile(pidfile, pid),
                        Fork::Child => match permission(from) {
                            Some(socket) => Err(self.become_program(socket.as_deref())),
                            // The other processes have said why.
                            None => exit(i32::from(FAILED)),
                        },
                    }
                })();
                // Leave at once: what the parent has to clean up is not this
                // process's.
                exit(match done {
                    Ok(()) => 0,
                    Err(Failure::Fatal(message) | Failure::Usage(message)) => {
                        let line = [crate::NAME.as_bytes(), b": ", message.as_bytes(), b"\n"];
                        let _ = io::stderr().write_all(&line.concat());
                        i32::from(FAILED)
                    }
                })
            }
        };
        drop(from);
        let status = bu_privilege::wait(between)
            .map_err(|e| fatal("unable to wait for the child", OsStr::new(""), Some(&e)))?;
        if !status.success() {
            let why = match status.code() {
                Some(code) => format!("child returned error exit status {code}"),
                None => "child was killed".to_owned(),
            };
            return Err(Failure::Fatal(why.into()));
        }
        let listener = match options.notify {
            true => Some(self.listen()?),
            false => None,
        };
        let path = listener
            .as_ref()
            .map_or(&[][..], |listener| listener.path.as_os_str().as_bytes());
        bu_sys::ignore_sigpipe()
            .and_then(|()| to.write_all(&[b"+", path].concat()))
            .map_err(|e| fatal("unable to start ", self.program, Some(&e)))?;
        Ok(listener)
    }
}

impl Start<'_> {
    /// Make the socket of --notify-await. When that fails the program does not
    /// start, and its number may soon belong to another process, so the PID file
    /// goes. `Listener::new` can put it out of reach by changing the root directory.
    fn listen(&self) -> Result<Listener, Failure> {
        let options = self.options;
        let pidfile = options.pidfile.as_ref().filter(|_| options.make_pidfile);
        let place = pidfile.map(Path::new).and_then(|path| {
            let directory = path.parent().filter(|p| !p.as_os_str().is_empty());
            let directory = File::open(directory.unwrap_or(Path::new("."))).ok()?;
            Some((directory, path.file_name()?))
        });
        Listener::new(options).inspect_err(|_| {
            let Some((directory, name)) = &place else {
                return;
            };
            let entry = Entry {
                parent: Some(directory),
                name: Path::new(name),
            };
            // It may be /dev/null.
            if entry.status().is_ok_and(|status| status.is_file()) {
                let _ = entry.remove(false);
            }
        })
    }
}

fn open_pidfile(options: &Options) -> Result<Option<File>, Failure> {
    let Some(path) = options.pidfile.as_ref().filter(|_| options.make_pidfile) else {
        return Ok(None);
    };
    let failed = |e: &io::Error| {
        let mut quoted = path.clone();
        quoted.push("' for writing");
        fatal("unable to open pidfile '", &quoted, Some(e))
    };
    if let (false, Some(mask)) = (options.background, options.umask) {
        bu_sys::replace_umask(mask);
    }
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o644)
        .custom_flags((bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32)
        .open(path)
        .map_err(|e| failed(&e))?;
    let metadata = file.metadata().map_err(|e| failed(&e))?;
    if is_null(&metadata) {
        return Ok(None);
    }
    // Another name of the file could be one that must not be written.
    if !metadata.is_file() || metadata.nlink() > 1 {
        return Err(failed(&io::Error::other("not a file with one name")));
    }
    file.set_len(0).map_err(|e| failed(&e))?;
    Ok(Some(file))
}

fn write_pidfile(file: Option<File>, pid: i32) -> Result<(), Failure> {
    let Some(mut file) = file else {
        return Ok(());
    };
    file.write_all(format!("{pid}\n").as_bytes()).map_err(|e| {
        // The start of a number names another process.
        let _ = file.set_len(0);
        fatal("unable to write pidfile", OsStr::new(""), Some(&e))
    })
}

impl Start<'_> {
    /// Set up this process, and replace it with the program. This returns only on
    /// failure.
    fn become_program(&self, socket: Option<&OsStr>) -> Failure {
        let (options, program) = (self.options, self.program);
        if let Err(failure) = self.prepare() {
            return failure;
        }
        let mut variables: Vec<_> = std::env::vars_os().collect();
        let mut set = |name: &str, value: &OsStr| {
            variables.retain(|(old, _)| old != name);
            variables.push((name.into(), value.to_owned()));
        };
        if let Some(user) = &options.run_as {
            set("HOME", &user.home);
        }
        if let Some(path) = socket {
            set(VARIABLE, path);
        }
        let words =
            std::iter::once(program).chain(options.arguments.iter().map(OsString::as_os_str));
        let words: Vec<&OsStr> = words.collect();
        let paths = [program.as_bytes().to_vec()];
        let mut error = Environment::new(&variables).exec_first(&paths, &words);
        if error.raw_os_error() == Some(ENOEXEC) {
            error = io::Error::other("Exec format error");
        }
        fatal("unable to start ", program, Some(&error))
    }

    fn prepare(&self) -> Result<(), Failure> {
        let options = self.options;
        let plain = |what: &'static str| move |e: io::Error| fatal(what, OsStr::new(""), Some(&e));
        if options.nice != 0 {
            let what = format!("unable to alter nice level by {}", options.nice);
            let nice = process::getpriority(process::Scope::Process, 0);
            nice.and_then(|now| {
                let nice = now.saturating_add(options.nice).clamp(-20, 19);
                process::setpriority(process::Scope::Process, 0, nice)
            })
            // setpriority(2) says EACCES where nice(2) says EPERM.
            .map_err(|e| match e.kind() {
                io::ErrorKind::PermissionDenied => io::Error::from_raw_os_error(EPERM),
                _ => e,
            })
            .map_err(|e| fatal(&what, OsStr::new(""), Some(&e)))?;
        }
        if let Some(policy) = options.policy {
            bu_sys::klog::sched_setscheduler(0, policy.number, policy.level)
                .map_err(plain("unable to set process scheduler"))?;
        }
        if let Some(class) = options.io_class {
            // ioprio_set(2) packs the class above 13 bits of level. 1 is a process.
            let packed = class.number << 13 | class.level as u32;
            bu_sys::klog::ioprio(1, 0, Some(packed))
                .map_err(plain("unable to alter IO priority"))?;
        }
        if let Some(mask) = options.umask {
            bu_sys::replace_umask(mask & 0o777);
        }
        let null = match options.background && options.close {
            true => Some(open_null()?),
            false => None,
        };
        if let Some(root) = &options.chroot {
            change_root(root)?;
        }
        enter(&options.chdir)?;
        let output = match &options.output {
            None => None,
            Some(path) => Some(open_output(path).map_err(|e| {
                let mut quoted = path.clone();
                quoted.push("'");
                fatal("unable to open '", &quoted, Some(&e))
            })?),
        };
        self.change_identity()?;
        if options.background {
            let failed = plain("unable to redirect the standard files");
            if let Some(null) = &null {
                launch::redirect(null, 0).map_err(failed)?;
            }
            if let Some(output) = output.as_ref().or(null.as_ref()) {
                launch::redirect(output, 1).map_err(failed)?;
                launch::redirect(output, 2).map_err(failed)?;
            }
            if options.close {
                close_others();
            }
        }
        Ok(())
    }
}

/// Open the file of --output. In a directory of the service's own user, a link
/// could lead what the program says to any file of root's.
fn open_output(path: &OsStr) -> io::Result<File> {
    let mut open = OpenOptions::new();
    open.create(true).append(true);
    let first = open
        .clone()
        .custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32)
        .open(path);
    let Err(error) = first else {
        return first;
    };
    match fs::symlink_metadata(path) {
        Ok(link) if link.is_symlink() => match link.uid() {
            uid if uid == 0 || uid == bu_sys::user_ids().1 => open.open(path),
            _ => Err(io::Error::other("a symbolic link of another user")),
        },
        _ => Err(error),
    }
}

pub fn change_root(root: &OsStr) -> Result<(), Failure> {
    enter(root)?;
    process::chroot(c".").map_err(|e| fatal("unable to chroot() to ", root, Some(&e)))
}

fn open_null() -> Result<File, Failure> {
    let open = OpenOptions::new().read(true).write(true).open("/dev/null");
    open.map_err(|e| fatal("unable to open '/dev/null'", OsStr::new(""), Some(&e)))
}

fn enter(directory: &OsStr) -> Result<(), Failure> {
    std::env::set_current_dir(directory)
        .map_err(|e| fatal("unable to chdir() to ", directory, Some(&e)))
}

impl Start<'_> {
    /// Take the group and the user, with every group that lists the user, and
    /// check that the way back is closed.
    fn change_identity(&self) -> Result<(), Failure> {
        let options = self.options;
        let failed = |what: String| move |e: io::Error| fatal(&what, OsStr::new(""), Some(&e));
        let user = options.run_as.as_ref();
        let gid = options
            .group
            .as_ref()
            .map(|group| group.id)
            .or(user.map(|user| user.gid));
        if let Some(gid) =
            gid.filter(|&gid| (gid, gid) != (bu_sys::real_gid(), bu_sys::effective_gid()))
        {
            process::setresgid(gid, gid, gid)
                .map_err(failed(format!("unable to set gid to {gid}")))?;
        }
        let (Some(user), Some(gid)) = (user, gid) else {
            return Ok(());
        };
        if (user.uid, user.uid) == bu_sys::user_ids() && user.uid != 0 {
            return Ok(());
        }
        let what = format!("unable to set initgroups() with gid {gid}");
        process::setgroups(&self.groups).map_err(failed(what))?;
        let uid = user.uid;
        process::setresuid(uid, uid, uid).map_err(failed(format!("unable to set uid to {uid}")))
    }
}

/// Leave only the standard files open in the program.
fn close_others() {
    let directory = match cfg!(any(target_os = "macos", target_os = "freebsd")) {
        true => "/dev/fd",
        false => "/proc/self/fd",
    };
    let listed = fs::read_dir(directory).map(|entries| {
        let number =
            |entry: io::Result<fs::DirEntry>| entry.ok()?.file_name().to_str()?.parse().ok();
        entries.filter_map(number).collect::<Vec<i32>>()
    });
    // Without a list, try every number that may be in use.
    let numbers = listed
        .ok()
        .filter(|numbers| numbers.iter().any(|&fd| fd > 2));
    for fd in numbers.unwrap_or_else(|| (3..=most_open()).collect()) {
        if fd > 2 {
            let _ = launch::inherit(fd, true);
        }
    }
}

fn most_open() -> i32 {
    const MOST: u64 = 65536;
    let limit = bu_sys::shell::limit(bu_sys::shell::Limit::Files);
    let soft = limit.ok().and_then(|[soft, _]| soft).unwrap_or(MOST);
    soft.min(MOST) as i32
}
