//! `basename`, `dirname`, `pathchk`, and `realpath`.
use super::{fail, failed, has, line, options, path, value};
use bu_shell::loadable::{
    loadable, put_list, usage, whole, write_out, Bytes, Flow, Loadable, Old, Shell,
};
use std::{io, os::unix::ffi::OsStringExt, path::PathBuf};

pub const BASENAME: Loadable = loadable(
    "basename",
    basename,
    "basename string [suffix]",
    "Print the last part of a path.",
    "Slashes at the end do not count. SUFFIX is taken off the end of that part,\n\
     unless nothing would be left.\n\n\
     Exit status:\n\
     0, or not 0 after a wrong option or a failed write.\n",
);

fn basename(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "string [suffix]";
    let (_, words) = options!(shell, args, b"", LINE);
    let [string, suffix @ ..] = words else {
        return Ok(usage(shell, "basename", LINE));
    };
    if suffix.len() > 1 {
        return Ok(usage(shell, "basename", LINE));
    }
    let mut last = last_part(string);
    if let Some(suffix) = suffix.first() {
        if let Some(rest) = last.strip_suffix(&suffix[..]).filter(|own| !own.is_empty()) {
            last = rest;
        }
    }
    line(shell, "basename", last)
}

fn without_slashes(path: &[u8]) -> &[u8] {
    let end = path
        .iter()
        .rposition(|&b| b != b'/')
        .map_or(0, |last| last + 1);
    &path[..end]
}

/// The last part of a path, or `/` if it has none.
pub fn last_part(path: &[u8]) -> &[u8] {
    let path = without_slashes(path);
    if path.is_empty() {
        return b"/";
    }
    let slash = path.iter().rposition(|&b| b == b'/');
    &path[slash.map_or(0, |slash| slash + 1)..]
}

pub const DIRNAME: Loadable = loadable(
    "dirname",
    dirname,
    "dirname string",
    "Print a path without its last part.",
    "A name without a slash gives a dot, for the current folder.\n\n\
     Exit status:\n\
     0, or not 0 after a wrong option or a failed write.\n",
);

fn dirname(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (_, words) = options!(shell, args, b"", "string");
    let [string] = words else {
        return Ok(usage(shell, "dirname", "string"));
    };
    let own = without_slashes(string);
    let text = match own.iter().rposition(|&b| b == b'/') {
        None if own.is_empty() => b"/",
        None => &b"."[..],
        Some(slash) => match without_slashes(&own[..slash]) {
            b"" => b"/",
            folder => folder,
        },
    };
    line(shell, "dirname", text)
}

pub const PATHCHK: Loadable = loadable(
    "pathchk",
    pathchk,
    "pathchk [-p] pathname ...",
    "Tell whether every POSIX system can have a path.",
    "A path has only letters, digits, dots, underscores, and hyphens, no part of it\n\
     has more than 14 bytes, and the whole has at most 256. What is there of it must\n\
     be folders that can be searched. -p changes nothing, because all that is tested\n\
     without it too.\n\n\
     Exit status:\n\
     0 if every path passes, and 1 after a message if not.\n",
);

fn pathchk(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-p] pathname ...";
    let (_, words) = options!(shell, args, b"p", LINE);
    if words.is_empty() {
        return Ok(usage(shell, "pathchk", LINE));
    }
    let mut status = 0;
    for word in words {
        if let Err(message) = check_path(word) {
            status = fail(shell, &[b"pathchk: ", &message]);
        }
    }
    Ok(status)
}

fn check_path(word: &[u8]) -> Result<(), Bytes> {
    let portable = |b: &u8| b.is_ascii_alphanumeric() || b"._-/".contains(b);
    if let Some(bad) = word.iter().position(|b| !portable(b)) {
        let bad = &word[bad..=bad];
        return Err([
            b"path `",
            word,
            b"' contains nonportable character `",
            bad,
            b"'",
        ]
        .concat());
    }
    let too_long = |what: &str, text: &[u8], most: usize| {
        let long = text.len() > most;
        let rest = format!("' has length {}; exceeds limit of {most}", text.len());
        long.then(|| [what.as_bytes(), b" `", text, rest.as_bytes()].concat())
    };
    let mut start = 0;
    let mut exists = true;
    for part in word.split(|&b| b == b'/') {
        let end = start + part.len();
        if let Some(message) = too_long("name", part, 14) {
            return Err(message);
        }
        if exists && end < word.len() && !part.is_empty() {
            let folder = &word[..end];
            match std::fs::metadata(path(folder)) {
                Ok(status) if !status.is_dir() => {
                    return Err([b"`", folder, b"' is not a directory"].concat());
                }
                // Only one that can be searched has a dot.
                Ok(_) if refuses(&[folder, b"/."].concat()) => {
                    return Err([b"directory `", folder, b"' is not searchable"].concat());
                }
                Ok(_) => {}
                Err(_) => exists = false,
            }
        }
        start = end + 1;
    }
    too_long("path", word, 256).map_or(Ok(()), Err)
}

