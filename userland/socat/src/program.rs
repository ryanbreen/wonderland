//! EXEC, SYSTEM, and SHELL: a program at one end of the transfer.
use super::{
    address::{change_directory, Address, Kind, Use},
    channel::{End, Reader, Shut, Way, Writer},
    hold_signals, lex,
    log::*,
    options::Options,
    terminal, Context,
};
use bu_accounts::parse::{Group, Passwd};
use bu_sys::{
    shell::{self, Fork},
    signal::{sigaction, Sigaction, Signal, SignalSet, SIGCHLD},
};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            net::UnixStream,
            process::ExitStatusExt,
        },
    },
    process::ExitStatus,
};

/// The programs that socat started and that have not ended. All of them get a
/// TERM signal when socat ends, as with the original.
#[derive(Default)]
pub(super) struct Programs {
    /// Each with whether it had a signal already.
    running: Vec<(i32, bool)>,
    /// Whether one of those that ended had a status other than 0.
    pub failed: bool,
}
impl Programs {
    pub fn forget(&mut self) {
        self.running.clear();
    }
    /// Whether the program has ended.
    pub fn ended(&mut self, log: &mut Log, id: i32) -> bool {
        match shell::wait(id, false, false) {
            Ok(None) => return false,
            Ok(Some((_, status))) => self.failed |= !report(log, id, status),
            // It belongs to another process.
            Err(_) => {}
        }
        self.running.retain(|&(other, _)| other != id);
        true
    }
    pub fn stop(&mut self, id: i32) {
        for (_, stopped) in self.running.iter_mut().filter(|(other, _)| *other == id) {
            let _ = bu_sys::signal::kill(id, bu_sys::signal::SIGTERM);
            *stopped = true;
        }
    }
    /// Whether every program has ended, or was told to.
    pub fn settled(&mut self, log: &mut Log) -> bool {
        for (id, _) in self.running.clone() {
            self.ended(log, id);
        }
        self.running.iter().all(|&(_, stopped)| stopped)
    }
    pub fn stop_all(&mut self, log: &mut Log) {
        self.settled(log);
        for (id, _) in self.running.clone() {
            self.stop(id);
        }
        self.forget();
    }
}
/// Log how a program ended. False when it failed.
fn report(log: &mut Log, id: i32, status: ExitStatus) -> bool {
    if let Some(code) = status.code().filter(|&code| code != 0) {
        log.say(
            Warning,
            format!("waitpid(): child {id} exited with status {code}"),
        );
        return false;
    }
    if let Some(signal) = status.signal() {
        log.say(
            Info,
            format!("waitpid(): child {id} exited on signal {signal}"),
        );
    }
    true
}

/// The record of a user by name or number.
struct User {
    name: String,
    uid: u32,
    gid: u32,
    home: OsString,
    shell: OsString,
    groups: Vec<u32>,
}
fn table(file: &str) -> Vec<u8> {
    bu_inet::config(file).unwrap_or_default()
}
fn id_number(text: &[u8]) -> Option<u32> {
    std::str::from_utf8(text).ok()?.parse().ok()
}
fn user(name: &[u8]) -> Result<User> {
    let (accounts, groups) = (table("/etc/passwd"), table("/etc/group"));
    let entry = accounts
        .split(|&b| b == b'\n')
        .filter_map(Passwd::parse)
        .find(|p| p.fields[0] == name || Some(p.uid) == id_number(name))
        .ok_or_else(|| fail(format!("unknown user \"{}\"", show(name))))?;
    let member = |g: &Group| {
        g.fields[3]
            .split(|&b| b == b',')
            .any(|m| m == entry.fields[0])
    };
    let mut list = vec![entry.gid];
    list.extend(
        groups
            .split(|&b| b == b'\n')
            .filter_map(Group::parse)
            .filter(|g| g.gid != entry.gid && member(g))
            .map(|g| g.gid),
    );
    let text = |n: usize| OsStr::from_bytes(entry.fields[n]).to_owned();
    Ok(User {
        name: show(entry.fields[0]).into_owned(),
        uid: entry.uid,
        gid: entry.gid,
        home: text(5),
        shell: text(6),
        groups: list,
    })
}
pub(super) fn user_id(name: &[u8]) -> Result<u32> {
    match id_number(name) {
        Some(id) => Ok(id),
        None => user(name).map(|u| u.uid),
    }
}
pub(super) fn group_id(name: &[u8]) -> Result<u32> {
    if let Some(id) = id_number(name) {
        return Ok(id);
    }
    table("/etc/group")
        .split(|&b| b == b'\n')
        .filter_map(Group::parse)
        .find(|g| g.fields[0] == name)
        .map(|g| g.gid)
        .ok_or_else(|| fail(format!("unknown group \"{}\"", show(name))))
}

