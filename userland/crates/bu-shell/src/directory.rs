//! The working directory, which the shell names by the path the user took.
use crate::{
    ast::Bytes,
    builtins::{letters, write_out},
    shell::{is_current, Flow, Opt, Shell},
    toggles::Toggle,
};
use bu_diag::file_error;
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Write as _},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

fn path(bytes: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(bytes))
}

pub fn physical() -> io::Result<Bytes> {
    Ok(env::current_dir()?.into_os_string().into_vec())
}

/// Say that nothing names the working directory, which can be gone.
pub fn lost(name: &str, error: &io::Error) {
    let reason = file_error(error);
    let text = "error retrieving current directory: getcwd: cannot access parent directories";
    let _ = writeln!(io::stderr(), "{name}: {text}: {reason}");
}

/// A path from another directory.
pub fn absolute(path: &[u8], from: &[u8]) -> Bytes {
    if path.starts_with(b"/") {
        return path.to_vec();
    }
    let slash: &[u8] = if from.ends_with(b"/") { b"" } else { b"/" };
    [from, slash, path].concat()
}

/// Remove dot components from an absolute path, as `cd -L` does. A component
/// before `..` must be a directory.
pub fn canonical(full: &[u8]) -> io::Result<Bytes> {
    let mut parts: Vec<&[u8]> = Vec::new();
    // Two slashes, and no more, can mean something of their own.
    let root = if full.starts_with(b"//") && !full.starts_with(b"///") {
        "//"
    } else {
        "/"
    };
    let spell = |parts: &[&[u8]]| [root.as_bytes(), &parts.join(&b'/')[..]].concat();
    for part in full.split(|&b| b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                if !parts.is_empty() && !fs::metadata(path(&spell(&parts)))?.is_dir() {
                    return Err(io::ErrorKind::NotADirectory.into());
                }
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    Ok(spell(&parts))
}

pub fn cd(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if shell.refuses(&args[0]) {
        return Ok(1);
    }
    let synopsis = if shell.bash {
        "[-L|[-P [-e]] [-@]] [dir]"
    } else {
        "[-L|-P [-e]] [dir]"
    };
    let (letters, operands) = match letters(shell, args, b"LPe", synopsis) {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let last = letters.iter().rfind(|b| b"LP".contains(b));
    let follow = last.map_or(shell.option(Opt::Physical), |letter| *letter == b'P');
    let fail = |shell: &Shell, reason: &str| {
        shell.error_about(&args[0], reason);
        Ok(1)
    };
    if operands.len() > 1 {
        return fail(shell, "too many arguments");
    }
    let mut announce = false;
    let target = match operands.first() {
        None => match shell.value(b"HOME") {
            Some(home) if home.is_empty() => return Ok(0),
            Some(home) => home,
            None => return fail(shell, "HOME not set"),
        },
        Some(word) if word == b"-" => match shell.value(b"OLDPWD") {
            Some(old) => {
                announce = true;
                old
            }
            None => return fail(shell, "OLDPWD not set"),
        },
        Some(word) => word.clone(),
    };
    let first = target.split(|&b| b == b'/').next().unwrap_or_default();
    let mut tries = Vec::new();
    // An empty name is the working directory in bash.
    let here = shell.bash && target.is_empty();
    if here || !matches!(first, b"" | b"." | b"..") {
        let list = shell.value(b"CDPATH");
        let list = list.filter(|_| !shell.option(Opt::Privileged));
        let list = list.unwrap_or_default();
        for entry in list.split(|&b| b == b':').filter(|_| !list.is_empty()) {
            if entry.is_empty() {
                let own: &[u8] = if here { b"." } else { &target };
                tries.push((own.to_vec(), false));
            } else {
                let slash: &[u8] = if entry.ends_with(b"/") { b"" } else { b"/" };
                tries.push(([entry, slash, &target].concat(), true));
            }
        }
    }
    let found = tries.into_iter().find(|(full, _)| path(full).is_dir());
    let (directory, named) = found.unwrap_or_else(|| {
        let own = if here && !follow {
            b".".to_vec()
        } else {
            target.clone()
        };
        (own, false)
    });
    let old = shell.value(b"PWD");
    // A script can unset PWD. OLDPWD still names the directory it was in.
    let before = old.is_none().then(|| physical().ok()).flatten();
    // The value can name another place, which a script gave it.
    let from = logical(shell).ok().or_else(|| old.clone());
    if shell.bash && shell.place.is_none() {
        if let Err(error) = physical() {
            lost("chdir", &error);
        }
    }
    // Only bash has a second way to a directory, and not in its posix mode.
    let strict = !shell.bash || shell.option(Opt::Posix);
    let bash = shell.bash;
    let change = |directory: &[u8]| {
        if strict && !(bash && follow) {
            return change(directory, from.as_deref(), follow).map(Ok);
        }
        go(directory, from.as_deref(), follow)
    };
    let mut moved = change(&directory);
    let mut told = None;
    if moved.is_err() && shell.toggles.is(Toggle::CdableVars) {
        // The operand can be a variable with the name of the directory.
        if let Some(value) = shell.value(&target).filter(|value| !value.is_empty()) {
            let other = change(&value);
            if other.is_ok() {
                told = Some(value);
            }
            moved = other.or(moved);
        }
    }
    let mut corrected = None;
    if moved.is_err() && args[0] == b"cd" && shell.is_typed() && shell.toggles.is(Toggle::CdSpell) {
        corrected = shell.corrected_path(&target);
        if let Some(near) = &corrected {
            moved = change(near).or(moved);
        }
    }
    let mut unknown = false;
    let new = match moved {
        Ok(Ok(new)) => new,
        Ok(Err(error)) => {
            lost("cd", &error);
            unknown = true;
            from.map_or(directory.clone(), |from| absolute(&directory, &from))
        }
        Err(error) => {
            let subject = [&args[0][..], b": ", &shell.readable(&target)].concat();
            shell.error_about(&subject, &file_error(&error));
            return Ok(1);
        }
    };
    shell.place = Some(new.clone());
    let told = told.or(corrected);
    let text = [told.as_ref().unwrap_or(&new), &b"\n"[..]].concat();
    let old = old.or(before);
    let kept = match old {
        Some(old) => export(shell, b"OLDPWD", old)?,
        None => true,
    };
    let set = export(shell, b"PWD", new)? && kept;
    let mut shown = 0;
    if announce || named || told.is_some() {
        shown = write_out(shell, b"cd", &text)?;
    }
    let failed = !set || unknown && letters.contains(&b'e') && follow;
    Ok(shown.max(failed.into()))
}

/// Change directory as bash does, and return the new value of `PWD` if
/// something names it.
fn go(directory: &[u8], from: Option<&[u8]>, follow: bool) -> io::Result<io::Result<Bytes>> {
    if follow && !directory.is_empty() {
        env::set_current_dir(path(directory))?;
        return Ok(physical());
    }
    match change(directory, from, follow) {
        // The path that led here can be gone, where the directory is not.
        Err(error) if !directory.is_empty() => {
            env::set_current_dir(path(directory)).map_err(|_| error)?;
            Ok(physical())
        }
        new => new.map(Ok),
    }
}

/// Set a variable of the environment, as `cd` does.
fn export(shell: &mut Shell, name: &[u8], value: Bytes) -> Flow<bool> {
    let set = shell.try_assign(name, value)?;
    if set {
        shell.variable(name).export = true;
    }
    Ok(set)
}

/// Change directory and return the new value of `PWD`.
pub fn change(directory: &[u8], from: Option<&[u8]>, follow: bool) -> io::Result<Bytes> {
    if directory.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    if follow {
        env::set_current_dir(path(directory))?;
        return physical();
    }
    let new = canonical(&match from {
        Some(from) if from.starts_with(b"/") => absolute(directory, from),
        _ if directory.starts_with(b"/") => directory.to_vec(),
        _ => absolute(directory, &physical()?),
    })?;
    // The short form can fit where the full path is too long.
    env::set_current_dir(path(&new)).or_else(|error| {
        if error.kind() == io::ErrorKind::InvalidFilename {
            env::set_current_dir(path(directory))
        } else {
            Err(error)
        }
    })?;
    Ok(new)
}

pub fn logical(shell: &Shell) -> io::Result<Bytes> {
    if !shell.option(Opt::Posix) {
        return shell.place.clone().map_or_else(physical, Ok);
    }
    shell
        .value(b"PWD")
        .filter(|pwd| is_current(pwd))
        .map_or_else(physical, Ok)
}

pub fn pwd(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (letters, _) = match letters(shell, args, b"LP", "[-LP]") {
        Ok(found) => found,
        Err(status) => return Ok(status),
    };
    let last = letters.last();
    let current = if last.map_or(shell.option(Opt::Physical), |letter| *letter == b'P') {
        physical()
    } else {
        logical(shell)
    };
    let directory = match current {
        Ok(directory) => directory,
        Err(error) if shell.bash => {
            lost("pwd", &error);
            shell.place = None;
            return Ok(1);
        }
        Err(error) => {
            shell.error_about(b"pwd", &file_error(&error));
            return Ok(1);
        }
    };
    write_out(shell, b"pwd", &[&directory[..], b"\n"].concat())
}
