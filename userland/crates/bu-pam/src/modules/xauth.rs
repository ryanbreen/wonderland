//! pam_xauth(8): the key of the caller's display for the session of another user. xauth(1) reads
//! it with the rights of the one, and writes it with the rights of the other.
use super::*;
use std::{
    ffi::OsStr,
    io::{Read, Write},
    process::{Command, Stdio},
};

const PROGRAMS: [&str; 3] = ["/usr/X11R6/bin/xauth", "/usr/bin/xauth", "/usr/bin/X11/xauth"];
/// The accounts up to this one are those of the system.
const SYSTEM: u32 = 499;
/// The most that is read of the keys, and of a list of users.
const MOST: u64 = 1 << 16;
/// The file of keys that a session has.
const FILE: &str = "file of xauth";
struct Keys(User, PathBuf);

/// Whether a list in the home of a user has a name, or `without` if there is no list. One that
/// the user cannot read has nobody.
fn lists(call: &Call, owner: &User, list: &str, name: &[u8], without: bool) -> bool {
    let path = home(owner).join(".xauth").join(list);
    let text = as_user(owner, || {
        let file = std::fs::OpenOptions::new().read(true).custom_flags(rules::NONBLOCK).open(&path)?;
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut text = Vec::new();
        file.take(MOST).read_to_end(&mut text).map(|_| text)
    });
    match text {
        Ok(text) => text.split(|c| matches!(c, b'\n' | b'\r')).any(|line| {
            !line.is_empty() && bu_walk::matches(OsStr::from_bytes(line), OsStr::from_bytes(name))
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => without,
        Err(error) => {
            call.log(ERROR, &why(&path.display().to_string(), &error));
            false
        }
    }
}
fn home(user: &User) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(&user.home))
}

/// Run xauth as a user: what it writes, if it is content.
fn run(program: &Path, user: &User, file: &Path, words: &[&OsStr], input: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let mut command = Command::new(program);
    command.arg("-f").arg(file).args(words).env_clear();
    command.env("PATH", "/usr/bin:/bin").env("HOME", home(user)).env("XAUTHORITY", file);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    if bu_sys::user_ids().1 == 0 {
        bu_sys::process::run_as(&mut command, user.uid, user.gid);
    }
    let mut child = command.spawn()?;
    // It need not read them. The keys are fewer than a pipe holds.
    let _ = child.stdin.take().map(|mut to| to.write_all(input));
    let mut output = Vec::new();
    let read = child.stdout.take().map_or(Ok(0), |from| from.take(MOST).read_to_end(&mut output));
    let status = child.wait()?;
    read?;
    Ok(status.success().then_some(output))
}

/// A file name that nobody can guess, in the home of the user.
fn new_file(user: &User) -> io::Result<PathBuf> {
    const SIGNS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut bytes = [0; 12];
    if bu_sys::random_bytes(&mut bytes)? != bytes.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let end: String = bytes.iter().map(|byte| char::from(SIGNS[usize::from(byte % 32)])).collect();
    Ok(home(user).join(format!(".xauth{end}")))
}

pub fn open(call: &mut Call) -> Code {
    let Some(display) = std::env::var_os("DISPLAY") else {
        return Code::Success;
    };
    let target = match call.user().ok().and_then(|name| account(call, &name)) {
        Some(user) => user,
        None => return Code::SessionErr,
    };
    let Some(source) = caller(call) else {
        call.log(ERROR, "nobody knows the user who asks");
        return Code::SessionErr;
    };
    let number = |key| call.number(key).and_then(|value| u32::try_from(value).ok());
    let is_wanted = target.uid == 0 || number("targetuser=") == Some(target.uid) || target.uid > number("systemuser=").unwrap_or(SYSTEM);
    if !is_wanted {
        return Code::SessionErr;
    }
    // Whoever stays the same gives nothing away. Root gives keys only to those on its list.
    let is_shared = source.uid == target.uid
        || lists(call, &source, "export", &target.name, source.uid != 0) && lists(call, &target, "import", &source.name, true);
    if !is_shared {
        return Code::SessionErr;
    }
    let program = match call.value("xauthpath=") {
        Some(path) => PathBuf::from(OsStr::from_bytes(path)),
        None => PROGRAMS.iter().map(PathBuf::from).find(|path| path.exists()).unwrap_or(PROGRAMS[1].into()),
    };
    if !program.is_absolute() {
        call.log(ERROR, "xauthpath= is not a whole path");
        return Code::SessionErr;
    }
    let from = std::env::var_os("XAUTHORITY").map_or_else(|| home(&source).join(".Xauthority"), PathBuf::from);
    let made = (|| {
        let keys = run(&program, &source, &from, &["nlist".as_ref(), &display], b"")?.filter(|keys| !keys.is_empty());
        let Some(keys) = keys.map(Secret) else {
            return Ok(None);
        };
        let file = new_file(&target)?;
        let done = run(&program, &target, &file, &["nmerge".as_ref(), "-".as_ref()], &keys.0)?;
        if done.is_none() || as_user(&target, || std::fs::symlink_metadata(&file)).is_err() {
            return Err(io::Error::other("xauth does not write the keys of the session"));
        }
        io::Result::Ok(Some(file))
    })();
    match made {
        Ok(Some(file)) => {
            // The caller chose the display, and the keys are the target's.
            call.pam.set_users_variable(target.uid, b"DISPLAY", Some(display.as_bytes()));
            call.pam.set_users_variable(target.uid, b"XAUTHORITY", Some(file.as_os_str().as_bytes()));
            call.pam.keep(FILE, Keys(target, file));
            Code::Success
        }
        // There is no key for this display.
        Ok(None) => Code::SessionErr,
        Err(error) => {
            call.log(ERROR, &why(&program.display().to_string(), &error));
            Code::SessionErr
        }
    }
}

/// Take the keys away again.
pub fn close(call: &mut Call) -> Code {
    if let Some(Keys(user, file)) = call.pam.take_kept::<Keys>(FILE) {
        if let Err(error) = as_user(&user, || std::fs::remove_file(&file)) {
            call.log(ERROR, &why(&file.display().to_string(), &error));
        }
    }
    Code::Success
}