/// Become the user, the groups, and the root directory that the options name.
/// Every step has to work: a program never runs with more rights than asked.
/// Returns the variables that describe the user.
pub(super) fn take_identity(o: &Options) -> Result<Vec<(OsString, OsString)>> {
    let become_user = o.text("su").map(user).transpose()?;
    let uid = o.text("setuid").map(user_id).transpose()?;
    let gid = o.text("setgid").map(group_id).transpose()?;
    if let Some(root) = o.text("chroot") {
        let name =
            std::ffi::CString::new(root).map_err(|_| fail("chroot: the name has a zero byte"))?;
        bu_sys::process::chroot(&name)
            .and_then(|()| std::env::set_current_dir("/"))
            .map_err(|e| {
                fail(format!(
                    "chroot(\"{}\"): {}",
                    show(root),
                    bu_inet::reason(&e)
                ))
            })?;
    }
    if let Some(gid) = gid {
        bu_sys::process::setgid(gid)
            .map_err(|e| fail(format!("setgid({gid}): {}", bu_inet::reason(&e))))?;
    }
    let mut variables = Vec::new();
    if let Some(user) = become_user {
        bu_sys::accounts::session::take_identity(&user.name, user.uid, user.gid, &user.groups)
            .map_err(fail)?;
        for (name, value) in [
            ("USER", OsString::from(&user.name)),
            ("LOGNAME", OsString::from(&user.name)),
            ("HOME", user.home),
            ("SHELL", user.shell),
        ] {
            variables.push((name.into(), value));
        }
    } else if let Some(uid) = uid {
        bu_sys::process::setuid(uid)
            .map_err(|e| fail(format!("setuid({uid}): {}", bu_inet::reason(&e))))?;
    }
    Ok(variables)
}

/// Start the program of ADDRESS in this process. Returns only if it cannot,
/// with the message and the status.
fn run(ctx: &mut Context, a: &Address, variables: Vec<(OsString, OsString)>) -> Failure {
    let o = &a.options;
    let mut environment: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let mut set = |name: OsString, value: OsString| {
        environment.retain(|(n, _)| *n != name);
        environment.push((name, value));
    };
    for (name, value) in ctx.variables() {
        set(name, value);
    }
    for (name, value) in variables {
        set(name, value);
    }
    if let Some(value) = o.text("path") {
        set("PATH".into(), OsStr::from_bytes(value).to_owned());
    }
    let command = &a.words[0];
    if a.kind == Kind::Exec {
        let words = lex::arguments(command);
        let Some(program) = words.first() else {
            return fail("EXEC: no command");
        };
        // A login shell knows itself by the dash before its name.
        let base = program.rsplit(|&b| b == b'/').next().unwrap_or(program);
        let name = if o.on("login") {
            [b"-", base].concat()
        } else {
            program.clone()
        };
        let mut list: Vec<&OsStr> = vec![OsStr::from_bytes(&name)];
        list.extend(words[1..].iter().map(|w| OsStr::from_bytes(w)));
        ctx.log
            .say(Notice, [b"execvp'ing \"", &program[..], b"\""].concat());
        bu_sys::restore_sigpipe();
        let places = if program.contains(&b'/') {
            vec![program.clone()]
        } else {
            environment
                .iter()
                .find(|(name, _)| name == "PATH")
                .map_or(&b"/bin:/usr/bin"[..], |(_, path)| path.as_bytes())
                .split(|&b| b == b':')
                .map(|dir| match dir {
                    b"" => [b"./", &program[..]].concat(),
                    dir => [dir, b"/", program].concat(),
                })
                .collect()
        };
        let error = shell::Environment::new(&environment).exec_first(&places, &list);
        let quoted: Vec<String> = words.iter().map(|w| format!("\"{}\"", show(w))).collect();
        return fail(format!(
            "execvp(\"{}\", {}): {}",
            show(program),
            quoted.join(", "),
            bu_inet::reason(&error)
        ));
    }
    let shell_program = if a.kind == Kind::Shell {
        let named = match o.text("shell") {
            Some(name) => Some(name.to_vec()),
            None => std::env::var_os("SHELL").map(OsStringExt::into_vec),
        };
        let Some(named) = named else {
            return fail("SHELL variable undefined");
        };
        set("SHELL".into(), OsString::from_vec(named.clone()));
        named
    } else {
        b"/bin/sh".to_vec()
    };
    let base = shell_program
        .rsplit(|&b| b == b'/')
        .next()
        .unwrap_or_default();
    bu_sys::restore_sigpipe();
    let error = shell::Environment::new(&environment).exec_first(
        std::slice::from_ref(&shell_program),
        &[
            OsStr::from_bytes(base),
            OsStr::new("-c"),
            OsStr::from_bytes(command),
        ],
    );
    fail(format!(
        "execvp(\"{}\"): {}",
        show(&shell_program),
        bu_inet::reason(&error)
    ))
}

