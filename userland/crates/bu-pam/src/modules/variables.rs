//! pam_env.conf(5) and /etc/environment: the variables of a session.
use super::*;
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

/// The most that a value can have.
const LONGEST: usize = 100_000;

/// The value of an option, whose quotes come off, and what follows it. Nothing if it is wrong.
fn value(text: &[u8]) -> Option<(Option<Vec<u8>>, &[u8])> {
    if let Some(rest) = text.strip_prefix(b"\"") {
        let end = rest.iter().position(|&b| b == b'"')?;
        let after = &rest[end + 1..];
        return after.first().is_none_or(u8::is_ascii_whitespace).then(|| (Some(rest[..end].to_vec()), after));
    }
    let end = text.iter().position(u8::is_ascii_whitespace).unwrap_or(text.len());
    // Nothing behind the sign is no value at all.
    Some(((end > 0).then(|| text[..end].to_vec()), &text[end..]))
}

/// A line of the first file: the name, and the values of DEFAULT and OVERRIDE.
type Line = (Vec<u8>, [Option<Vec<u8>>; 2]);
fn parsed(line: &[u8]) -> Option<Line> {
    let end = line.iter().position(u8::is_ascii_whitespace).unwrap_or(line.len());
    let (name, mut rest) = line.split_at(end);
    let mut values = [None, None];
    loop {
        rest = rest.trim_ascii_start();
        if rest.is_empty() {
            return Some((name.to_vec(), values));
        }
        let (at, text) = match (rest.strip_prefix(b"DEFAULT="), rest.strip_prefix(b"OVERRIDE=")) {
            (Some(text), _) => (0, text),
            (_, Some(text)) => (1, text),
            _ => return None,
        };
        (values[at], rest) = value(text)?;
    }
}

/// Put in what `${NAME}` and `@{ITEM}` stand for. Nothing if one does not end. `users` becomes true
/// with a variable in which this user has a part.
fn expanded(call: &Call, user: Option<&User>, text: &[u8], users: &mut bool) -> Option<Vec<u8>> {
    let owner = user.map(|user| user.uid);
    let mut out = Vec::new();
    let mut rest = text;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        match (byte, after.first()) {
            (b'\\', Some(&next)) => {
                out.push(next);
                rest = &after[1..];
            }
            (b'$' | b'@', Some(b'{')) => {
                let end = after.iter().position(|&b| b == b'}')?;
                let name = &after[1..end];
                rest = &after[end + 1..];
                let found = if byte == b'$' {
                    *users |= call.pam.is_users(owner, name);
                    call.pam.variable(owner, name).map(<[u8]>::to_vec)
                } else {
                    match name {
                        b"PAM_USER" => call.item(Item::User).map(<[u8]>::to_vec),
                        b"PAM_USER_PROMPT" => call.item(Item::UserPrompt).map(<[u8]>::to_vec),
                        b"PAM_TTY" => call.item(Item::Terminal).map(<[u8]>::to_vec),
                        b"PAM_RUSER" => call.item(Item::RemoteUser).map(<[u8]>::to_vec),
                        b"PAM_RHOST" => call.item(Item::RemoteHost).map(<[u8]>::to_vec),
                        b"HOME" => user.map(|user| user.home.clone()),
                        b"SHELL" => user.map(|user| user.shell.clone()),
                        _ => {
                            call.log(ERROR, &format!("there is no item {}", name.escape_ascii()));
                            None
                        }
                    }
                };
                out.extend(found.unwrap_or_default());
            }
            _ => out.push(byte),
        }
        if out.len() > LONGEST {
            return None;
        }
    }
    Some(out)
}

/// Lines without comments, where a backslash at the end joins one with the next.
fn lines(text: &[u8]) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    let mut whole = Vec::new();
    for line in text.split(|&b| b == b'\n') {
        // A zero byte ends a line for the original too.
        let line = line.split(|&b| b == 0).next().unwrap_or_default();
        let comment = line.iter().position(|&b| b == b'#');
        let line = &line[..comment.unwrap_or(line.len())];
        let joined = line.strip_suffix(b"\\").filter(|_| comment.is_none());
        whole.extend_from_slice(joined.unwrap_or(line));
        if joined.is_none() {
            found.push(std::mem::take(&mut whole));
        }
    }
    found.push(whole);
    found
}

