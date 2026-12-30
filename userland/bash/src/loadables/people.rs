//! What says who and where the shell is: `id`, `logname`, `tty`, `uname`, and `whoami`. And
//! `setpgid`, which moves a process to another group.
use super::{fail, failed, has, line, options, reason};
use bu_shell::loadable::{loadable, number, usage, Bytes, Flow, Loadable, Shell};
use bu_sys::{
    accounts::{find_user, Table},
    identity::session,
};
use std::{ffi::OsStr, io};

pub const ID: Loadable = loadable(
    "id",
    id,
    "id [user]\n\tid -G [-n] [user]\n\tid -g [-nr] [user]\n\tid -u [-nr] [user]",
    "Print the user and the groups of the shell or of USER.",
    "USER is a name.\n\n\
     Options:\n\
    \x20 -G  Print only the groups\n\
    \x20 -g  Print only the group\n\
    \x20 -n  With one of -G, -g, and -u, print names instead of numbers\n\
    \x20 -r  With -g or -u, print the real one and not the one that counts\n\
    \x20 -u  Print only the user\n\n\
     Exit status:\n\
     0, or not 0 after a wrong option or name, or if something has no name.\n",
);

fn id(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[user]\n\tid -G [-n] [user]\n\tid -g [-nr] [user]\n\tid -u [-nr] [user]";
    let (options, names) = options!(shell, args, b"Ggnru", LINE);
    let [groups, group, name, real, user] = b"Ggnru".map(|letter| has(&options, letter));
    let only = [groups, group, user].into_iter().filter(|&own| own).count();
    if names.len() > 1 || only > 1 || only == 0 && (name || real) {
        return Ok(usage(shell, "id", LINE));
    }
    let (users, own, all) = if let Some(wanted) = names.first() {
        match find_user(wanted) {
            Ok(Some(found)) => {
                let all = found.group_ids();
                ([found.uid; 2], [found.gid; 2], all)
            }
            Ok(None) => return Ok(fail(shell, &[b"id: ", wanted, b": no such user"])),
            Err(error) => {
                let why = format!(": no such user: {}", reason(&error));
                return Ok(fail(shell, &[b"id: ", wanted, why.as_bytes()]));
            }
        }
    } else {
        let (uid, euid) = bu_sys::user_ids();
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
        let all = session::groups();
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
        let all = io::Result::Ok(session::groups());
        let all = match all {
            Ok(all) => all,
            Err(error) => return Ok(failed(shell, &[b"id"], &error)),
        };
        let own = [bu_sys::real_gid(), bu_sys::effective_gid()];
        ([uid, euid], own, all)
    };
    let mut status = 0;
    let mut shown = |number: u32, table: Table| {
        let found = name.then(|| table.name_of(number));
        status |= i32::from(found == Some(None));
        found.flatten().unwrap_or_else(|| number.to_string().into())
    };
    if user {
        let text = shown(users[usize::from(!real)], Table::Users);
        return Ok(line(shell, "id", &text)?.max(status));
    }
    if group {
        let text = shown(own[usize::from(!real)], Table::Groups);
        return Ok(line(shell, "id", &text)?.max(status));
    }
    let mut list: Vec<u32> = Vec::new();
    for group in own.into_iter().chain(all) {
        if !list.contains(&group) {
            list.push(group);
        }
    }
    if groups {
        let list: Vec<_> = list
            .iter()
            .map(|&group| shown(group, Table::Groups))
            .collect();
        return Ok(line(shell, "id", &list.join(&b' '))?.max(status));
    }
    let mut both = |number: u32, table: Table| {
        let mut text: Bytes = number.to_string().into();
        match table.name_of(number) {
            Some(name) => text.extend([b"(", &name[..], b")"].concat()),
            None => status = 1,
        }
        text
    };
    let mut text = [b"uid=", &both(users[0], Table::Users)[..]].concat();
    text.extend([b" gid=", &both(own[0], Table::Groups)[..]].concat());
    if users[0] != users[1] {
        text.extend([b" euid=", &both(users[1], Table::Users)[..]].concat());
    }
    if own[0] != own[1] {
        text.extend([b" egid=", &both(own[1], Table::Groups)[..]].concat());
    }
    let list: Vec<_> = list
        .iter()
        .map(|&group| both(group, Table::Groups))
        .collect();
    text.extend([b" groups=", &list.join(&b',')[..]].concat());
    Ok(line(shell, "id", &text)?.max(status))
}

pub const WHOAMI: Loadable = loadable(
    "whoami",
    whoami,
    "whoami",
    "Print the name of the user that the shell acts for.",
    "Exit status:\n0, or not 0 after an operand or an option.\n",
);