/// Run the command of SYSTEM and pass its status on, as system(3) does for
/// the original, which also reports a failure.
fn shell_command(ctx: &mut Context, a: &Address, variables: Vec<(OsString, OsString)>) -> Failure {
    let mut child = SignalSet::default();
    child.insert(Signal::CHLD);
    let forked = ctx.guard().and_then(|()| {
        let mask = hold_signals()?;
        match shell::fork() {
            Ok(Fork::Child) => {
                ctx.release(mask)?;
                let mut failure = run(ctx, a, variables);
                failure.status = 127;
                Err(failure)
            }
            Ok(Fork::Parent(id)) => {
                child.block()?;
                sigaction(SIGCHLD, Some(&Sigaction::counted()), None)?;
                Ok((id, mask))
            }
            Err(e) => {
                mask.restore()?;
                Err(fail(format!("fork(): {}", bu_inet::reason(&e))))
            }
        }
    });
    let (id, mask) = match forked {
        Ok(forked) => forked,
        Err(failure) => return failure,
    };
    // The signals stay held back except in the wait, so that none is missed
    // between a look and the wait.
    loop {
        if let Err(stopped) = ctx.check() {
            return stopped;
        }
        match shell::wait(id, false, false) {
            Ok(None) => drop(mask.suspend_without(child)),
            Ok(Some((_, status))) => {
                if !status.success() {
                    ctx.log.say(
                        Warning,
                        format!(
                            "system(\"{}\") returned with status {}",
                            show(&a.words[0]),
                            status.into_raw()
                        ),
                    );
                }
                return Failure {
                    text: Vec::new(),
                    status: status.code().unwrap_or(0) as u8,
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            _ => return fail("the shell command cannot be waited for"),
        }
    }
}

/// A copy of a descriptor with a number that is not one of TAKEN.
fn copy_beside(fd: BorrowedFd<'_>, taken: [i32; 2]) -> Result<OwnedFd> {
    let mut held = Vec::new();
    loop {
        let copy = shell::duplicate_owned(fd)?;
        if !taken.contains(&copy.as_raw_fd()) {
            return Ok(copy);
        }
        held.push(copy);
    }
}

/// What the new process does before it is the program. STDIO are its
/// descriptors for input and output, where it does not keep socat's. The
/// signals are held back, and MASK is how it was before.
fn become_program(
    ctx: &mut Context,
    a: &Address,
    stdio: [Option<OwnedFd>; 2],
    terminal: bool,
    mask: SignalSet,
) -> Failure {
    let o = &a.options;
    let prepared = (|| -> Result<Vec<(OsString, OsString)>> {
        ctx.release(mask)?;
        let target = |name: &str, usual: i32| {
            o.number(name)
                .map_or(Some(usual), |n| i32::try_from(n).ok())
                .ok_or_else(|| fail(format!("{name}: no such descriptor")))
        };
        let numbers = [target("fdin", 0)?, target("fdout", 1)?];
        // Nothing that is in use here may have one of these numbers, for what
        // takes the number would close it, and the other way round.
        let mut copies = [None, None];
        for (copy, fd) in copies.iter_mut().zip(&stdio) {
            if let Some(fd) = fd {
                *copy = Some(copy_beside(fd.as_fd(), numbers)?);
            }
        }
        drop(stdio);
        if let Target::File(file) = &mut ctx.log.target {
            *file = copy_beside(file.as_fd(), numbers)?.into();
        }
        for (copy, number) in copies.iter().zip(numbers) {
            if let Some(copy) = copy {
                shell::replace(copy.as_raw_fd(), number)?;
            }
        }
        if o.on("stderr") {
            shell::replace(numbers[1], 2)?;
        }
        if o.on("setsid") {
            bu_sys::process::setsid()?;
        }
        if o.on("ctty") {
            let fd = copies[0].as_ref().or(copies[1].as_ref());
            if let Some(fd) = fd.filter(|_| terminal) {
                bu_sys::accounts::session::set_controlling_terminal(fd.as_fd())
                    .map_err(|e| fail(format!("ioctl(TIOCSCTTY): {}", bu_inet::reason(&e))))?;
            }
        }
        if let Some(group) = o.number("setpgid") {
            // The original also writes 1 for a group of the program's own.
            let group = if group == 1 { 0 } else { group as i32 };
            shell::set_group(0, group)?;
        }
        if let Some(mask) = o.number("umask") {
            bu_sys::replace_umask(mask as u32);
        }
        take_identity(o)
    })();
    let variables = match prepared {
        Ok(variables) => variables,
        Err(failure) => return failure,
    };
    if a.kind == Kind::System {
        shell_command(ctx, a, variables)
    } else {
        run(ctx, a, variables)
    }
}

/// Let the program take the place of socat, with the descriptors of END.
pub(super) fn replace_socat(ctx: &mut Context, a: &Address, end: End) -> Failure {
    let copy = |way: &Way| way.fd().try_clone_to_owned();
    let input = end.reader.as_ref().map(|r| copy(&r.way)).transpose();
    let output = end
        .writer
        .as_ref()
        .and_then(|w| w.way.as_ref())
        .map(copy)
        .transpose();
    match (input, output) {
        (Ok(input), Ok(output)) => {
            // Someone has to remove the entries that socat made.
            if ctx.cleanups.is_empty() || a.kind == Kind::System {
                if let Some(dir) = a.options.text("chdir") {
                    if let Err(failure) = change_directory(dir) {
                        return failure;
                    }
                }
                // Those of the other address go on without socat, unless this
                // one could not start.
                let others = std::mem::take(&mut ctx.programs);
                let failure = match hold_signals() {
                    Ok(mask) => become_program(ctx, a, [input, output], false, mask),
                    Err(e) => e.into(),
                };
                if !failure.text.is_empty() {
                    ctx.programs = others;
                }
                failure
            } else {
                fail("option nofork cannot be used with an address that has to clean up")
            }
        }
        (Err(e), _) | (_, Err(e)) => e.into(),
    }
}

pub(super) fn open(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    if a.kind == Kind::Exec && lex::arguments(&a.words[0]).is_empty() {
        return Err(fail("EXEC: no command"));
    }
    if a.kind == Kind::Shell && o.text("shell").is_none() && std::env::var_os("SHELL").is_none() {
        return Err(fail("SHELL variable undefined"));
    }
    let mut end = End::default();
    let with_terminal = o.on("pty");
    // The program's own ends, for what socat writes and reads.
    let (theirs, medium): ([Option<OwnedFd>; 2], &str) = if with_terminal {
        let (master, slave) = bu_sys::process::terminal_pair()?;
        terminal::modes(slave.as_fd(), o)?;
        if way.reading {
            end.reader = Some(Reader::new(Way::Stream(master.try_clone()?)));
        }
        if way.writing {
            end.writer = Some(Writer::new(Way::Stream(master), Shut::Nothing));
        }
        let half = |used: bool, slave: &File| -> Result<Option<OwnedFd>> {
            Ok(if used {
                Some(slave.try_clone()?.into())
            } else {
                None
            })
        };
        (
            [half(way.writing, &slave)?, half(way.reading, &slave)?],
            "pty",
        )
    } else if o.on("pipes") {
        let mut theirs = [None, None];
        if way.writing {
            let (reader, writer) = std::io::pipe()?;
            theirs[0] = Some(reader.into());
            let writer = File::from(OwnedFd::from(writer));
            end.writer = Some(Writer::new(Way::Stream(writer), Shut::Close(None)));
        }
        if way.reading {
            let (reader, writer) = std::io::pipe()?;
            theirs[1] = Some(writer.into());
            let reader = File::from(OwnedFd::from(reader));
            end.reader = Some(Reader::new(Way::Stream(reader)));
        }
        (theirs, "pipes")
    } else {
        let (ours, other) = UnixStream::pair()?;
        let other = OwnedFd::from(other);
        end = End::both(ours.into(), Shut::Down, way)?;
        let half = |used: bool| -> Result<Option<OwnedFd>> {
            Ok(if used { Some(other.try_clone()?) } else { None })
        };
        ([half(way.writing)?, half(way.reading)?], "socket")
    };
    let uses = match (way.reading, way.writing) {
        (true, true) => "reading and writing",
        (true, false) => "reading",
        _ => "writing",
    };
    ctx.log.say(
        Notice,
        format!("forking off child, using {medium} for {uses}"),
    );
    // From here on a signal has to stop the program too.
    ctx.guard()?;
    let mask = hold_signals()?;
    let forked = shell::fork();
    if !matches!(forked, Ok(Fork::Child)) {
        mask.restore()?;
    }
    match forked? {
        Fork::Child => {
            // The parent's ends would keep the program from seeing an end.
            drop(end);
            ctx.in_child();
            Err(become_program(ctx, a, theirs, with_terminal, mask))
        }
        Fork::Parent(id) => {
            ctx.log
                .say(Notice, format!("forked off child process {id}"));
            ctx.programs.running.push((id, false));
            if let Some(writer) = end.writer.as_mut().filter(|_| !way.reading) {
                writer.program = Some(id);
            }
            Ok(end)
        }
    }
}