/// Set what a file in the form of pam_env.conf(5) says, which can be the user's own. The error is a
/// value that does not end.
fn configured(call: &mut Call, user: Option<&User>, file: &str, text: &[u8], is_own: bool) -> Result<(), Code> {
    let owner = user.map(|user| user.uid);
    for line in lines(text) {
        let line = line.trim_ascii();
        if line.is_empty() {
            continue;
        }
        let Some((name, values)) = parsed(line) else {
            let name = line.split(u8::is_ascii_whitespace).next().unwrap_or_default();
            call.log(ERROR, &format!("{file}: the line of {} is wrong", name.escape_ascii()));
            continue;
        };
        let mut users = is_own;
        let [default, over] = values.map(|value| value.map(|value| expanded(call, user, &value, &mut users).ok_or(value)));
        let failed = [&default, &over].into_iter().flatten().any(Result::is_err);
        if failed {
            call.log(ERROR, &format!("{file}: a value of {} is wrong", name.escape_ascii()));
            return Err(Code::Abort);
        }
        let filled = |value: Option<Result<Vec<u8>, _>>| value.and_then(|value: Result<_, Vec<u8>>| value.ok());
        let (default, over) = (filled(default), filled(over));
        let value = over.filter(|value| !value.is_empty()).or(default);
        if value.is_none() && call.pam.variable(owner, &name).is_none() && !name.contains(&b'=') {
            call.log(ERROR, &format!("{file}: there is no variable {} to take away", name.escape_ascii()));
            return Err(Code::Abort);
        }
        store(call, &name, value.as_deref(), owner.filter(|_| users));
    }
    Ok(())
}
/// The value goes on behind a sign in the name. `owner` is the user who has a part in it.
fn store(call: &mut Call, name: &[u8], value: Option<&[u8]>, owner: Option<u32>) {
    let mut set = |name: &[u8], value: Option<&[u8]>| match owner {
        Some(user) => call.pam.set_users_variable(user, name, value),
        None => call.pam.set_variable(name, value),
    };
    match (name.iter().position(|&b| b == b'='), value) {
        (Some(at), Some(value)) if at > 0 => {
            let more = [&name[at + 1..], b"=", value].concat();
            set(&name[..at], Some(&more));
        }
        (Some(at), None) if at > 0 => set(&name[..at], Some(&name[at + 1..])),
        (Some(_), _) => {}
        (None, value) => set(name, value),
    }
}

/// Set what a file of plain `NAME=value` lines says.
fn environment(call: &mut Call, text: &[u8]) {
    for line in lines(text) {
        let line = line.trim_ascii_start();
        let line = line.strip_prefix(b"export ").unwrap_or(line);
        let at = line.iter().position(|&b| b == b'=');
        let name = &line[..at.unwrap_or(line.len())];
        if name.is_empty() || !name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_') {
            continue;
        }
        let value = at.map(|at| {
            let value = &line[at + 1..];
            match value.first() {
                Some(b'"' | b'\'') => {
                    let value = &value[1..];
                    value.strip_suffix(b"\"").or(value.strip_suffix(b"'")).unwrap_or(value)
                }
                _ => value,
            }
        });
        if value.is_some_and(|value| value.len() > LONGEST) {
            continue;
        }
        call.pam.set_variable(name, value);
    }
}

/// The user's own file, which can be a link to one that only root may read.
fn own_text(user: &User, name: &str) -> io::Result<Option<Vec<u8>>> {
    as_user(user, || rules::bytes(&Path::new(OsStr::from_bytes(&user.home)).join(name)))
}
pub fn set(call: &mut Call) -> Code {
    if call.phase == Phase::Delete {
        return Code::Success;
    }
    for arg in call.args {
        let known = [&b"conffile="[..], b"envfile=", b"readenv=", b"user_envfile=", b"user_readenv="];
        if arg != b"debug" && !known.iter().any(|start| arg.starts_with(start)) {
            call.log(ERROR, &format!("unknown option: {}", arg.escape_ascii()));
        }
    }
    let name = |start: &str, usual: &str| {
        call.value(start).map_or(usual.to_owned(), |file| String::from_utf8_lossy(file).into_owned())
    };
    let (first, second) = (name("conffile=", "/etc/security/pam_env.conf"), name("envfile=", "/etc/environment"));
    let own = name("user_envfile=", ".pam_environment");
    let who = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let user = database::user(&who);
    let mut found = false;
    match text(&first) {
        Ok(None) => {}
        Ok(Some(text)) => {
            found = true;
            if let Err(code) = configured(call, user.as_ref(), &first, &text, false) {
                return code;
            }
        }
        Err(error) => call.log(ERROR, &why(&first, &error)),
    }
    if call.value("readenv=").is_none() || call.number("readenv=").is_some_and(|on| on != 0) {
        match text(&second) {
            Ok(None) => {}
            Ok(Some(text)) => {
                found = true;
                environment(call, &text);
            }
            Err(error) => call.log(ERROR, &why(&second, &error)),
        }
    }
    if let Some(user) = user.as_ref().filter(|_| call.number("user_readenv=").is_some_and(|on| on != 0)) {
        match own_text(user, &own) {
            Ok(None) => {}
            Ok(Some(text)) => {
                found = true;
                if let Err(code) = configured(call, Some(user), &own, &text, true) {
                    return code;
                }
            }
            Err(error) => call.log(ERROR, &why(&own, &error)),
        }
    }
    if found { Code::Success } else { Code::Ignore }
}
