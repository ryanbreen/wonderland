//! What a session gets from the system: limits, a umask, an audit ID, a keyring, and a home.
use super::*;
use crate::{engine::NOTICE, limits::Rules};
use bu_accounts::{Database, Made};
use bu_sys::{keyring as keys, process, shell};
use std::{
    ffi::OsStr,
    fs::{self, Permissions},
    os::unix::{
        ffi::OsStrExt,
        fs::{lchown, PermissionsExt},
    },
    path::PathBuf,
};

/// pam_limits(8) and limits.conf(5).
pub fn limits(call: &mut Call) -> Code {
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let database = match Database::read_for_login(Path::new("/")) {
        Ok(database) => database,
        Err(error) => {
            call.log(ERROR, &error.lossy());
            return Code::SessionErr;
        }
    };
    let Some(account) = std::str::from_utf8(&name).ok().and_then(|name| database.account(name)) else {
        call.log(ERROR, &format!("there is no user {}", name.escape_ascii()));
        return Code::UserUnknown;
    };
    let conf = call.value("conf=").map(|file| PathBuf::from(OsStr::from_bytes(file)));
    let rules = match Rules::strict(call.pam.program(), &account, conf.as_deref()) {
        Ok(rules) => rules,
        Err(error) => {
            call.log(ERROR, &error);
            return Code::ServiceErr;
        }
    };
    if rules.admit().is_err() {
        call.talk.tell(true, format!("There were too many logins for '{}'.", account.name).as_bytes());
        return Code::PermDenied;
    }
    // Both have told the log.
    if rules.apply().is_err() {
        return Code::PermDenied;
    }
    Code::Success
}

fn octal(text: &str) -> Option<u32> {
    u32::from_str_radix(text.trim_end(), 8).ok().map(|mask| mask & 0o777)
}

/// pam_umask(8): the comment of the account, the argument, and the files, in this order.
pub fn umask(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    let gecos = String::from_utf8_lossy(&user.gecos).into_owned();
    let mut own = None;
    for (key, value) in gecos.split(',').filter_map(|item| item.split_once('=')) {
        match key.to_ascii_lowercase().as_str() {
            "umask" => own = octal(value).or(own),
            "pri" => {
                let nice = value.trim_end().parse::<i32>().ok();
                let set = nice.map(|nice| process::setpriority(process::Scope::Process, 0, nice));
                if let Some(Err(error)) = set {
                    call.log(ERROR, &why("the priority", &error));
                }
            }
            "ulimit" => {
                // In blocks of 512 bytes, as for ulimit(3).
                let size = value.trim_end().parse::<u64>().ok().and_then(|blocks| blocks.checked_mul(512));
                let set = size.map(|size| shell::set_limit(shell::Limit::FileSize, [Some(size); 2]));
                if let Some(Err(error)) = set {
                    call.log(ERROR, &why("the largest file", &error));
                }
            }
            _ => {}
        }
    }
    if let Some(mask) = own {
        bu_sys::replace_umask(mask);
        return Code::Success;
    }
    let given = call.value("umask=").map(String::from_utf8_lossy).and_then(|mask| octal(&mask));
    let given = given.or_else(|| defined(LOGIN_DEFS, "UMASK").and_then(|mask| octal(&mask)));
    let given = given.or_else(|| defined("/etc/default/login", "UMASK").and_then(|mask| octal(&mask)));
    let before = bu_sys::replace_umask(0o077);
    let mut mask = given.unwrap_or(before);
    let is_private = || database::group_by_id(user.gid).is_some_and(|group| group.name == user.name);
    if !call.has("nousergroups") && user.uid != 0 && is_private() {
        mask = mask & !0o070 | mask >> 3 & 0o070;
    }
    bu_sys::replace_umask(mask);
    Code::Success
}

/// pam_loginuid(8): the ID that goes with all that the session starts.
pub fn loginuid(call: &mut Call) -> Code {
    const FILE: &str = "/proc/self/loginuid";
    let Ok(user) = user(call) else {
        return Code::SessionErr;
    };
    if call.has("require_auditd") {
        call.log(ERROR, "nobody here can ask auditd, so the session does not start");
        return Code::SessionErr;
    }
    let id = user.uid.to_string();
    match fs::read_to_string(FILE) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Code::Ignore,
        Ok(now) if now.trim() == id => return Code::Success,
        _ => {}
    }
    match fs::write(FILE, &id) {
        Ok(()) => Code::Success,
        Err(error) => {
            call.log(ERROR, &why(FILE, &error));
            Code::SessionErr
        }
    }
}

