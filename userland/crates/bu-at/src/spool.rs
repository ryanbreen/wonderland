//! The folder of waiting jobs, and who may do what in it.
//!
//! The folder belongs to root and to the group `daemon`, which can add a file there. Its sticky
//! bit keeps a file for its owner and root, and nobody else can enter it. at(1), atq(1), atrm(1),
//! and batch(1) have that group from their file and no other right. So the kernel notes whose job
//! each file is, and no program has to be believed about it.
use bu_sys::accounts;
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

pub const ROOT: &str = "/var/spool/cron/atjobs";
/// The group of the folder, and of the programs that reach it.
pub const GROUP: &[u8] = b"daemon";
const ALLOW: &str = "/etc/at.allow";
const DENY: &str = "/etc/at.deny";
/// The number of the last job. Numbers have five hexadecimal digits in the names of files.
const LAST: &str = ".SEQ";
/// The pipe that wakes atd up.
const WAKE: &str = ".wake";
const NUMBERS: u32 = 0xf_ffff;
/// A number that at claimed and never used is free again after this time.
const STALE: Duration = Duration::from_secs(86_400);
/// The largest job.
pub const LIMIT: u64 = 16 * 1024 * 1024;
/// How many jobs a user can have in the system's folder, and how large they can be together.
/// Everybody shares the folder, so without a bound one user could fill it.
const MOST: (usize, u64) = (1000, 64 * 1024 * 1024);

pub fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

/// What the set-group-ID bit of the program's file grants. The caller's own files never see it.
#[derive(Clone, Copy)]
pub struct Rights {
    pub uid: u32,
    gid: u32,
    group: Option<u32>,
}
impl Rights {
    pub fn held() -> io::Result<Self> {
        let (uid, effective) = bu_sys::user_ids();
        if uid != effective {
            // No right of another user's is of any use here, so one is a mistake in the
            // installation.
            return Err(denied());
        }
        let (gid, group) = (bu_sys::real_gid(), bu_sys::effective_gid());
        Ok(Self { uid, gid, group: (gid != group).then_some(group) })
    }
    /// Act with the caller's own group, and keep the way back.
    pub fn lower(self) -> io::Result<()> {
        self.change(self.gid, self.group)
    }
    pub fn raise(self) -> io::Result<()> {
        self.change(self.group.unwrap_or(self.gid), self.group)
    }
    /// Act with the caller's own group from now on.
    pub fn give_up(self) -> io::Result<()> {
        self.change(self.gid, Some(self.gid))
    }
    fn change(self, effective: u32, saved: Option<u32>) -> io::Result<()> {
        if self.group.is_none() {
            return Ok(());
        }
        bu_sys::process::setresgid(self.gid, effective, saved.unwrap_or(self.gid))?;
        match bu_sys::effective_gid() == effective {
            true => Ok(()),
            false => Err(denied()),
        }
    }
}

/// at.allow(5): whether the account may use the programs. Root always may.
pub fn allowed(uid: u32) -> bool {
    if uid == 0 {
        return true;
    }
    let Some(user) = accounts::user_by_id(uid) else {
        return false;
    };
    listed(&user.name, Path::new(ALLOW), Path::new(DENY))
}
fn listed(name: &[u8], allow: &Path, deny: &Path) -> bool {
    for (path, permits) in [(allow, true), (deny, false)] {
        match fs::read(path) {
            Ok(text) => return text.split(|c| *c == b'\n').any(|line| line.trim_ascii() == name) == permits,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            // A list that cannot be read lets nobody in.
            Err(_) => return false,
        }
    }
    false
}

/// How far a job is. The mode of its file tells, because one call changes that and nothing in
/// between can be left behind. A process with the open file can do it without a right to the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Its shell has not started.
    Waiting,
    /// The shell has its first command, or gets it now. The job never starts again.
    Started,
    /// The shell has ended, and the output still has to go to sendmail.
    Ended,
}
impl State {
    fn of(mode: u32) -> Self {
        match (mode & 0o200, mode & 0o100) {
            (0, 0) => Self::Ended,
            (0, _) => Self::Started,
            _ => Self::Waiting,
        }
    }
    pub fn read(job: &File) -> io::Result<Self> {
        job.metadata().map(|status| Self::of(status.mode()))
    }
    /// Note the state, also for the time after a power cut.
    pub fn write(self, job: &File) -> io::Result<()> {
        let mode = match self {
            Self::Waiting => 0o700,
            Self::Started => 0o500,
            Self::Ended => 0o400,
        };
        job.set_permissions(fs::Permissions::from_mode(mode))?;
        sync(job)
    }
}
/// Make what is in a file last through a power cut. Without room for that it counts all the same, or
/// no job would run on a full disk.
pub fn sync(file: &File) -> io::Result<()> {
    file.sync_all().or_else(|e| if e.kind() == io::ErrorKind::StorageFull { Ok(()) } else { Err(e) })
}

