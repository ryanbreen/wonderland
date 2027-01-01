//! pam_xdg of FreeBSD, after pam_xdg(8): a folder for the user alone, for as long as a session of the
//! user is open. Each session has a file `xdg_session.N` in it, so that ours and those of the
//! system's own module count each other.
use super::*;
use crate::{engine::WARNING, turn};
use bu_sys::{mount_of, user_ids, visit_names, Entry};
use std::{
    ffi::OsStr,
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    os::unix::fs::{chown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    time::{Duration, Instant},
};

const FOLDER: &str = "/var/run/xdg";
/// The locks, which only root gets to.
const LOCKS: &str = "/var/run/user-sessions";
/// The start of the name of a session's file.
const SESSION: &str = "xdg_session.";
const MOST_SESSIONS: u32 = 10_000;
/// The most time that the last session takes to look into the folder and to remove it.
const REMOVAL: Duration = Duration::from_secs(10);

/// What the open session has in the folder: a file, with its device and its number.
struct Own {
    uid: u32,
    file: PathBuf,
    id: (u64, u64),
}

/// The folder of all users, which is root's, and which nobody else changes.
fn shared(folder: &Path) -> io::Result<File> {
    match DirBuilder::new().mode(0o711).create(folder) {
        Ok(()) => fs::set_permissions(folder, Permissions::from_mode(0o711))?,
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        Err(_) => {}
    }
    let about = folder.symlink_metadata()?;
    if !about.is_dir() || about.uid() != user_ids().1 || about.mode() & 0o022 != 0 {
        return Err(io::Error::other("it is not root's own folder"));
    }
    File::open(folder)
}

/// Have a folder for the user, and a file for this session in it.
fn begin(all: &Path, locks: &Path, user: &User, patience: Duration) -> io::Result<Own> {
    let _turn = turn::take(locks, user.uid, patience)?;
    shared(all)?;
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
        let file = own.join(format!("{SESSION}{number}"));
        // The user can put anything into the folder, and nothing of that is opened.
        match OpenOptions::new().write(true).create_new(true).mode(0o700).open(&file) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            made => {
                let about = made?.metadata()?;
                return Ok(Own { uid: user.uid, file, id: (about.dev(), about.ino()) });
            }
        }
    }
    Err(io::Error::other("too many sessions"))
}