fn refuses(name: &[u8]) -> bool {
    let found = std::fs::metadata(path(name));
    found.is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied)
}

pub const REALPATH: Loadable = loadable(
    "realpath",
    realpath,
    "realpath [-a varname] [-cqsv] pathname [pathname...]",
    "Print whole paths without links, dots, and double slashes.",
    "Options:\n\
    \x20 -a NAME  Also give the paths to the indexed array NAME\n\
    \x20 -c       With -s, tell of a path where nothing is\n\
    \x20 -q       Print no paths\n\
    \x20 -s       Take out dots and double slashes only, and look at no file\n\
    \x20 -v       Print each PATHNAME before its whole path\n\n\
     Exit status:\n\
     0 if each path has one, and 1 if not.\n",
);

fn realpath(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-a varname] [-cqsv] pathname [pathname...]";
    let (options, words) = options!(shell, args, b"a:cqsv", LINE);
    if words.is_empty() {
        return Ok(usage(shell, "realpath", LINE));
    }
    let array = value(&options, b'a');
    if let Some(name) = array {
        let Some(own) = whole(shell, "realpath", name) else {
            return Ok(1);
        };
        if shell.with_variable(&own, |own| own.readonly) == Some(true) {
            return Ok(fail(
                shell,
                &[b"realpath: ", name, b": cannot unset: readonly variable"],
            ));
        }
    }
    let mut status = 0;
    let mut found = Vec::new();
    for word in words {
        let whole = if has(&options, b's') {
            settled(word, has(&options, b'c'))
        } else {
            resolved(word)
        };
        let whole = match whole {
            Ok(whole) => whole,
            Err(error) => {
                status = 1;
                if !has(&options, b'q') {
                    failed(shell, &[b"realpath: ", word, b": cannot resolve"], &error);
                }
                continue;
            }
        };
        if !has(&options, b'q') {
            let mut text = Vec::new();
            if has(&options, b'v') {
                text = [word, &b" -> "[..]].concat();
            }
            text.extend_from_slice(&whole);
            text.push(b'\n');
            if write_out(shell, b"realpath", &text)? != 0 {
                return Ok(1);
            }
        }
        found.push(whole);
    }
    if let Some(name) = array {
        if !put_list(shell, "realpath", name, found, Old::Gone)? {
            status = 1;
        }
    }
    Ok(status)
}

/// The whole path without links.
fn resolved(word: &[u8]) -> io::Result<Bytes> {
    let whole = match std::fs::canonicalize(path(word)) {
        // The system wants a folder before a slash, and the original does not.
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
            let mut whole = match word {
                [b'/', ..] => PathBuf::from("/"),
                _ => std::fs::canonicalize(".")?,
            };
            for part in word.split(|&b| b == b'/') {
                match part {
                    b"" | b"." => {}
                    b".." => drop(whole.pop()),
                    part => whole = std::fs::canonicalize(whole.join(path(part)))?,
                }
            }
            whole
        }
        found => found?,
    };
    let whole = whole.into_os_string().into_vec();
    // POSIX lets two slashes at the start mean something else than one.
    let two = word.starts_with(b"//") && !word.starts_with(b"///") && !whole.starts_with(b"//");
    Ok(if two {
        [&b"/"[..], &whole].concat()
    } else {
        whole
    })
}

/// The whole path without a look at its links.
fn settled(word: &[u8], must_exist: bool) -> io::Result<Bytes> {
    if word.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut whole = Vec::new();
    if word[0] != b'/' {
        whole = std::env::current_dir()?.into_os_string().into_vec();
        whole.push(b'/');
    }
    whole.extend_from_slice(word);
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in whole.split(|&b| b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    let own = [&b"/"[..], &parts.join(&b'/')].concat();
    if must_exist {
        std::fs::symlink_metadata(path(&own))?;
    }
    Ok(own)
}