struct Keyring {
    id: i32,
    user: User,
}
const KEYRING: &str = "keyring";

/// pam_keyinit(8): a session keyring of its own.
pub fn keyring(call: &mut Call) -> Code {
    if call.phase == Phase::Delete {
        return Code::Success;
    }
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    if call.pam.kept::<Keyring>(KEYRING).is_some() {
        return Code::Success;
    }
    let made = as_user(&user, || {
        if !call.has("force") && keys::has_own_session()? {
            return Ok(None);
        }
        keys::start_session().map(Some)
    });
    match made {
        Ok(Some(id)) if call.has("revoke") => call.pam.keep(KEYRING, Keyring { id, user }),
        Ok(_) => {}
        Err(error) => {
            call.log(ERROR, &why("the session keyring", &error));
            return if call.phase == Phase::Open { Code::SessionErr } else { Code::CredErr };
        }
    }
    Code::Success
}
pub fn end_keyring(call: &mut Call) -> Code {
    if let Some(Keyring { id, user }) = call.pam.kept(KEYRING) {
        if let Err(error) = as_user(user, || keys::revoke(*id)) {
            call.log(NOTICE, &why("the session keyring", &error));
        }
    }
    call.pam.drop_kept(KEYRING);
    Code::Success
}

/// pam_mkhomedir(8): a home for who comes for the first time.
pub fn make(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    let given = match call.value("umask=").map(String::from_utf8_lossy) {
        Some(mask) => match octal(&mask) {
            Some(mask) => Some(mask),
            None => {
                call.log(ERROR, &format!("umask={} is no umask", mask.escape_debug()));
                return Code::SessionErr;
            }
        },
        None => None,
    };
    let home = Path::new(OsStr::from_bytes(&user.home));
    // Whatever is there already is not touched.
    match fs::symlink_metadata(home) {
        Ok(_) => return Code::Success,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            call.log(ERROR, &why(&home.to_string_lossy(), &error));
            return Code::PermDenied;
        }
    }
    let mask = given.unwrap_or(0o022);
    let own = || defined(LOGIN_DEFS, "HOME_MODE").and_then(|mode| octal(&mode));
    let usual = || defined(LOGIN_DEFS, "UMASK").and_then(|mask| octal(&mask)).map(|mask| 0o777 & !mask);
    let mode = if given.is_some() { None } else { own().or_else(usual) }.unwrap_or(0o777 & !mask);
    let shown = home.to_string_lossy().into_owned();
    if !call.has("silent") {
        call.say(format!("Creating directory '{shown}'.").as_bytes());
    }
    let skeleton = PathBuf::from(OsStr::from_bytes(call.value("skel=").unwrap_or(b"/etc/skel")));
    if let Err(error) = furnish(home, &skeleton, &user, mode, mask) {
        call.log(ERROR, &format!("{shown}: {error}"));
        call.complain(format!("Unable to create and initialize directory '{shown}'.").as_bytes());
        return Code::PermDenied;
    }
    Code::Success
}
fn furnish(home: &Path, skeleton: &Path, user: &User, mode: u32, mask: u32) -> Result<(), String> {
    if !skeleton.is_dir() {
        return Err(format!("{} is no directory", skeleton.display()));
    }
    let root = Path::new("/");
    let mut made = Made::default();
    made.create_parents(root, home).map_err(|why| why.lossy())?;
    // It is root's, and closed, until every file in it is the user's.
    made.fill_home(root, home, (0, 0), 0o700, &[skeleton], &|_| false).map_err(|why| why.lossy())?;
    settle(home, user, mode, mask).map_err(|error| bu_diag::file_error(&error))?;
    made.keep();
    Ok(())
}
fn settle(path: &Path, user: &User, mode: u32, mask: u32) -> io::Result<()> {
    let about = fs::symlink_metadata(path)?;
    if about.is_dir() {
        for entry in fs::read_dir(path)? {
            settle(&entry?.path(), user, mode, mask)?;
        }
        fs::set_permissions(path, Permissions::from_mode(mode))?;
    } else if about.is_file() {
        fs::set_permissions(path, Permissions::from_mode(about.mode() & 0o777 & !mask))?;
    }
    lchown(path, Some(user.uid), Some(user.gid))
}