/// Take the file of the session away, and with the last one the folder. What is mounted on the folder
/// or in it stays as it is.
fn end(own: &Own, locks: &Path, patience: Duration) -> io::Result<()> {
    let folder = own.file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let (Some(all), Some(name), Some(file)) = (folder.parent(), folder.file_name(), own.file.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let _turn = turn::take(locks, own.uid, patience)?;
    let end = Instant::now() + REMOVAL;
    let all = shared(all)?;
    let folder = Entry { parent: Some(&all), name: Path::new(name) }.open_directory()?;
    // The user can have put another file in its place, or mounted another folder over this one.
    let file = Entry { parent: Some(&folder), name: Path::new(file) };
    match file.status() {
        Ok(status) if (status.st_dev, status.st_ino) == own.id => file.remove(false)?,
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mount = mount_of(&folder)?;
    if mount.is_none() || mount != mount_of(&all)? {
        return Err(io::Error::other("the folder stays, because something is mounted on it"));
    }
    let mut is_last = true;
    visit_names(&folder, |name, _, _| {
        if Instant::now() > end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        is_last = !name.as_bytes().starts_with(SESSION.as_bytes());
        Ok(is_last)
    })?;
    if !is_last || rm::removal::within(end.saturating_duration_since(Instant::now()), &all, name) {
        return Ok(());
    }
    Err(io::Error::other("what the last session left in it cannot be removed"))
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
    match begin(all, Path::new(LOCKS), &user, turn::PATIENCE) {
        Ok(own) => {
            let folder = own.file.parent().map(|folder| folder.as_os_str().as_bytes().to_vec());
            call.pam.set_variable(b"XDG_RUNTIME_DIR", folder.as_deref());
            call.pam.keep("pam_xdg", own);
            Code::Success
        }
        Err(error) => {
            let text = why(&all.join(OsStr::from_bytes(&user.name)).display().to_string(), &error);
            // A session does without the folder when another one is in its way for so long.
            let goes_on = error.kind() == io::ErrorKind::TimedOut;
            call.log(if goes_on { WARNING } else { ERROR }, &text);
            if goes_on { Code::Success } else { Code::SessionErr }
        }
    }
}

pub fn close(call: &mut Call) -> Code {
    if let Some(own) = call.pam.take_kept::<Own>("pam_xdg") {
        if let Err(error) = end(&own, Path::new(LOCKS), turn::PATIENCE) {
            call.log(WARNING, &why(&own.file.display().to_string(), &error));
        }
    }
    Code::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const AT_ONCE: Duration = Duration::ZERO;

    fn me() -> User {
        let gid = bu_sys::privilege::ids(true).unwrap()[0];
        User { name: b"me".into(), uid: user_ids().1, gid, gecos: vec![], home: vec![], shell: vec![] }
    }
    fn within(name: &str, test: impl FnOnce(&Path, &Path)) {
        let top = std::env::temp_dir().join(format!("xdg-{name}-{}", std::process::id()));
        fs::create_dir(&top).unwrap();
        test(&top.join("xdg"), &top.join("locks"));
        fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn the_last_session_takes_the_folder_away() {
        within("last", |all, locks| {
            let (user, own) = (me(), all.join("me"));
            let begin = || begin(all, locks, &user, AT_ONCE);
            let [first, second] = [(); 2].map(|()| begin().unwrap());
            assert_eq!([&first.file, &second.file], [&own.join("xdg_session.0"), &own.join("xdg_session.1")]);
            let mode = |path: &Path| path.metadata().unwrap().mode() & 0o7777;
            assert_eq!([all, &own, locks].map(mode), [0o711, 0o700, 0o700]);
            let outside = all.join("outside");
            fs::write(&outside, "").unwrap();
            fs::create_dir(own.join("d")).unwrap();
            symlink(all, own.join("d/link")).unwrap();
            // The user can take the file of a session away, and another one in its place is not ours.
            fs::remove_file(&first.file).unwrap();
            end(&first, locks, AT_ONCE).unwrap();
            assert!(own.join("d/link").exists());
            fs::rename(&second.file, own.join("old")).unwrap();
            fs::write(&second.file, "").unwrap();
            end(&second, locks, AT_ONCE).unwrap();
            assert!(second.file.exists());
            fs::rename(own.join("old"), &second.file).unwrap();
            end(&second, locks, AT_ONCE).unwrap();
            assert!(!own.exists() && outside.exists());
            // A link in the place of the folder, and a folder that others can look into.
            symlink(all, &own).unwrap();
            assert!(begin().is_err());
            fs::remove_file(&own).unwrap();
            fs::create_dir(&own).unwrap();
            fs::set_permissions(&own, Permissions::from_mode(0o755)).unwrap();
            assert!(begin().is_err());
        });
    }

    #[test]
    fn only_sessions_of_the_same_user_wait_and_not_forever() {
        within("wait", |all, locks| {
            let user = me();
            let open = begin(all, locks, &user, AT_ONCE).unwrap();
            let other = turn::take(locks, user.uid + 1, AT_ONCE).unwrap();
            drop(begin(all, locks, &user, AT_ONCE).unwrap());
            let held = turn::take(locks, user.uid, AT_ONCE).unwrap();
            let soon = Duration::from_millis(50);
            let late = [begin(all, locks, &user, soon).err(), end(&open, locks, soon).err()];
            assert_eq!(late.map(|error| error.unwrap().kind()), [io::ErrorKind::TimedOut; 2]);
            // Whoever holds the folder of all users, which everybody can open, is in nobody's way.
            drop((held, other));
            let folder = File::open(all).unwrap();
            assert!(turn::takes(&folder, turn::EXCLUSIVE).unwrap());
            end(&open, locks, soon).unwrap();
            assert!(!open.file.exists());
        });
    }
}
