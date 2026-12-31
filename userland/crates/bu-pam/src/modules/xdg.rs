//! pam_xdg of FreeBSD, after pam_xdg(8): a folder for the user alone, for as long as a session of the
//! user is open. Each session has a file `xdg_session.N` in it, so that ours and those of the
//! system's own module count each other.
use super::*;
use crate::engine::WARNING;
use bu_sys::{process::flock, user_ids};
use std::{
    ffi::OsStr,
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    os::{
        fd::AsFd,
        unix::fs::{chown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::PathBuf,
    time::Duration,
};

const FOLDER: &str = "/var/run/xdg";
/// The start of the name of a session's file.
const SESSION: &str = "xdg_session.";
const MOST_SESSIONS: u32 = 10_000;
/// The most time that the removal takes.
const REMOVAL: Duration = Duration::from_secs(10);
const EXCLUSIVE: i32 = 2;

/// What the open session has in the folder.
struct Own(PathBuf);

/// The folder of all users, which is root's, and which nobody else changes while this is open.
fn hold(folder: &Path) -> io::Result<File> {
    let made = DirBuilder::new().mode(0o711).create(folder);
    match made {
        Ok(()) => fs::set_permissions(folder, Permissions::from_mode(0o711))?,
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        Err(_) => {}
    }
    let about = folder.symlink_metadata()?;
    if !about.is_dir() || about.uid() != user_ids().1 || about.mode() & 0o022 != 0 {
        return Err(io::Error::other("it is not root's own folder"));
    }
    let file = File::open(folder)?;
    flock(file.as_fd(), EXCLUSIVE)?;
    Ok(file)
}

/// Have a folder for the user, and a file for this session in it.
fn begin(all: &Path, user: &User) -> io::Result<PathBuf> {
    let _held = hold(all)?;
    let own = all.join(OsStr::from_bytes(&user.name));
    match DirBuilder::new().mode(0o700).create(&own) {
        Ok(()) => chown(&own, Some(user.uid), Some(user.gid))?,
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        Err(_) => {}
    }
    let about = own.symlink_metadata()?;
    if !about.is_dir() || about.uid() != user.uid || about.mode() & 0o077 != 0 {
        return Err(io::Error::other("it is there, and is not a folder for this user alone"));
    }
    for number in 0..MOST_SESSIONS {
        let path = own.join(format!("{SESSION}{number}"));
        // The user can put anything into the folder, and nothing of that is opened.
        match OpenOptions::new().write(true).create_new(true).mode(0o700).open(&path) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => return made.map(|_| path),
        }
    }
    Err(io::Error::other("too many sessions"))
}

/// Take the file of the session away, and with the last one the folder. What is mounted in it stays.
fn end(file: &Path) -> io::Result<()> {
    let own = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let (Some(all), Some(name)) = (own.parent(), own.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let held = hold(all)?;
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    for entry in fs::read_dir(own)? {
        if entry?.file_name().as_bytes().starts_with(SESSION.as_bytes()) {
            return Ok(());
        }
    }
    match rm::removal::within(REMOVAL, &held, name) {
        true => Ok(()),
        false => Err(io::Error::other("what the last session left in it cannot be removed")),
    }
}

pub fn open(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    let all = Path::new(OsStr::from_bytes(call.value("runtime_dir_prefix=").unwrap_or(FOLDER.as_bytes())));
    if !all.is_absolute() || user.name.contains(&b'/') || user.name.starts_with(b".") {
        call.log(ERROR, "no name for a folder");
        return Code::SessionErr;
    }
    match begin(all, &user) {
        Ok(file) => {
            let own = file.parent().map(|own| own.as_os_str().as_bytes().to_vec());
            call.pam.set_variable(b"XDG_RUNTIME_DIR", own.as_deref());
            call.pam.keep("pam_xdg", Own(file));
            Code::Success
        }
        Err(error) => {
            call.log(ERROR, &why(&all.join(OsStr::from_bytes(&user.name)).display().to_string(), &error));
            Code::SessionErr
        }
    }
}

pub fn close(call: &mut Call) -> Code {
    if let Some(Own(file)) = call.pam.take_kept("pam_xdg") {
        if let Err(error) = end(&file) {
            call.log(WARNING, &why(&file.display().to_string(), &error));
        }
    }
    Code::Success
}

#[test]
fn the_last_session_takes_the_folder_away() {
    let all = std::env::temp_dir().join(format!("xdg-{}", std::process::id()));
    let gid = bu_sys::privilege::ids(true).unwrap()[0];
    let user = User { name: b"me".into(), uid: user_ids().1, gid, gecos: vec![], home: vec![], shell: vec![] };
    let own = all.join("me");
    let sessions = [(); 2].map(|()| begin(&all, &user).unwrap());
    assert_eq!(sessions, [own.join("xdg_session.0"), own.join("xdg_session.1")]);
    assert_eq!([&all, &own].map(|path| path.metadata().unwrap().mode() & 0o7777), [0o711, 0o700]);
    let outside = all.join("outside");
    fs::write(&outside, "").unwrap();
    fs::create_dir(own.join("d")).unwrap();
    std::os::unix::fs::symlink(&all, own.join("d/link")).unwrap();
    // The user can take the file of a session away.
    fs::remove_file(&sessions[0]).unwrap();
    end(&sessions[0]).unwrap();
    assert!(own.join("d/link").exists());
    end(&sessions[1]).unwrap();
    assert!(!own.exists() && outside.exists());
    // A link in the place of the folder, and a folder that others can look into.
    std::os::unix::fs::symlink(&all, &own).unwrap();
    assert!(begin(&all, &user).is_err());
    fs::remove_file(&own).unwrap();
    fs::create_dir(&own).unwrap();
    fs::set_permissions(&own, Permissions::from_mode(0o755)).unwrap();
    assert!(begin(&all, &user).is_err());
    fs::remove_dir_all(all).unwrap();
}