/// A job, as its file's name tells: the queue, the number, and the minute since 1970.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub queue: u8,
    pub number: u32,
    pub minute: u64,
    pub uid: u32,
    pub state: State,
}
/// The queue that atq(1) shows for a job that has started.
pub const RUNNING: u8 = b'=';
impl Entry {
    pub fn shown_queue(&self) -> u8 {
        if self.state == State::Waiting {
            self.queue
        } else {
            RUNNING
        }
    }
    pub fn name(&self) -> String {
        format!("{}{:05x}{:08x}", char::from(self.queue), self.number, self.minute)
    }
    pub fn parse(name: &OsStr) -> Option<Self> {
        let name = name.as_bytes();
        let hex = |part: &[u8]| {
            let lower = part.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
            u32::from_str_radix(std::str::from_utf8(part).ok().filter(|_| lower)?, 16).ok()
        };
        let queue = *name.first().filter(|c| c.is_ascii_alphabetic())?;
        if name.len() != 14 {
            return None;
        }
        Some(Self { queue, number: hex(&name[1..6])?, minute: hex(&name[6..])?.into(), uid: 0, state: State::Waiting })
    }
    /// Queue b and those with capital letters wait until the system has little to do.
    pub fn is_batch(&self) -> bool {
        self.queue == b'b' || self.queue.is_ascii_uppercase()
    }
    /// How much of the processor's time the job gives up: a, b, c are 0, 2, 4.
    pub fn nice(&self) -> i32 {
        (i32::from(self.queue.to_ascii_lowercase()) - i32::from(b'a')) * 2
    }
}

/// The name of a number that at has claimed for a job that it still writes.
fn is_claim(name: &OsStr) -> bool {
    name.as_bytes()
        .strip_prefix(b".")
        .is_some_and(|digits| digits.len() == 5 && digits.iter().all(u8::is_ascii_hexdigit))
}

#[derive(Clone)]
pub struct Spool {
    pub dir: PathBuf,
    /// A folder of the caller's own, for which nobody needs any right.
    pub is_private: bool,
}
fn unsafe_folder(dir: &Path, wanted: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, format!("{}: not {wanted}", dir.display()))
}
/// Give a path to root and to the group of the folder.
fn share(path: &Path, mode: u32) -> io::Result<()> {
    let group = accounts::group(GROUP).map_or(0, |group| group.gid);
    std::os::unix::fs::chown(path, Some(0), Some(group))?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}
