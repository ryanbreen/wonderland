//! /run/user/UID, the folder that XDG_RUNTIME_DIR names: only its user can look into it, the first
//! session of the user makes it, and the last one takes it away with all that is in it. Where
//! logind runs, it does so, and this stays out of its way.
//!
//! It is a file system of its own in memory, with the limits that logind(8) has for it, so that no
//! user can fill /run for all others. Then the end is one unmount. A session without the right to
//! mount gets a plain folder.
//!
//! All sessions have to see it, so it is made before a module can give a session mounts of its own,
//! and taken away among the mounts that there were before.
//!
//! /run/user-sessions, where only root can look, has two files for each user. `UID.lock` is held
//! while a session begins or ends. `UID` is held, together with the others, by the process that
//! stays behind each session, so the system lets go of it however that process ends. Its mode says
//! whether the folder was made here: what another program made is for that program to remove. It
//! also says whether something was left that could not be removed, which no session gets. The
//! mode is there before the folder, and takes no room when /run is full.
use super::root;
use bu_accounts::Account;
use bu_sys::{disk::attach, mount_of, namespace, process::flock, unmount, Entry};
use std::{
    cell::Cell,
    ffi::OsStr,
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io,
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

/// The modes of the file of the holders, which nobody runs.
const NOT_MADE: u32 = 0o600;
const MADE_HERE: u32 = 0o700;
const LEFT_OVER: u32 = 0o701;

/// Flags of mount(2): no program gets rights from its file, and no file is a device.
const NO_SUID: u64 = 2;
const NO_DEVICES: u64 = 4;
/// A flag of umount2(2): take it out of sight at once, also while a program uses it. No other one is
/// needed, since only root can put a link into /run/user, and Breenix has none against links.
const DETACH: u32 = 2;
/// The most mounts that are taken off one folder, which another program can go on making.
const MOUNTS: usize = 32;

/// The folder of a user, for one session.
pub struct Runtime {
    path: PathBuf,
    /// /run, or another folder in a test.
    run: PathBuf,
    /// The user, whose name is in the records of logins.
    uid: u32,
    name: String,
    holders: File,
    /// The mounts among which the session began.
    mounts: Option<File>,
    /// The process that began the session, and nothing in a child, ends it.
    owner: Cell<Option<u32>>,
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
    // Others could have put something into a folder where only root may look.
    let was_open = mode & 0o077 == 0 && about.mode() & 0o022 != 0;
    if !about.is_dir() || about.uid() != bu_sys::user_ids().1 || was_open {
        return Err(io::Error::other(format!("{} is not root's own", path.display())));
    }
    match about.mode() & 0o7777 == mode {
        true => Ok(()),
        false => fs::set_permissions(path, Permissions::from_mode(mode)),
    }
}

/// The size of the file system of a user: a tenth of the memory, and a file for each 4096 bytes, as
/// logind.conf(5) has it.
fn room(meminfo: &str) -> String {
    let total = meminfo.lines().find_map(|line| line.strip_prefix("MemTotal:")?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
    match total.map(|total| total / 10 / 4) {
        Some(pages @ 1..) => format!("size={},nr_inodes={pages}", pages * 4096),
        _ => "size=10%".into(),
    }
}

fn current_mounts() -> io::Result<File> {
    File::open("/proc/self/ns/mnt")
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
        let mounts = current_mounts().ok();
        let own = Self { path, run, uid: account.uid, name: account.name.clone(), holders, mounts, owner };
        // The one before had no end, as when somebody kills what stays behind a session. A file
        // does not outlive the last session: if one cannot be removed, there is no folder, because
        // the ID can be that of another user now.
        let is_first = takes(&own.holders, EXCLUSIVE)?;
        if is_first {
            own.remove()?;
        }
        if let Err(error) = own.make(account) {
            // Nobody has it, and the next session finds nothing in its way.
            if is_first {
                let _ = own.remove();
            }
            return Err(error);
        }
        flock(own.holders.as_fd(), SHARED | AT_ONCE)?;
        own.owner.set(Some(std::process::id()));
        Ok(own)
    }
    /// Make the folder, or finish one that a session has only begun to make, unless there is one for
    /// this user alone. It is the user's in its last step.
    fn make(&self, account: &Account) -> io::Result<()> {
        let about = match self.path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.note(MADE_HERE)?;
                if let Err(error) = DirBuilder::new().mode(0o700).create(&self.path) {
                    self.note(NOT_MADE)?;
                    return Err(error);
                }
                return self.furnish(account);
            }
            about => about?,
        };
        let is_private = about.is_dir() && about.mode() & 0o077 == 0;
        if is_private && self.is_made_here()? && about.uid() == bu_sys::user_ids().1 && about.uid() != account.uid {
            return self.furnish(account);
        }
        match is_private && about.uid() == account.uid {
            true => Ok(()),
            false => Err(io::Error::other("it is there, and is not a folder for this user alone")),
        }
    }
    /// Give the user what is root's yet: a file system on the folder, or else the folder.
    fn furnish(&self, account: &Account) -> io::Result<()> {
        let room = room(&fs::read_to_string("/proc/meminfo").unwrap_or_default());
        let options = format!("mode=0700,uid={},gid={},{room}", account.uid, account.gid);
        let kind = OsStr::new("tmpfs");
        let mounted = attach(kind, self.path.as_os_str(), kind, NO_SUID | NO_DEVICES, OsStr::new(&options));
        mounted.or_else(|_| {
            // This process may not mount, as in most containers.
            fs::set_permissions(&self.path, Permissions::from_mode(0o700))?;
            lchown(&self.path, Some(account.uid), Some(account.gid))
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    fn is_made_here(&self) -> io::Result<bool> {
        Ok(self.noted()? == MADE_HERE)
    }
    fn noted(&self) -> io::Result<u32> {
        Ok(self.holders.metadata()?.mode() & 0o777)
    }
    fn note(&self, mode: u32) -> io::Result<()> {
        self.holders.set_permissions(Permissions::from_mode(mode))
    }
    /// Take the folder away, if it was made here, and no session is left that needs it. If something
    /// is left in it, that is an error, and the next session tries again.
    fn remove(&self) -> io::Result<()> {
        match self.noted()? {
            // Nobody has it, whatever the records say of a session that was refused it.
            LEFT_OVER => {}
            MADE_HERE if !is_elsewhere(&self.run, &self.name) => {}
            _ => return Ok(()),
        }
        let parent = File::open(self.run.join("user"))?;
        let name = self.path.file_name().unwrap_or_default();
        let folder = Entry { parent: Some(&parent), name: Path::new(name) };
        // The open folder is only pinned, so that no file system of a user has to answer.
        let is_mounted = || io::Result::Ok(folder.pin_directory_nofollow().and_then(|folder| mount_of(&folder))? != mount_of(&parent)?);
        for _ in 0..MOUNTS {
            match is_mounted() {
                Ok(true) => unmount(self.path.as_os_str(), DETACH)?,
                Err(error) if ![io::ErrorKind::NotFound, io::ErrorKind::NotADirectory].contains(&error.kind()) => return Err(error),
                _ => break,
            }
        }
        match rm::removal::within(REMOVAL, &parent, name) {
            true => self.note(NOT_MADE),
            false => {
                self.note(LEFT_OVER)?;
                Err(io::Error::other("what the last session left in it cannot be removed"))
            }
        }
    }
    /// Go back to the mounts that there were before a module made others for the session, in which
    /// the folder is mounted too.
    fn go_back(&self) -> io::Result<()> {
        let Some(before) = &self.mounts else {
            return Ok(());
        };
        if before.metadata()?.ino() == current_mounts()?.metadata()?.ino() {
            return Ok(());
        }
        namespace::setns(before.as_fd(), namespace::NEWNS)
    }
    /// End the session, once.
    pub fn end(&self) -> io::Result<()> {
        if self.owner.get() != Some(std::process::id()) {
            return Ok(());
        }
        self.owner.set(None);
        self.go_back()?;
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
    fn what_was_left_is_never_the_next_sessions() {
        within("left", |run, account| {
            let killed = Runtime::begin_in(run.clone(), &account).unwrap();
            let (folder, deep) = (killed.path().to_owned(), killed.path().join("d"));
            fs::create_dir(&deep).unwrap();
            fs::write(deep.join("old"), "").unwrap();
            killed.owner.set(None);
            drop(killed);
            // Only root can remove what is in here.
            fs::set_permissions(&deep, Permissions::from_mode(0o500)).unwrap();
            match Runtime::begin_in(run.clone(), &account) {
                Ok(_next) => assert_eq!(fs::read_dir(&folder).unwrap().count(), 0),
                Err(_) => {
                    // The session goes on without the folder, and is in the records. The next one gets
                    // no more than it did.
                    let mut child = in_the_records(&run);
                    assert!(Runtime::begin_in(run.clone(), &account).is_err());
                    assert!(deep.join("old").exists());
                    child.kill().unwrap();
                    child.wait().unwrap();
                    fs::set_permissions(&deep, Permissions::from_mode(0o700)).unwrap();
                }
            }
            let _next = Runtime::begin_in(run.clone(), &account).unwrap();
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        });
    }
    /// A session of the user that the records know, with its program.
    fn in_the_records(run: &Path) -> std::process::Child {
        let child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let record = bu_utmp::Record {
            kind: bu_utmp::USER,
            pid: child.id() as i32,
            user: b"me".into(),
            ..Default::default()
        };
        fs::write(run.join("utmp"), record.encode(bu_utmp::Layout::native()).unwrap()).unwrap();
        child
    }

    #[test]
    fn the_folder_of_all_gets_its_mode_back() {
        within("mode", |run, account| {
            let mode = |name: &str| run.join(name).metadata().unwrap().mode() & 0o7777;
            for found in [0o700, 0o775] {
                drop(Runtime::begin_in(run.clone(), &account).unwrap());
                fs::set_permissions(run.join("user"), Permissions::from_mode(found)).unwrap();
                drop(Runtime::begin_in(run.clone(), &account).unwrap());
                assert_eq!((mode("user"), mode("user-sessions")), (0o755, 0o700));
            }
            fs::set_permissions(run.join("user-sessions"), Permissions::from_mode(0o770)).unwrap();
            assert!(Runtime::begin_in(run.clone(), &account).is_err());
        });
    }

    #[test]
    fn a_folder_that_is_half_made_is_in_nobodys_way() {
        within("half", |run, account| {
            drop(Runtime::begin_in(run.clone(), &account).unwrap());
            let (folder, holders) = (run.join(format!("user/{}", account.uid)), run.join(format!("user-sessions/{}", account.uid)));
            let mode = || holders.metadata().unwrap().mode() & 0o777;
            assert_eq!(mode(), NOT_MADE);
            // A session was killed after each step.
            for has_folder in [false, true] {
                fs::set_permissions(&holders, Permissions::from_mode(MADE_HERE)).unwrap();
                if has_folder {
                    DirBuilder::new().mode(0o700).create(&folder).unwrap();
                }
                let next = Runtime::begin_in(run.clone(), &account).unwrap();
                assert!(folder.is_dir() && mode() == MADE_HERE);
                drop(next);
                assert!(!folder.exists() && mode() == NOT_MADE);
            }
            // The file has no text, so a /run that is full takes the note too.
            assert_eq!(holders.metadata().unwrap().len(), 0);
        });
    }

    #[test]
    fn the_room_is_a_tenth_of_the_memory() {
        assert_eq!(room("MemTotal:        8000000 kB\nMemFree: 1 kB\n"), "size=819200000,nr_inodes=200000");
        assert_eq!(room(""), "size=10%");
    }

    #[test]
    fn a_folder_of_another_program_stays() {
        within("other", |run, account| {
            let folder = run.join(format!("user/{}", account.uid));
            fs::create_dir_all(&folder).unwrap();
            fs::set_permissions(run.join("user"), Permissions::from_mode(0o755)).unwrap();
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
            let mut child = in_the_records(&run);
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