fn whoami(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (_, words) = options!(shell, args, b"", "");
    if !words.is_empty() {
        return Ok(usage(shell, "whoami", ""));
    }
    let name = Table::Users.name_of(bu_sys::user_ids().1);
    line(
        shell,
        "whoami",
        name.as_deref().unwrap_or(b"I have no name!"),
    )
}

pub const LOGNAME: Loadable = loadable(
    "logname",
    logname,
    "logname",
    "Print the name of the user that logged in at the terminal.",
    "Exit status:\n0, or not 0 without a terminal or after an option.\n",
);

fn logname(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    // That something is no terminal.
    const ENOTTY: i32 = 25;
    options!(shell, args, b"", "");
    let Some(name) = ::id::login().and_then(|user| Table::Users.name_of(user)) else {
        let error = io::Error::from_raw_os_error(ENOTTY);
        return Ok(failed(shell, &[b"logname: cannot find username"], &error));
    };
    line(shell, "logname", &name)
}

pub const TTY: Loadable = loadable(
    "tty",
    tty,
    "tty [-s]",
    "Print the name of the terminal of standard input.",
    "Options:\n\
    \x20 -s  Print nothing\n\n\
     Exit status:\n\
     0, 1 if standard input is no terminal, or 2 after a wrong option.\n",
);

fn tty(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (options, _) = options!(shell, args, b"s", "[-s]");
    let name = session::terminal_name(0).filter(|_| bu_sys::isatty_fd(0));
    let status = i32::from(name.is_none());
    if !options.is_empty() {
        return Ok(status);
    }
    let text = match &name {
        Some(name) => [b"/dev/", OsStr::new(name).as_encoded_bytes()].concat(),
        None => b"not a tty".to_vec(),
    };
    Ok(line(shell, "tty", &text)?.max(status))
}

pub const UNAME: Loadable = loadable(
    "uname",
    uname,
    "uname [-amnrsv]",
    "Print what the system is.",
    "Options:\n\
    \x20 -a  Print all of these\n\
    \x20 -m  Print the kind of the machine\n\
    \x20 -n  Print its name in the network\n\
    \x20 -r  Print the release of the kernel\n\
    \x20 -s  Print the name of the kernel, as without an option\n\
    \x20 -v  Print the version of the kernel\n\n\
     Exit status:\n\
     0, or not 0 after an operand or a wrong option.\n",
);

fn uname(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (options, words) = options!(shell, args, b"amnrsvp", "[-amnrsv]");
    if !words.is_empty() {
        return Ok(usage(shell, "uname", "[-amnrsv]"));
    }
    let fields = match bu_sys::system_fields() {
        Ok(fields) => fields,
        Err(error) => return Ok(failed(shell, &[b"uname"], &error)),
    };
    let mut text = Vec::new();
    for (letter, field) in b"snrvm".iter().zip(&fields) {
        let wanted = has(&options, b'a')
            || has(&options, *letter)
            || *letter == b'm' && has(&options, b'p')
            || *letter == b's' && options.is_empty();
        if wanted {
            if !text.is_empty() {
                text.push(b' ');
            }
            text.extend_from_slice(field.as_encoded_bytes());
        }
    }
    line(shell, "uname", &text)
}

pub const SETPGID: Loadable = loadable(
    "setpgid",
    setpgid,
    "setpgid pid pgrpid",
    "Move the process PID into the process group PGRPID.",
    "A PID of 0 is the shell. A PGRPID of 0 is a new group that the process leads.\n\n\
     Exit status:\n\
     0, or not 0 if the system refuses it or a number is wrong.\n",
)
.plain();

fn setpgid(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let [_, words @ ..] = args else { return Ok(0) };
    if words.len() < 2 {
        return Ok(usage(shell, "setpgid", "pid pgrpid"));
    }
    let mut numbers = [0; 2];
    for ((word, kind), own) in words.iter().zip(["pid", "pgrp"]).zip(&mut numbers) {
        let Some(found) = number(word) else {
            let why = format!(": {kind} argument must be numeric");
            return Ok(fail(shell, &[b"setpgid: ", word, why.as_bytes()]));
        };
        if found < 0 {
            let why = format!(": negative {kind}  values not allowed");
            return Ok(fail(shell, &[b"setpgid: ", word, why.as_bytes()]));
        }
        // No process has a larger number.
        *own = i32::try_from(found).unwrap_or(i32::MAX);
    }
    match bu_sys::shell::set_group(numbers[0], numbers[1]) {
        Ok(()) => Ok(0),
        Err(error) => Ok(failed(shell, &[b"setpgid: setpgid failed"], &error)),
    }
}