impl Spool {
    /// The system's folder, or one of the caller's.
    pub fn open(private: Option<&OsStr>) -> io::Result<Self> {
        let is_private = private.is_some();
        let dir = private.map_or(Path::new(ROOT), Path::new);
        let status = fs::symlink_metadata(dir).map_err(|e| bu_diag::labeled(dir.display(), e))?;
        let mode = status.mode() & 0o7777;
        let own = status.is_dir() && status.uid() == bu_sys::user_ids().1;
        if is_private {
            if !own || mode & 0o077 != 0 {
                return Err(unsafe_folder(dir, "a folder of yours with mode 0700"));
            }
        } else if !status.is_dir() || status.uid() != 0 || mode & 0o1007 != 0o1000 {
            return Err(unsafe_folder(dir, "a folder of root's with mode 1770"));
        }
        Ok(Self { dir: dir.to_owned(), is_private })
    }
    /// Make the system's folder if it is not there. This is atd's part.
    pub fn prepare(private: Option<&OsStr>) -> io::Result<Self> {
        if private.is_none() {
            let root = Path::new(ROOT);
            if let Err(e) = fs::symlink_metadata(root) {
                if e.kind() != io::ErrorKind::NotFound {
                    return Err(e);
                }
                if let Some(parent) = root.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::create_dir(root)?;
                share(root, 0o1770)?;
            }
        }
        Self::open(private)
    }
    /// Every job, in the order of their times.
    pub fn jobs(&self) -> io::Result<Vec<Entry>> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            // One that ends meanwhile is no longer there.
            if let (Some(job), Ok(status)) = (Entry::parse(&entry.file_name()), entry.metadata()) {
                found.push(Entry { uid: status.uid(), state: State::of(status.mode()), ..job });
            }
        }
        found.sort_by_key(|job| (job.minute, job.number));
        Ok(found)
    }
    pub fn path(&self, job: &Entry) -> PathBuf {
        self.dir.join(job.name())
    }
    /// Where the output of a job is until sendmail has it.
    pub fn output(&self, job: &Entry) -> PathBuf {
        self.dir.join(format!(".{:05x}{:08x}.out", job.number, job.minute))
    }
    /// Make what was done to the names in the folder last through a power cut.
    pub fn sync(&self) -> io::Result<()> {
        sync(&File::open(&self.dir)?)
    }
    fn last(&self) -> u32 {
        let text = fs::read_to_string(self.dir.join(LAST)).unwrap_or_default();
        u32::from_str_radix(text.trim_end(), 16).map_or(0, |n| n.min(NUMBERS))
    }
    /// Put a job into the folder, and give it its number.
    ///
    /// There is no lock, because a program that its caller stops would keep it. The file `.NNNNN`
    /// is made first, and only one program can make it. It gets the job's name when all of the
    /// job is in it.
    pub fn add(&self, queue: u8, minute: u64, text: &[u8]) -> io::Result<u32> {
        let uid = bu_sys::user_ids().0;
        self.add_within((!self.is_private && uid != 0).then_some(MOST), queue, minute, text)
    }
    /// Refuse a job, whose claim has its size already, if its owner then has too much here. Each
    /// program shows its claim before it looks, so of two at once the later one sees both.
    fn check(&self, most: Option<(usize, u64)>) -> io::Result<()> {
        let Some((count, size)) = most else {
            return Ok(());
        };
        let uid = bu_sys::user_ids().0;
        let (mut jobs, mut bytes) = (0, 0);
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if !is_claim(&name) && Entry::parse(&name).is_none() {
                continue;
            }
            if let Some(status) = entry.metadata().ok().filter(|status| status.uid() == uid) {
                jobs += 1;
                bytes += status.len();
            }
        }
        let trouble = |text: String| Err(io::Error::new(io::ErrorKind::QuotaExceeded, text));
        if jobs > count {
            return trouble(format!("you have {count} jobs, and no more are taken"));
        }
        if bytes > size {
            return trouble(format!("your jobs would have more than {} MiB together", size >> 20));
        }
        Ok(())
    }
    fn add_within(&self, most: Option<(usize, u64)>, queue: u8, minute: u64, text: &[u8]) -> io::Result<u32> {
        let mut number = self.last();
        for _ in 0..NUMBERS {
            number = number % NUMBERS + 1;
            let claim = self.dir.join(format!(".{number:05x}"));
            let mut file = match OpenOptions::new().write(true).create_new(true).mode(0o700).open(&claim) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            let put = || -> io::Result<bool> {
                // Another program may have used the number since this one looked.
                if self.last() == number || self.jobs()?.iter().any(|job| job.number == number) {
                    return Ok(false);
                }
                // The umask has no say in who may run a job.
                file.set_permissions(fs::Permissions::from_mode(0o700))?;
                file.set_len(text.len() as u64)?;
                self.check(most)?;
                file.write_all(text)?;
                file.sync_all()?;
                self.note(number)?;
                let job = Entry { queue, number, minute, uid: 0, state: State::Waiting };
                fs::rename(&claim, self.path(&job))?;
                self.sync().map(|()| true)
            };
            let mut put = put;
            match put() {
                Ok(true) => return Ok(number),
                Ok(false) => fs::remove_file(&claim)?,
                Err(e) => {
                    let _ = fs::remove_file(&claim);
                    return Err(e);
                }
            }
        }
        Err(io::Error::other("every number of a job is in use"))
    }
    fn note(&self, number: u32) -> io::Result<()> {
        let path = self.dir.join(LAST);
        let open = |new: bool| OpenOptions::new().write(true).create_new(new).mode(0o660).open(&path);
        let mut tries = 0;
        let mut file = loop {
            let made = match open(false) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => open(true).and_then(|file| {
                    // Everybody's at writes the next number.
                    file.set_permissions(fs::Permissions::from_mode(0o660))?;
                    Ok(file)
                }),
                file => file,
            };
            match made {
                // Another program makes it right now.
                Err(e)
                    if matches!(e.kind(), io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied)
                        && tries < 20 =>
                {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(5));
                }
                file => break file?,
            }
        };
        file.write_all(format!("{number:05x}\n").as_bytes())
    }
    /// Whether the at of Debian can use the folder too, whose file of the last number is not root's.
    /// Before the first job there is no such file, and nobody knows. When a user calls it, it may not
    /// send root's atd a signal, and it knows nothing of the pipe.
    pub fn has_another(&self) -> bool {
        let own = |status: fs::Metadata| status.uid() == 0;
        !self.is_private && !cfg!(target_os = "breenix") && !fs::symlink_metadata(self.dir.join(LAST)).is_ok_and(own)
    }
    /// Tell atd that there is something new. The answer is whether an atd listens.
    pub fn wake(&self) -> bool {
        let pipe = OpenOptions::new()
            .write(true)
            .custom_flags((bu_sys::OpenFlags::NONBLOCK | bu_sys::OpenFlags::NOFOLLOW) as i32)
            .open(self.dir.join(WAKE));
        // A full pipe wakes it as well.
        pipe.map(|mut pipe| pipe.write_all(b"\n")).is_ok()
    }
    /// Make the pipe if it is not there, and open the end that atd reads. It writes to it too, so that
    /// it never sees an end.
    pub fn listen(&self) -> io::Result<File> {
        let wake = self.dir.join(WAKE);
        let is_pipe = fs::symlink_metadata(&wake).is_ok_and(|status| status.file_type().is_fifo());
        if !is_pipe {
            let _ = fs::remove_file(&wake);
            bu_sys::make_node(&wake, bu_sys::S_IFIFO | 0o600, 0)?;
        }
        match self.is_private {
            true => fs::set_permissions(&wake, fs::Permissions::from_mode(0o620))?,
            false => share(&wake, 0o620)?,
        }
        OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags((bu_sys::OpenFlags::NONBLOCK | bu_sys::OpenFlags::NOFOLLOW) as i32)
            .open(wake)
    }
    /// Remove the numbers that were claimed and never used, and the output of jobs that their
    /// owners removed.
    pub fn sweep(&self) -> io::Result<()> {
        // The folder is read first: a job is there before its output is.
        let names = fs::read_dir(&self.dir)?
            .map(|entry| entry.map(|entry| entry.file_name()))
            .collect::<io::Result<Vec<_>>>()?;
        let outputs: std::collections::BTreeSet<_> = self.jobs()?.iter().map(|job| self.output(job)).collect();
        for name in names {
            let path = self.dir.join(&name);
            if name.as_bytes().ends_with(b".out") && name.as_bytes()[0] == b'.' && !outputs.contains(&path) {
                gone(fs::remove_file(&path))?;
            }
            if is_claim(&name) {
                let made = fs::symlink_metadata(&path).and_then(|status| status.modified());
                if made.is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|age| age > STALE)) {
                    gone(fs::remove_file(&path))?;
                }
            }
        }
        Ok(())
    }
}

