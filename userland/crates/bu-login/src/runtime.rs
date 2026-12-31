//! /run/user/UID, the folder that XDG_RUNTIME_DIR names: only its user can look into it, the first
//! session of the user makes it, and the last one takes it away with all that is in it. Where
//! logind runs, it does so, and this stays out of its way.
//!
//! /run/user-sessions, where only root can look, has two files for each user. `UID.lock` is held
//! while a session begins or ends. `UID` is held, together with the others, by the process that
//! stays behind each session, so the system lets go of it however that process ends, and it says
//! whether the folder was made here: what another program made is for that program to remove.
use super::root;
use bu_accounts::Account;
use bu_sys::process::flock;
use rm::removal::{Host, Problem, Remover};
use std::{
    cell::Cell,
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io::{self, Read, Seek, Write},
    os::{
        fd::AsFd,
        unix::fs::{lchown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// The variable with its path.
pub const VARIABLE: &str = "XDG_RUNTIME_DIR";

/// The most time that the removal takes. A program that is left can go on making files.
const REMOVAL: Duration = Duration::from_secs(10);
/// How long a session waits for another one that begins or ends.
const PATIENCE: Duration = Duration::from_secs(15);

/// Operations of flock(2).
const SHARED: i32 = 1;
const EXCLUSIVE: i32 = 2;
const AT_ONCE: i32 = 4;

/// The folder of a user, for one session.
pub struct Runtime {
    path: PathBuf,
    /// /run, or another folder in a test.
    run: PathBuf,
    /// The user, whose name is in the records of logins.
    uid: u32,
    name: String,
    holders: File,
    /// The process that began the session, and nothing in a child, ends it.
    owner: Cell<Option<u32>>,
}

/// What removes the folder. It stays within the time, and what stays does no harm.
struct Quietly(Instant);
impl Host for Quietly {
    type End = ();
    fn goes_on(&mut self) -> Result<(), ()> {
        if Instant::now() < self.0 { Ok(()) } else { Err(()) }
    }
    fn failed(&mut self, _: &Path, _: &Problem) {}
}

/// Whether logind makes the folders here: that of a systemd that started the system, as
/// sd_booted(3) finds out, or elogind. The other folders in /run/systemd are no sign, since a
/// container has them with nothing that runs.
fn is_managed(run: &Path) -> bool {
    let pid = fs::read_to_string(run.join("elogind.pid")).ok().and_then(|text| text.trim().parse().ok());
    run.join("systemd/system").is_dir() || pid.is_some_and(runs)
}

fn runs(pid: i32) -> bool {
    pid > 0 && bu_sys::process::kill(pid, 0).is_ok()
}

/// Make a folder that is root's, unless it is there. No link counts as one.
fn own_folder(path: &Path, mode: u32) -> io::Result<()> {
    match DirBuilder::new().mode(mode).create(path) {
        // The mask of the process does not count for it.
        Ok(()) => return fs::set_permissions(path, Permissions::from_mode(mode)),
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        Err(_) => {}
    }
    let about = path.symlink_metadata()?;
    // Somebody else could put another folder into the place of one in it.
    match about.is_dir() && about.uid() == bu_sys::user_ids().1 && about.mode() & 0o022 == 0 {
        true => Ok(()),
        false => Err(io::Error::other(format!("{} is not root's own", path.display()))),
    }
}

/// Open a file of /run/user-sessions.
fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(path)
}

/// Whether the lock is free, and ours now.
fn takes(file: &File, how: i32) -> io::Result<bool> {
    match flock(file.as_fd(), how | AT_ONCE) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(error) => Err(error),
    }
}

/// Wait until no other session of the user begins or ends.
fn guard(run: &Path, uid: u32) -> io::Result<File> {
    let file = open(&run.join(format!("user-sessions/{uid}.lock")))?;
    let end = Instant::now() + PATIENCE;
    while !takes(&file, EXCLUSIVE)? {
        if Instant::now() > end {
            return Err(io::Error::other("another session does not let go of it"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(file)
}

/// Whether the records show a session of the user whose program runs, apart from the one of this
/// process: a desktop that found the folder here counts on it, and holds no lock.
fn is_elsewhere(run: &Path, name: &str) -> bool {
    let records = fs::read(run.join("utmp")).and_then(|data| bu_utmp::read(&data));
    let name = &name.as_bytes()[..name.len().min(32)];
    records.unwrap_or_default().iter().any(|row| {
        row.active() && row.user == name && row.pid as u32 != std::process::id() && runs(row.pid)
    })
}

impl Runtime {
    /// Begin a session. There is nothing where another program makes the folders, or without the
    /// rights of root.
    pub fn begin(account: &Account) -> io::Result<Option<Self>> {
        let run = root().join("run");
        let is_ours = cfg!(any(target_os = "linux", target_os = "breenix"));
        if !is_ours || bu_sys::user_ids().1 != 0 || !run.is_dir() || is_managed(&run) {
            return Ok(None);
        }
        Self::begin_in(run, account).map(Some)
    }
    fn begin_in(run: PathBuf, account: &Account) -> io::Result<Self> {
        own_folder(&run.join("user"), 0o755)?;
        own_folder(&run.join("user-sessions"), 0o700)?;
        let _guard = guard(&run, account.uid)?;
        let holders = open(&run.join(format!("user-sessions/{}", account.uid)))?;
        let path = run.join(format!("user/{}", account.uid));
        // Until the session has begun there is none to end.
        let owner = Cell::new(None);
        let own = Self { path, run, uid: account.uid, name: account.name.clone(), holders, owner };
        // The one before had no end, as when somebody kills what stays behind a session. A file
        // does not outlive the last session.
        if takes(&own.holders, EXCLUSIVE)? {
            own.remove()?;
        }
        match DirBuilder::new().mode(0o700).create(&own.path) {
            Ok(()) => {
                own.note(b"made here\n")?;
                lchown(&own.path, Some(account.uid), Some(account.gid))?;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let about = own.path.symlink_metadata()?;
                if !about.is_dir() || about.uid() != account.uid || about.mode() & 0o077 != 0 {
                    return Err(io::Error::other("it is there, and is not a folder for this user alone"));
                }
            }
            Err(error) => return Err(error),
        }
        flock(own.holders.as_fd(), SHARED | AT_ONCE)?;
        own.owner.set(Some(std::process::id()));
        Ok(own)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    fn note(&self, text: &[u8]) -> io::Result<()> {
        let mut file = &self.holders;
        file.set_len(0)?;
        file.rewind()?;
        file.write_all(text)
    }
    /// Take the folder away, if it was made here, and no session is left that needs it.
    fn remove(&self) -> io::Result<()> {
        let mut file = &self.holders;
        file.rewind()?;
        let is_ours = file.take(1).read(&mut [0])? == 1;
        if !is_ours || is_elsewhere(&self.run, &self.name) {
            return Ok(());
        }
        // Links lead nowhere, and what the user mounted there stays as it is.
        let host = Quietly(Instant::now() + REMOVAL);
        let mut remover = Remover {
            host,
            ask: "force",
            guard: false,
            recursive: true,
            dir: true,
            one_file_system: true,
            keeps_mounts: true,
            through_links: false,
            root: None,
        };
        let _ = remover.operand(self.path.as_os_str());
        match self.path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => self.note(b""),
            // The next session tries again.
            _ => Ok(()),
        }
    }
    /// End the session, once.
    pub fn end(&self) -> io::Result<()> {
        if self.owner.get() != Some(std::process::id()) {
            return Ok(());
        }
        self.owner.set(None);
        let _guard = guard(&self.run, self.uid)?;
        if takes(&self.holders, EXCLUSIVE)? {
            self.remove()?;
        }
        // The descriptor can live on in a child.
        const UNLOCK: i32 = 8;
        flock(self.holders.as_fd(), UNLOCK)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn me() -> Account {
        Account {
            name: "me".into(),
            uid: bu_sys::user_ids().1,
            gid: bu_sys::privilege::ids(true).unwrap()[0],
            gecos: String::new(),
            home: "/".into(),
            shell: "/bin/sh".into(),
            groups: Vec::new(),
        }
    }
    fn within(name: &str, test: impl FnOnce(PathBuf, Account)) {
        let run = std::env::temp_dir().join(format!("runtime-{name}-{}", std::process::id()));
        fs::create_dir(&run).unwrap();
        test(run.clone(), me());
        fs::remove_dir_all(run).unwrap();
    }

    #[test]
    fn the_last_session_takes_the_folder_away() {
        within("last", |run, account| {
            let first = Runtime::begin_in(run.clone(), &account).unwrap();
            let folder = first.path().to_owned();
            assert_eq!(folder.metadata().unwrap().mode() & 0o7777, 0o700);
            assert_eq!(run.join("user").metadata().unwrap().mode() & 0o7777, 0o755);
            assert_eq!(run.join("user-sessions").metadata().unwrap().mode() & 0o7777, 0o700);
            fs::create_dir(folder.join("d")).unwrap();
            fs::write(run.join("outside"), "").unwrap();
            std::os::unix::fs::symlink(&run, folder.join("d/link")).unwrap();
            let second = Runtime::begin_in(run.clone(), &account).unwrap();
            drop(first);
            assert!(folder.join("d/link").exists());
            second.end().unwrap();
            assert!(!folder.exists() && run.join("outside").exists());
            // A process that was killed leaves the lock, and the folder with what is in it.
            let killed = Runtime::begin_in(run.clone(), &account).unwrap();
            fs::write(folder.join("old"), "").unwrap();
            killed.owner.set(None);
            drop(killed);
            assert!(folder.join("old").exists());
            let next = Runtime::begin_in(run.clone(), &account).unwrap();
            assert!(folder.exists() && !folder.join("old").exists());
            drop(next);
            assert!(!folder.exists());
        });
    }

    #[test]
    fn a_folder_of_another_program_stays() {
        within("other", |run, account| {
            let folder = run.join(format!("user/{}", account.uid));
            fs::create_dir_all(&folder).unwrap();
            fs::set_permissions(&folder, Permissions::from_mode(0o755)).unwrap();
            assert!(Runtime::begin_in(run.clone(), &account).is_err());
            fs::set_permissions(&folder, Permissions::from_mode(0o700)).unwrap();
            fs::write(folder.join("theirs"), "").unwrap();
            drop(Runtime::begin_in(run.clone(), &account).unwrap());
            assert!(folder.join("theirs").exists());
            // A link leads to a folder that is the user's own, too.
            fs::rename(&folder, run.join("moved")).unwrap();
            std::os::unix::fs::symlink(run.join("moved"), &folder).unwrap();
            assert!(Runtime::begin_in(run.clone(), &account).is_err());
        });
    }

    /// A desktop finds the folder of a login, and still runs when that login ends.
    #[test]
    fn a_session_in_the_records_keeps_the_folder() {
        within("records", |run, account| {
            let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
            let record = bu_utmp::Record {
                kind: bu_utmp::USER,
                pid: child.id() as i32,
                user: b"me".into(),
                ..Default::default()
            };
            fs::write(run.join("utmp"), record.encode(bu_utmp::Layout::native()).unwrap()).unwrap();
            let folder = {
                let login = Runtime::begin_in(run.clone(), &account).unwrap();
                login.path().to_owned()
            };
            assert!(folder.exists());
            child.kill().unwrap();
            child.wait().unwrap();
            drop(Runtime::begin_in(run.clone(), &account).unwrap());
            assert!(!folder.exists());
        });
    }
}
