//! Questions to file systems that may not answer: those of a server that is away, and of a
//! program that serves its own files.
use super::{
    mounts::{remote, Both, Mounts},
    Place,
};
use bu_mount::Mount;
use std::{
    cell::RefCell,
    fs::Metadata,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

/// fs::metadata, or its like.
pub type Stat = fn(PathBuf) -> io::Result<Metadata>;
/// The seconds that a server has to answer when nobody says how many.
pub const LIMIT: u64 = 15;
/// How long to wait where nothing says that a file is on a server.
const UNKNOWN: Duration = Duration::from_secs(2);
/// A thread that asks, because a question can wait in the kernel without an end. The thread
/// ends with the process.
struct Asker {
    questions: Sender<(Stat, PathBuf)>,
    answers: Receiver<io::Result<Metadata>>,
}
impl Asker {
    fn start() -> io::Result<Self> {
        let (questions, asked) = mpsc::channel::<(Stat, PathBuf)>();
        let (answer, answers) = mpsc::channel();
        let ask = move || {
            for (stat, at) in asked {
                if answer.send(stat(at)).is_err() {
                    break;
                }
            }
        };
        std::thread::Builder::new().spawn(ask)?;
        Ok(Self { questions, answers })
    }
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
    /// Whether a server has a file system that is in no table here, `Mounts::strays`.
    pub strays: bool,
    asker: RefCell<Option<Asker>>,
    /// The mounts that did not answer in that time. Nothing asks them again.
    lost: RefCell<Vec<Lost>>,
}
impl Default for Patience {
    fn default() -> Self {
        Self {
            limit: Some(Duration::from_secs(LIMIT)),
            strays: false,
            asker: RefCell::default(),
            lost: RefCell::default(),
        }
    }
}
impl Patience {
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
    /// The attributes of a file whose server may not answer, within the limit.
    pub fn ask(&self, stat: Stat, mount: Option<&Mount>, place: &Place) -> io::Result<Metadata> {
        self.ask_for(self.limit, stat, mount, place)
    }
    fn ask_for(
        &self,
        limit: Option<Duration>,
        stat: Stat,
        mount: Option<&Mount>,
        place: &Place,
    ) -> io::Result<Metadata> {
        let Some(limit) = limit else {
            return stat(place.at.into());
        };
        let mut asker = self.asker.borrow_mut();
        let current = match &*asker {
            Some(current) => current,
            None => asker.insert(Asker::start()?),
        };
        let sent = current.questions.send((stat, place.at.into()));
        sent.map_err(|_| io::Error::other("the thread that asks has ended"))?;
        current.answers.recv_timeout(limit).unwrap_or_else(|_| {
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
    /// The attributes of a name, which may lead to a server where one is mounted.
    pub fn name(&self, stat: Stat, path: &Path, mounts: &Mounts) -> io::Result<Metadata> {
        if !mounts.any(&remote) {
            return stat(path.into());
        }
        let whole = std::path::absolute(path).unwrap_or_else(|_| path.into());
        let mount = mounts.over(&whole).filter(|m| remote(m));
        let place = Place {
            path,
            at: path,
            mount: None,
            device: None,
        };
        self.ask(stat, mount, &place)
    }
    /// The attributes of a file that a process uses.
    pub fn file(&self, place: &Place, mounts: &Both) -> Option<Metadata> {
        let mount = mounts.find(place, &remote);
        // Only a descriptor says which mount it is on. A working directory on one that was
        // detached has a name that leads nowhere, or by chance to another file.
        let unsure = || match place.mount {
            _ if mounts.native || !place.path.is_absolute() => false,
            Some(_) => mounts.foreign(place),
            None if self.strays => true,
            // The name can lead elsewhere from here, through a link even to a server.
            None if mounts.apart() && mounts.own.any(&remote) => true,
            None => std::fs::symlink_metadata(place.path).is_err(),
        };
        if mount.is_none() && !unsure() {
            return std::fs::metadata(place.at).ok();
        }
        // Each of these costs the wait again, as no number says that they are on one mount.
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
        let slow: Stat = |path| {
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