/// To remove what is not there any more is no error.
pub fn gone(done: io::Result<()>) -> io::Result<()> {
    done.or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
}

/// Open a job's file, and make sure that only its owner can have written it.
pub fn open(path: &Path) -> io::Result<(File, u32)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags((bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32)
        .open(path)?;
    let uid = verify(&file)?;
    Ok((file, uid))
}
/// The owner of a job's file, if nobody else can have written it.
pub fn verify(file: &File) -> io::Result<u32> {
    let status = file.metadata()?;
    if status.nlink() == 0 {
        // Its owner took it back meanwhile.
        return Err(io::ErrorKind::NotFound.into());
    }
    let wrong = if !status.is_file() {
        "it is no regular file"
    } else if status.mode() & 0o022 != 0 {
        "others than its owner can write to it"
    } else if status.nlink() > 1 {
        "it has more than one name"
    } else {
        return Ok(status.uid());
    };
    Err(io::Error::new(io::ErrorKind::PermissionDenied, wrong))
}
/// Read a job, or what is to become one.
pub fn bounded(input: impl Read) -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    input.take(LIMIT + 1).read_to_end(&mut text)?;
    if text.len() as u64 > LIMIT {
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, "the job is too large"));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bu-at-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }
    #[test]
    fn numbers_go_on_and_are_never_used_twice() {
        let dir = folder("numbers");
        let spool = Spool::open(Some(dir.as_os_str())).unwrap();
        assert_eq!([(); 2].map(|()| spool.add(b'a', 5, b"x").unwrap()), [1, 2]);
        // The first number after the last one is that of a job, so the next one is free.
        fs::write(dir.join(LAST), "fffff\n").unwrap();
        assert_eq!(spool.add(b'c', 4, b"y").unwrap(), 3);
        // A program that was stopped holds one number and nothing else.
        fs::write(dir.join(".00004"), "").unwrap();
        assert_eq!(spool.add(b'B', 4, b"y").unwrap(), 5);
        let jobs = spool.jobs().unwrap();
        let names: Vec<_> = jobs.iter().map(Entry::name).collect();
        assert_eq!(names, ["c0000300000004", "B0000500000004", "a0000100000005", "a0000200000005"]);
        spool.sweep().unwrap();
        assert!(dir.join(".00004").exists());
        File::open(dir.join(".00004")).unwrap().set_modified(SystemTime::now() - 2 * STALE).unwrap();
        spool.sweep().unwrap();
        assert!(!dir.join(".00004").exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_user_has_a_bound() {
        let dir = folder("bound");
        let spool = Spool::open(Some(dir.as_os_str())).unwrap();
        let add = |most, size| spool.add_within(Some(most), b'a', 5, &vec![b'x'; size]);
        assert_eq!([(); 3].map(|()| add((3, 100), 10).is_ok()), [true; 3]);
        assert_eq!(add((3, 100), 10).unwrap_err().to_string(), "you have 3 jobs, and no more are taken");
        assert_eq!(add((9, 100), 70).unwrap(), 4);
        assert!(add((9, 100), 1).unwrap_err().to_string().starts_with("your jobs would have more than"));
        // What was refused leaves nothing, and what a stopped at left counts too.
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 5);
        File::create(dir.join(".00009")).unwrap().set_len(50).unwrap();
        assert!(add((9, 200), 60).is_err() && add((9, 200), 50).is_ok());
        // However many run at once, together they do not go over it.
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| (0..5).for_each(|_| drop(add((12, 1000), 1))));
            }
        });
        assert!(spool.jobs().unwrap().len() < 12);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn the_file_of_a_job_tells_how_far_it_is() {
        let dir = folder("state");
        let spool = Spool::open(Some(dir.as_os_str())).unwrap();
        spool.add(b'c', 5, b"x").unwrap();
        let job = spool.jobs().unwrap().remove(0);
        assert_eq!((job.state, job.shown_queue()), (State::Waiting, b'c'));
        let (file, _) = open(&spool.path(&job)).unwrap();
        for state in [State::Started, State::Ended, State::Waiting] {
            state.write(&file).unwrap();
            assert_eq!((State::read(&file).unwrap(), spool.jobs().unwrap()[0].state), (state, state));
        }
        // Its output goes once the job is gone, and not before.
        fs::write(spool.output(&job), "out").unwrap();
        spool.sweep().unwrap();
        assert!(spool.output(&job).exists());
        fs::remove_file(spool.path(&job)).unwrap();
        spool.sweep().unwrap();
        assert!(!spool.output(&job).exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn many_at_once_get_numbers_of_their_own() {
        let dir = folder("many");
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let spool = Spool::open(Some(dir.as_os_str())).unwrap();
                    for _ in 0..20 {
                        spool.add(b'a', 1, b"x").unwrap();
                    }
                });
            }
        });
        let jobs = Spool::open(Some(dir.as_os_str())).unwrap().jobs().unwrap();
        let mut numbers: Vec<_> = jobs.iter().map(|job| job.number).collect();
        numbers.dedup();
        assert_eq!(numbers.len(), 160);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn a_file_that_others_can_have_written_is_no_job() {
        let dir = folder("written");
        let path = dir.join("a0000100000001");
        fs::write(&path, "x").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(open(&path).is_ok());
        fs::hard_link(&path, dir.join("other")).unwrap();
        assert_eq!(open(&path).unwrap_err().to_string(), "it has more than one name");
        fs::remove_file(dir.join("other")).unwrap();
        for mode in [0o720, 0o702] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            assert!(open(&path).is_err());
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&path, dir.join("link")).unwrap();
        assert!(open(&dir.join("link")).is_err());
        assert_eq!(open(&dir).unwrap_err().to_string(), "it is no regular file");
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn the_lists_of_users() {
        let dir = folder("lists");
        let (allow, deny) = (dir.join("allow"), dir.join("deny"));
        // Without a list only root may.
        assert!(!listed(b"ann", &allow, &deny));
        fs::write(&deny, "ben\n").unwrap();
        assert!(listed(b"ann", &allow, &deny) && !listed(b"ben", &allow, &deny));
        fs::write(&allow, " ben \nann2\n").unwrap();
        assert!(!listed(b"ann", &allow, &deny) && listed(b"ben", &allow, &deny));
        fs::remove_file(&allow).unwrap();
        fs::create_dir(&allow).unwrap();
        assert!(!listed(b"ann", &allow, &deny));
        fs::remove_dir_all(dir).unwrap();
    }
}
