//! -b, -e, and +e: file systems that may not answer. Nothing asks for the attributes of a
//! file on one, so what shows of it is only what proc(5) says.
use crate::{
    options::refuse,
    table::{remote, Mounts},
};
use bu_holds::{escaped, File, Place};
use bu_mount::Mount;
use bu_proc::Proc;
use std::{
    cell::RefCell,
    ffi::OsStr,
    fs::{self, Metadata},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

/// The mount point that -e or +e names, and the device of what is mounted there.
pub struct Dir {
    path: PathBuf,
    sign: char,
    device: Option<(u64, u64)>,
}
pub struct Spared {
    dirs: Vec<Dir>,
    /// -b: ask nothing of a file system that could be slow to answer.
    pub careful: bool,
    /// What this process sees mounted.
    pub mounts: Mounts,
    /// How long a server may take to answer, or None to wait for as long as it takes.
    pub limit: Option<Duration>,
    /// The mounts that did not answer in that time. Nothing asks them again.
    lost: RefCell<Vec<Lost>>,
}
/// The seconds of -S when it names none.
pub const LIMIT: u64 = 15;
struct Lost {
    mount: Option<Mount>,
    /// The file, and the number of its mount if no table has that.
    path: PathBuf,
    id: Option<u64>,
    /// Whether the user knows.
    told: bool,
}
impl Default for Spared {
    fn default() -> Self {
        Self {
            dirs: Vec::new(),
            careful: false,
            mounts: Mounts::default(),
            limit: Some(Duration::from_secs(LIMIT)),
            lost: RefCell::default(),
        }
    }
}
pub fn unavailable() -> io::Error {
    io::Error::other("Resource temporarily unavailable")
}
fn parts(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let parts = path.components().rev();
    parts
        .filter(|part| matches!(part, Component::Normal(_) | Component::ParentDir))
        .map(|part| part.as_os_str().into())
}
impl Spared {
    pub fn add(&mut self, p: &Proc, raw: &[u8], sign: char) -> io::Result<()> {
        let shown = String::from_utf8_lossy(&escaped(raw)).into_owned();
        if !raw.starts_with(b"/") {
            return refuse(format!(
                "-e not followed by a file system path: \"{shown}\""
            ));
        }
        if p.native() {
            return refuse("-e is not supported on this system");
        }
        let path = Path::new(OsStr::from_bytes(raw));
        self.mounts = Mounts::read(p, None);
        let Some(mount) = self.mounts.on(path) else {
            return refuse(format!("\"-e {shown}\" is not a mounted file system."));
        };
        self.dirs.push(Dir {
            // Components leave out a slash at the end.
            path: path.components().collect(),
            sign,
            device: mount.device,
        });
        Ok(())
    }
    /// The option that spares a path: the last one that is above it.
    pub fn by(&self, path: &Path) -> Option<&Dir> {
        self.dirs
            .iter()
            .rev()
            .find(|dir| path.starts_with(&dir.path))
    }
    pub fn any(&self) -> bool {
        self.careful || !self.dirs.is_empty() || !self.lost.borrow().is_empty()
    }
    /// Whether to ask nothing of a mount. A file system can be mounted elsewhere too, and in
    /// a container it has another path.
    pub fn silent(&self, mount: &Mount) -> bool {
        let named = |dir: &Dir| dir.device.is_some() && dir.device == mount.device;
        let lost = |lost: &Lost| {
            lost.mount.as_ref().is_some_and(|m| match m.device {
                Some(device) => mount.device == Some(device),
                None => mount.target == m.target,
            })
        };
        self.careful && remote(mount)
            || self.dirs.iter().any(named)
            || self.lost.borrow().iter().any(lost)
    }
    /// Whether a file is on a mount that no table has and that did not answer.
    pub fn lost(&self, place: &Place) -> bool {
        let same = |lost: &Lost| match place.mount {
            Some(_) => lost.id == place.mount,
            None => lost.mount.is_none() && lost.path == place.path,
        };
        self.lost.borrow().iter().any(same)
    }
    /// The attributes of a file whose server may not answer, within the limit, from
    /// fs::metadata or its like.
    pub fn ask(
        &self,
        stat: fn(PathBuf) -> io::Result<Metadata>,
        at: &Path,
        mount: Option<&Mount>,
        place: &Place,
    ) -> io::Result<Metadata> {
        // -b waits for nothing but the one question that it cannot do without.
        let limit = self.limit.map(|limit| match self.careful {
            true => limit.min(Duration::from_secs(2)),
            false => limit,
        });
        let Some(limit) = limit else {
            return stat(at.into());
        };
        // A thread that waits in the kernel ends with the process.
        let (answer, wait) = mpsc::channel();
        let at = at.to_owned();
        let ask = move || answer.send(stat(at));
        std::thread::Builder::new().spawn(ask)?;
        wait.recv_timeout(limit).unwrap_or_else(|_| {
            self.lost.borrow_mut().push(Lost {
                id: place.mount.filter(|_| mount.is_none()),
                mount: mount.cloned(),
                path: place.path.into(),
                told: false,
            });
            Err(io::Error::other(format!(
                "no answer in {} seconds",
                limit.as_secs()
            )))
        })
    }
    /// Name the mounts that did not answer, each once.
    pub fn warn(&self, wanted: bool, err: &mut dyn Write) -> io::Result<()> {
        for lost in self.lost.borrow_mut().iter_mut().filter(|lost| !lost.told) {
            lost.told = true;
            if wanted {
                let mount = lost.mount.as_ref().map(|m| m.target.as_bytes());
                let path = mount.unwrap_or(lost.path.as_os_str().as_bytes());
                err.write_all(b"lsof: WARNING: no answer from the file system of ")?;
                err.write_all(&escaped(path))?;
                writeln!(err)?;
            }
        }
        Ok(())
    }
    fn blocks(&self, path: &Path) -> bool {
        self.by(path).is_some() || self.mounts.has(path, &|mount| self.silent(mount))
    }
    /// stat(2), or an error if the path leads through a file system to spare.
    pub fn stat(&self, path: &Path) -> io::Result<Metadata> {
        self.timed(fs::metadata, &self.follow(path, true)?)
    }
    /// The attributes of a link itself.
    pub fn lstat(&self, path: &Path) -> io::Result<Metadata> {
        self.timed(fs::symlink_metadata, path)
    }
    fn timed(
        &self,
        stat: fn(PathBuf) -> io::Result<Metadata>,
        path: &Path,
    ) -> io::Result<Metadata> {
        match self.mounts.any(&remote) {
            true => {
                let mount = self.mounts.over(path).filter(|m| remote(m));
                let place = Place {
                    path,
                    mount: None,
                    device: None,
                };
                self.ask(stat, path, mount, &place)
            }
            false => stat(path.into()),
        }
    }
    /// Whether the name itself can be looked at, without the file that a link leads to.
    pub fn reach(&self, path: &Path) -> io::Result<()> {
        self.follow(path, false).map(drop)
    }
    /// Follow the links of a path one at a time, so that the kernel never does so into a
    /// file system to spare.
    fn follow(&self, path: &Path, last: bool) -> io::Result<PathBuf> {
        if !self.any() {
            return Ok(path.into());
        }
        const LINKS: usize = 40;
        let path = std::path::absolute(path)?;
        let mut ahead: Vec<PathBuf> = parts(&path).collect();
        // The way there, which the kernel gets, and the name of where it leads. Below a link
        // such as /proc/1/cwd, only the way leads to the directory itself.
        let (mut way, mut name) = (PathBuf::from("/"), PathBuf::from("/"));
        let mut links = 0;
        // Whether a link of proc(5) has been followed, which leads to a file by itself and
        // not by its text. Those after it are ordinary.
        let mut inside = false;
        while let Some(part) = ahead.pop() {
            if part.as_os_str() == ".." {
                way.push(part);
                name.pop();
                continue;
            }
            let link = way.join(&part);
            name.push(part);
            if self.blocks(&name) {
                return Err(unavailable());
            }
            if ahead.is_empty() && !last {
                return Ok(link);
            }
            if !fs::symlink_metadata(&link)?.is_symlink() {
                way = link;
                continue;
            }
            links += 1;
            if links > LINKS {
                return Err(io::Error::from_raw_os_error(bu_sys::errno::ELOOP));
            }
            let text = fs::read_link(&link)?;
            let kind = text.as_os_str().as_bytes().contains(&b':');
            if !inside && link.starts_with("/proc") && (text.is_absolute() || kind) {
                (way, inside) = (link, true);
                if text.is_absolute() {
                    name = text;
                    if self.blocks(&name) {
                        return Err(unavailable());
                    }
                }
                continue;
            }
            if text.is_absolute() {
                (way, name) = (PathBuf::from("/"), PathBuf::from("/"));
                inside = false;
            } else {
                name.pop();
            }
            ahead.extend(parts(&text));
        }
        Ok(way)
    }
    /// Mark a file that nothing was asked about. Returns what its name gains.
    pub fn mark(&self, file: &mut File) -> Vec<u8> {
        file.kind = match file.fd.as_str() {
            "cwd" => "UNKNcwd",
            "rtd" => "UNKNrtd",
            "txt" => "UNKNtxt",
            "mem" => "UNKNmem",
            "DEL" => "UNKNdel",
            _ => "UNKNfd",
        };
        if file.kind == "UNKNfd" {
            // The access mode and the inode are left out, as in other versions.
            file.fd
                .truncate(file.fd.trim_end_matches(['r', 'w', 'u']).len());
            file.inode = None;
        }
        let device = |dir: &&Dir| dir.device.is_some() && dir.device == file.system;
        let dir = self.by(&file.path).or(self.dirs.iter().rev().find(device));
        let Some(dir) = dir else {
            let option = if self.careful { " (-b)" } else { " (-S)" };
            return option.into();
        };
        let path = escaped(dir.path.as_os_str().as_bytes());
        [format!(" ({}e ", dir.sign).as_bytes(), &path, b")"].concat()
    }
}
