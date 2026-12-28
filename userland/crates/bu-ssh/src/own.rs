//! The user, and the files that are the user's own.
use std::{
    ffi::{OsStr, OsString},
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{fchown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};

/// Whoever runs this, and where.
pub struct Who {
    pub user: Vec<u8>,
    /// The home of the account.
    pub home: Vec<u8>,
    /// The name of this machine.
    pub machine: Vec<u8>,
}
impl Who {
    pub fn new() -> Self {
        let own = bu_sys::user_ids().0;
        let user = bu_sys::listed_owner(own).map(OsStringExt::into_vec);
        let user = user.unwrap_or_else(|| own.to_string().into_bytes());
        let home = bu_sys::shell::home_directory(&user);
        let [_, machine, ..] = bu_sys::system_fields().unwrap_or_default();
        let home = home.or_else(|| std::env::var_os("HOME").map(OsStringExt::into_vec));
        Self {
            home: home.unwrap_or_else(|| b"/".to_vec()),
            user,
            machine: machine.into_vec(),
        }
    }
    /// The folder of the user's keys.
    pub fn folder(&self) -> PathBuf {
        Path::new(OsStr::from_bytes(&self.home)).join(".ssh")
    }
    /// Make that folder for a file in it, if it is missing. The answer is whether it was.
    pub fn ready(&self, file: &Path) -> io::Result<bool> {
        let folder = self.folder();
        let missing = file.starts_with(&folder) && !folder.exists();
        if missing {
            DirBuilder::new().mode(0o700).create(&folder)?;
        }
        Ok(missing)
    }
}
impl Default for Who {
    fn default() -> Self {
        Self::new()
    }
}

/// Open a file that no other program with this lock changes until this one lets go of it.
pub fn locked(file: &Path, options: &OpenOptions) -> io::Result<File> {
    /// Nobody needs the lock for longer than it takes to write the file.
    const MOST: Duration = Duration::from_secs(10);
    let since = Instant::now();
    loop {
        let open = options.open(file)?;
        match bu_sys::lock_exclusive(open.as_fd()) {
            Ok(()) => {
                // The one that had it can have put another file in the place of this one.
                let (own, now) = (open.metadata()?, fs::metadata(file));
                if now.is_ok_and(|now| (now.dev(), now.ino()) == (own.dev(), own.ino())) {
                    return Ok(open);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            // Some file systems have no locks.
            Err(_) => return Ok(open),
        }
        if since.elapsed() > MOST {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        sleep(Duration::from_millis(5));
    }
}
/// Put a file with this text at a path at once: whatever goes wrong, the old one stays whole. The
/// new one gets the mode, and the owner of the old one. `last` runs just before it has the name.
pub fn replace(
    path: &Path,
    text: &[u8],
    mode: u32,
    last: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    put(path, text, mode, true, |new| {
        last()?;
        fs::rename(new, path)
    })
}
/// The same for a file that belongs to whoever runs this, and to nobody who had the old one.
pub fn renew(path: &Path, text: &[u8], mode: u32) -> io::Result<()> {
    put(path, text, mode, false, |new| fs::rename(new, path))
}
/// Put a file with this text and this mode at a path where none is. One that comes there in the
/// meantime stays, and this is an error of the kind AlreadyExists then.
pub fn create(path: &Path, text: &[u8], mode: u32) -> io::Result<()> {
    let there = |error: &io::Error| error.kind() == io::ErrorKind::AlreadyExists;
    put(path, text, mode, false, |new| {
        // Unlike a new name, a second one never takes the place of a file.
        match fs::hard_link(new, path) {
            Err(error) if there(&error) => return Err(error),
            // Some file systems have no second names.
            Err(_) => match bu_sys::server::rename_exclusive(new, path) {
                Err(error) if !there(&error) => written(path, text, mode)?,
                done => return done,
            },
            Ok(()) => {}
        }
        let _ = fs::remove_file(new);
        Ok(())
    })
}
/// Write a new file at its own path, for a system that cannot give a whole one a name that is free.
fn written(path: &Path, text: &[u8], mode: u32) -> io::Result<()> {
    let mut options = File::options();
    let mut new = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let done = new
        .write_all(text)
        .and_then(|()| new.set_permissions(Permissions::from_mode(mode)))
        .and_then(|()| new.sync_all());
    if done.is_err() {
        let _ = fs::remove_file(path);
    }
    done
}
/// Write a file beside a path, and let `name` give it that path. `stays` leaves it to the owner of
/// the file that is there.
fn put(
    path: &Path,
    text: &[u8],
    mode: u32,
    stays: bool,
    name: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let mut beside = OsString::from(path);
    let random = u64::from_ne_bytes(bu_cipher::random::<8>()?);
    beside.push(format!(".{random:016x}"));
    let beside = PathBuf::from(beside);
    let mut options = File::options();
    let mut new = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&beside)?;
    let done = (|| {
        if let (true, Ok(old)) = (stays, fs::metadata(path)) {
            let own = new.metadata()?;
            if (old.uid(), old.gid()) != (own.uid(), own.gid()) {
                // Only root can always do it. The file is the user's then.
                let _ = fchown(&new, Some(old.uid()), Some(old.gid()));
            }
        }
        new.write_all(text)?;
        new.set_permissions(Permissions::from_mode(mode))?;
        new.sync_all()?;
        name(&beside)
    })();
    if done.is_err() {
        let _ = fs::remove_file(&beside);
    }
    done
}

/// Whether the owner is the one account in a group, by the files of groups and of accounts. An
/// account whose own group it is counts too, though no list names it. Without one of the files,
/// nobody knows who else is in it.
fn lonely([groups, accounts]: [&Path; 2], group: u32, owner: &[u8]) -> bool {
    let (Ok(groups), Ok(accounts)) = (fs::read(groups), fs::read(accounts)) else {
        return false;
    };
    // The names in one field of the lines that have the group in another.
    let names = |text: &[u8], at: usize, names: usize| -> Vec<Vec<u8>> {
        let lines = text.split(|b| *b == b'\n').filter_map(|line| {
            let fields: Vec<_> = line.split(|b| *b == b':').collect();
            let number: u32 = std::str::from_utf8(fields.get(at)?).ok()?.parse().ok()?;
            let names = fields.get(names).filter(|_| number == group)?;
            Some(names.split(|b| *b == b',').map(<[u8]>::to_vec))
        });
        lines.flatten().filter(|name| !name.is_empty()).collect()
    };
    let all = [names(&groups, 2, 3), names(&accounts, 3, 0)].concat();
    !all.is_empty() && all.iter().all(|name| name == owner)
}
/// Whether nobody but the owner can change a file, or a group that is the owner's alone.
pub fn tight(status: &fs::Metadata) -> bool {
    match status.mode() & 0o22 {
        0 => true,
        0o20 => {
            let files = ["/etc/group", "/etc/passwd"].map(Path::new);
            let alone = |name: &[u8]| {
                bu_sys::shell::home_directory(name).is_some()
                    && status.gid() == status.uid()
                    && lonely(files, status.gid(), name)
            };
            let owner = bu_sys::listed_owner(status.uid());
            owner.is_some_and(|owner| alone(owner.as_bytes()))
        }
        _ => false,
    }
}

#[test]
fn a_group_is_the_owners_alone_only_without_any_other_account() {
    let home = std::env::temp_dir().join(format!("bu-ssh-group-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    let files = [home.join("group"), home.join("passwd")];
    let account = |name: &str, group: u32| format!("{name}:x:{group}:{group}::/:/bin/sh\n");
    let una = account("una", 1000);
    for (groups, accounts, want) in [
        ("una:x:1000:\n", una.clone(), true),
        ("una:x:1000:una\nall:x:100:ben,una\n", una.clone(), true),
        ("una:x:1000:una,ben\n", una.clone(), false),
        // Another name of the same group.
        ("una:x:1000:\nmore:x:1000:ben\n", una.clone(), false),
        // No list names an account whose own group it is.
        ("una:x:1000:\n", una.clone() + &account("ben", 1000), false),
        ("una:x:1000:\n", una.clone() + &account("ben", 1001), true),
        ("una:x:1000:\n", account("ben", 1000), false),
        ("una:x:1000:\n", String::new(), false),
    ] {
        fs::write(&files[0], groups).unwrap();
        fs::write(&files[1], &accounts).unwrap();
        let [group, passwd] = &files;
        let lone = lonely([group, passwd], 1000, b"una");
        assert_eq!(lone, want, "{groups} {accounts}");
        // Without one of the two files nobody knows.
        let none = home.join("none");
        assert!(!lonely([&none, passwd], 1000, b"una"));
        assert!(!lonely([group, &none], 1000, b"una"));
    }
    fs::remove_dir_all(&home).unwrap();
}
#[test]
fn a_new_file_takes_the_place_of_no_other() {
    let home = std::env::temp_dir().join(format!("bu-ssh-create-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    let file = home.join("key");
    for create in [create, written] {
        create(&file, b"one", 0o600).unwrap();
        let error = create(&file, b"two", 0o600).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&file).unwrap(), b"one");
        // Nothing else stays behind.
        assert_eq!(fs::read_dir(&home).unwrap().count(), 1);
        fs::remove_file(&file).unwrap();
    }
    fs::remove_dir_all(&home).unwrap();
}
