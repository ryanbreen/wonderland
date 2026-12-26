//! Questions to file systems that may not answer: those of a server that is away, and of a
//! program that serves its own files.
use super::{
    mounts::{self, plain, remote, Both, Mounts},
    Id, Place,
};
use bu_mount::Mount;
use bu_proc::Proc;
use bu_sys::{accounts::session::close_from, privilege::set_death_signal, shell, signal::SIGKILL};
use std::{
    cell::RefCell,
    fs::Metadata,
    io::{self, PipeWriter, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        process::{parent_id, ExitStatusExt},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Sender},
        Mutex, PoisonError,
    },
    time::Duration,
};

/// fs::metadata, or its like.
pub type Ask<T> = fn(PathBuf) -> io::Result<T>;
/// The seconds that a server has to answer when nobody says how many.
pub const LIMIT: u64 = 15;
/// How long to wait where nothing says that a file is on a server.
const UNKNOWN: Duration = Duration::from_secs(2);
/// A thread that asks, because a question can wait in the kernel without an end. The thread
/// ends with the process.
type Asker = Sender<Box<dyn FnOnce() + Send>>;
fn asker() -> io::Result<Asker> {
    let (questions, asked) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
    let ask = move || asked.into_iter().for_each(|question| question());
    std::thread::Builder::new().spawn(ask)?;
    Ok(questions)
}
/// The process that waits for this one in `part`.
static WAITING: AtomicU32 = AtomicU32::new(0);
/// Whether a question had no answer in time, so that this process may not end.
static STUCK: AtomicBool = AtomicBool::new(false);
/// Whether a process only waits for this one to have its answer.
pub fn waits(pid: u32) -> bool {
    pid != 0 && pid == WAITING.load(Ordering::Relaxed)
}
/// Where a child says how the work ended, if one does it.
static END: Mutex<Option<PipeWriter>> = Mutex::new(None);
/// Leave the rest of the work to a child. The kernel does not end a process with a question that
/// a program behind FUSE took and never answers, but this one ends as soon as the work is done.
/// It is called while there is one thread, and what this process has not written yet is the
/// child's to write.
fn part() {
    let mut end = END.lock().unwrap_or_else(PoisonError::into_inner);
    if end.is_some() {
        return;
    }
    let Ok((mut done, tell)) = io::pipe() else {
        return;
    };
    match shell::fork() {
        Err(_) => (),
        Ok(shell::Fork::Child) => {
            drop(done);
            WAITING.store(parent_id(), Ordering::Relaxed);
            // What ends the one that everybody sees ends the work too.
            let _ = set_death_signal(SIGKILL);
            *end = Some(tell);
        }
        Ok(shell::Fork::Parent(child)) => {
            drop(tell);
            // The status, and whether a question still waits in the kernel.
            let mut told = [0; 2];
            let end = done.read_exact(&mut told);
            if let (Ok(()), [status, 1]) = (&end, told) {
                std::process::exit(status.into());
            }
            // The child is at its end, and nobody else may be there to collect it.
            let last = shell::wait(child, true, false).ok().flatten();
            // A signal ended it, such as SIGPIPE, if it said nothing.
            let signal = last.and_then(|(_, end)| end.signal());
            std::process::exit(match end {
                Ok(()) => told[0].into(),
                Err(_) => signal.map_or(1, |signal| 128 + signal),
            });
        }
    }
}
/// The exit status of a program at the end of its work, wherever that was done.
pub fn finish(status: u8) -> std::process::ExitCode {
    let mut end = END.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(mut tell) = end.take() {
        let _ = tell.write_all(&[status, STUCK.load(Ordering::Relaxed).into()]);
        drop(tell);
        // Whoever reads the output waits until nobody has it open.
        let _ = close_from(0);
    }
    status.into()
}
struct Lost {
    mount: Option<Mount>,
    /// The file, and the number of its mount if no table has that.
    path: PathBuf,
    at: PathBuf,
    id: Option<u64>,
    /// Whether the user knows.
    told: bool,
}
pub struct Patience {
    /// How long a server may take to answer, or None to wait for as long as it takes.
    pub limit: Option<Duration>,
    /// Whether NFS and FUSE have a file system that is in no table here, `Mounts::strays`.
    strays: [bool; 2],
    /// Whether the kernel says what file and mount a name leads to without asking FUSE.
    #[cfg(target_os = "linux")]
    knows: bool,
    /// Whether a server but one of FUSE has a file system in the table of this process.
    #[cfg(target_os = "linux")]
    served: bool,
    /// Whether FUSE could have one without a word about it, `Mounts::untold`.
    untold: bool,
    /// Whether a child is to ask.
    apart: bool,
    asker: RefCell<Option<Asker>>,
    /// The mounts that did not answer in that time. Nothing asks them again.
    lost: RefCell<Vec<Lost>>,
}
impl Default for Patience {
    fn default() -> Self {
        Self {
            limit: Some(Duration::from_secs(LIMIT)),
            strays: [false; 2],
            #[cfg(target_os = "linux")]
            knows: false,
            #[cfg(target_os = "linux")]
            served: true,
            untold: false,
            apart: false,
            asker: RefCell::default(),
            lost: RefCell::default(),
        }
    }
}
impl Patience {
    /// Let a child ask, so that a question without an answer does not keep this process.
    pub fn leave(&mut self, p: &Proc) {
        self.apart = !p.native() && p.procfs() == Path::new("/proc");
    }
    /// Learn from the mounts of this process what they do not have.
    pub fn look(&mut self, p: &Proc, mounts: &Mounts) {
        self.leave(p);
        (self.strays, self.untold) = (mounts.strays(p), mounts.untold(p));
        #[cfg(target_os = "linux")]
        {
            self.served = mounts.any(&mounts::served);
            let live = p.procfs() == Path::new("/proc");
            self.knows = live && matches!(bu_sys::known(Path::new("/")), Ok(Some(_)));
        }
    }
    #[cfg(target_os = "linux")]
    fn serves(&self, mounts: &Both) -> bool {
        self.served || mounts.theirs.any(&mounts::served)
    }
    /// Whether `bu_sys::known` can tell of a file at once, as it can where no server but one of
    /// FUSE could have the file.
    #[cfg(target_os = "linux")]
    fn direct(&self, place: &Place, mounts: &Both) -> bool {
        if !self.knows || self.strays[0] {
            return false;
        }
        if !self.serves(mounts) || !place.path.is_absolute() {
            return true;
        }
        // `plain` asks about each part of the path, and a program behind FUSE may not answer.
        let above = |mount: &Mount| place.path.starts_with(&mount.target) && remote(mount);
        let apart = mounts.apart() && self.served;
        !apart && !mounts.any(&above) && plain(place.path)
    }
    /// What the kernel knows of the file that a link of proc(5) leads to, such as "42/cwd", and
    /// whether it is a socket. It is Some(None) if this process may not know or there is none,
    /// and None if that needs a longer look.
    #[cfg(target_os = "linux")]
    pub(super) fn quick(&self, p: &Proc, link: &str, mounts: &Both) -> Option<Option<(Id, bool)>> {
        const TYPE: u32 = 0o170_000;
        const SOCKET: u32 = 0o140_000;
        let at = p.procfs().join(link);
        let nothing = |e: &io::Error| {
            use io::ErrorKind::{NotFound, PermissionDenied};
            const ESRCH: i32 = 3;
            matches!(e.kind(), NotFound | PermissionDenied) || e.raw_os_error() == Some(ESRCH)
        };
        let path = match self.serves(mounts) {
            true => match p.read_link(link) {
                Ok(path) => path,
                Err(e) => return nothing(&e).then_some(None),
            },
            false => PathBuf::new(),
        };
        let place = Place {
            path: &path,
            at: &at,
            mount: None,
            device: None,
        };
        if !self.direct(&place, mounts) {
            return None;
        }
        match bu_sys::known(&at) {
            Ok(known) => known.map(|file| {
                let (device, inode) = (file.device, file.inode);
                Some((Id { device, inode }, file.mode & TYPE == SOCKET))
            }),
            Err(e) => nothing(&e).then_some(None),
        }
    }
    #[cfg(not(target_os = "linux"))]
    pub(super) fn quick(&self, _: &Proc, _: &str, _: &Both) -> Option<Option<(Id, bool)>> {
        None
    }
    /// Whether a mount did not answer.
    pub fn any(&self) -> bool {
        !self.lost.borrow().is_empty()
    }
    /// Whether a mount did not answer, here or where else it is mounted.
    pub fn silent(&self, mount: &Mount) -> bool {
        let same = |lost: &Lost| {
            lost.mount.as_ref().is_some_and(|m| match m.device {
                Some(device) => mount.device == Some(device),
                None => mount.target == m.target,
            })
        };
        self.lost.borrow().iter().any(same)
    }
    /// Whether a file is on a mount that no table has and that did not answer.
    pub fn lost(&self, place: &Place) -> bool {
        let same = |lost: &Lost| match place.mount {
            Some(_) => lost.id == place.mount,
            None => lost.mount.is_none() && lost.at == place.at,
        };
        self.lost.borrow().iter().any(same)
    }
    /// The attributes of a file whose server may not answer, or the like, within the limit.
    pub fn ask<T: Send + 'static>(
        &self,
        ask: Ask<T>,
        mount: Option<&Mount>,
        place: &Place,
    ) -> io::Result<T> {
        self.ask_for(self.limit, ask, mount, place)
    }
    fn ask_for<T: Send + 'static>(
        &self,
        limit: Option<Duration>,
        ask: Ask<T>,
        mount: Option<&Mount>,
        place: &Place,
    ) -> io::Result<T> {
        let at = PathBuf::from(place.at);
        let Some(limit) = limit else {
            return ask(at);
        };
        let mut asker = self.asker.borrow_mut();
        let current = match &*asker {
            Some(current) => current,
            None => {
                if self.apart {
                    part();
                }
                asker.insert(self::asker()?)
            }
        };
        // An answer that comes too late has nobody to go to.
        let (answer, answers) = mpsc::channel();
        let sent = current.send(Box::new(move || drop(answer.send(ask(at)))));
        sent.map_err(|_| io::Error::other("the thread that asks has ended"))?;
        answers.recv_timeout(limit).unwrap_or_else(|_| {
            STUCK.store(true, Ordering::Relaxed);
            // It still waits for this answer, so the next question needs another one.
            *asker = None;
            self.lost.borrow_mut().push(Lost {
                id: place.mount.filter(|_| mount.is_none()),
                mount: mount.cloned(),
                path: place.path.into(),
                at: place.at.into(),
                told: false,
            });
            let seconds = limit.as_secs();
            Err(io::Error::other(format!("no answer in {seconds} seconds")))
        })
    }
    /// The attributes of a name, or the like, which may lead to a server where one is mounted.
    pub fn name<T: Send + 'static>(
        &self,
        ask: Ask<T>,
        path: &Path,
        mounts: &Mounts,
    ) -> io::Result<T> {
        if !mounts.any(&remote) {
            return ask(path.into());
        }
        let whole = std::path::absolute(path).unwrap_or_else(|_| path.into());
        let mount = mounts.over(&whole).filter(|m| remote(m));
        let place = Place {
            path,
            at: path,
            mount: None,
            device: None,
        };
        self.ask(ask, mount, &place)
    }
    /// Whether a file of which only the name is known could be on a server that the name does
    /// not tell: what is mounted over a file can have its name, and one on a mount that was
    /// detached has a name that leads nowhere or, by chance, to another file.
    fn wary(&self, place: &Place, mounts: &Both) -> bool {
        // Few mounts are above a file, so the types of the others need no look.
        let below = |mount: &Mount| place.path.starts_with(&mount.target) && remote(mount);
        self.strays != [false; 2]
            || mounts.any(&below)
            // The name can lead elsewhere from here, through a link even to a server.
            || mounts.apart() && mounts.own.any(&remote)
    }
    /// The number of the mount that a file is on which a process uses without a descriptor, as
    /// it does its working directory, where that could be on a server.
    pub fn number(&self, place: &Place, mounts: &Both) -> Option<u64> {
        // Without a server there is nothing to be careful about.
        let alone = !self.untold && self.strays == [false; 2] && !mounts.any(&remote);
        if mounts.native || alone {
            return None;
        }
        #[cfg(target_os = "linux")]
        if self.direct(place, mounts) {
            return Some(bu_sys::known(place.at).ok()??.mount);
        }
        if !self.wary(place, mounts) {
            if self.untold {
                // FUSE has no part in this question, and NFS has told of its file systems.
                return mounts::number(place.at.into()).ok()?;
            }
            if plain(place.path) {
                return None;
            }
        }
        let mount = mounts.find(place, &remote);
        if mount.is_some_and(|mount| self.silent(mount)) {
            return None;
        }
        // Each of these costs the wait again, as nothing says that they are on one mount.
        let limit = self.limit.map(|limit| limit.min(UNKNOWN));
        self.ask_for(limit, mounts::number, mount, place).ok()?
    }
    /// What `ask` says at a place that may be on a server.
    pub fn within<T: Send + 'static>(
        &self,
        ask: Ask<T>,
        place: &Place,
        mounts: &Both,
    ) -> io::Result<T> {
        if self.strays == [false; 2] && !self.untold && !mounts.any(&remote) {
            return ask(place.at.into());
        }
        let mount = mounts.find(place, &remote);
        let limit = match mount {
            None => self.limit.map(|limit| limit.min(UNKNOWN)),
            Some(_) => self.limit,
        };
        self.ask_for(limit, ask, mount, place)
    }
    /// The attributes of a file that a process uses.
    pub fn file(&self, place: &Place, mounts: &Both) -> Option<Metadata> {
        let mount = mounts.find(place, &remote);
        let unsure = || match place.mount {
            _ if mounts.native => false,
            Some(_) => mounts.foreign(place),
            None => self.wary(place, mounts),
        };
        if mount.is_none() && !unsure() {
            return std::fs::metadata(place.at).ok();
        }
        let limit = match mount {
            None if place.mount.is_none() => self.limit.map(|limit| limit.min(UNKNOWN)),
            _ => self.limit,
        };
        self.ask_for(limit, std::fs::metadata, mount, place).ok()
    }
    /// Name the mounts that did not answer, each once.
    pub fn warn(&self, program: &str, wanted: bool, err: &mut dyn Write) -> io::Result<()> {
        for lost in self.lost.borrow_mut().iter_mut().filter(|lost| !lost.told) {
            lost.told = true;
            if wanted {
                let mount = lost.mount.as_ref().map(|m| m.target.as_bytes());
                let path = mount.unwrap_or(lost.path.as_os_str().as_bytes());
                write!(
                    err,
                    "{program}: WARNING: no answer from the file system of "
                )?;
                err.write_all(&super::escaped(path))?;
                writeln!(err)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The times and the messages of the limit, with a file system that takes too long.
    #[test]
    fn a_file_system_that_does_not_answer() {
        let mount = Mount {
            target: "/far".into(),
            ..Default::default()
        };
        let place = Place {
            path: Path::new("/far/file"),
            at: Path::new("/far/file"),
            mount: Some(7),
            device: None,
        };
        let patience = Patience {
            limit: Some(Duration::from_millis(1)),
            ..Default::default()
        };
        let slow: Ask<Metadata> = |path| {
            std::thread::sleep(Duration::from_secs(60));
            std::fs::metadata(path)
        };
        let ask = |mount| patience.ask(slow, mount, &place);
        assert!(!patience.silent(&mount) && !patience.lost(&place));
        assert!(ask(Some(&mount)).is_err());
        assert!(patience.silent(&mount) && patience.any() && !patience.lost(&place));
        assert!(ask(None).is_err());
        assert!(patience.lost(&place));
        let mut err = Vec::new();
        for _ in 0..2 {
            patience.warn("lsof", true, &mut err).unwrap();
        }
        let text = "lsof: WARNING: no answer from the file system of /far";
        let want = format!("{text}\n{text}/file\n");
        assert_eq!(String::from_utf8(err).unwrap(), want);
    }

    /// A local file system is mounted over the one of a server, where a process still is.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_covered_server() {
        let here = std::env::temp_dir();
        let number = mounts::number(here.clone()).unwrap().unwrap();
        let rows = format!(
            "1 0 0:1 / / rw - ext4 a rw\n{number} 1 0:99 / /far rw - nfs4 s:/ rw\n\
             {} {number} 0:3 / /far rw - ext4 b rw\n",
            number + 1
        );
        let own = Mounts(bu_mount::parse(rows.as_bytes(), true).unwrap());
        let mounts = Both {
            theirs: Default::default(),
            own: &own,
            native: false,
        };
        let place = |path, mount| Place {
            path: Path::new(path),
            at: &here,
            mount,
            device: None,
        };
        let patience = Patience::default();
        // The name is that of the local one.
        assert!(mounts.find(&place("/far", None), &remote).is_none());
        assert_eq!(patience.number(&place("/far", None), &mounts), Some(number));
        assert!(mounts.find(&place("/far", Some(number)), &remote).is_some());
        assert_eq!(patience.number(&place("/", None), &mounts), None);
    }

    /// With a server mounted anywhere, nothing asks about a path on FUSE without a limit.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_path_on_fuse_beside_a_server() {
        let folder = std::env::temp_dir().canonicalize().unwrap();
        let there = folder.to_str().unwrap();
        let patience = Patience {
            knows: true,
            ..Default::default()
        };
        for (kind, expected) in [("ext4", true), ("fuse.sshfs", false), ("nfs4", false)] {
            let rows = format!(
                "1 0 0:1 / / rw - ext4 a rw\n2 1 0:2 / /far rw - 9p b rw\n\
                 3 1 0:3 / {there} rw - {kind} c rw\n"
            );
            let own = Mounts(bu_mount::parse(rows.as_bytes(), true).unwrap());
            let mounts = Both {
                theirs: Default::default(),
                own: &own,
                native: false,
            };
            let place = Place {
                path: &folder,
                at: &folder,
                mount: None,
                device: None,
            };
            assert_eq!(patience.direct(&place, &mounts), expected, "{kind}");
        }
    }

    /// The question after one without an answer gets its own answer.
    #[test]
    fn answers_belong_to_their_questions() {
        let patience = Patience {
            limit: Some(Duration::from_secs(10)),
            ..Default::default()
        };
        let ask = |at: &str| {
            let place = Place {
                path: Path::new(at),
                at: Path::new(at),
                mount: None,
                device: None,
            };
            patience.ask(std::fs::metadata, None, &place)
        };
        for _ in 0..2 {
            assert!(ask("/").unwrap().is_dir());
            assert!(ask("/nothing/here").is_err());
        }
    }
}
