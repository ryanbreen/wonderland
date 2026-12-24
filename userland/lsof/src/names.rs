//! The files, file systems, and directories to look for, by identity rather than name: an
//! object may be open under an alias.
use crate::{options::refuse, spared::Spared};
use bu_holds::{escaped, File, Id};
use bu_proc::Proc;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

/// One name to find, and whether something has it open.
struct Target {
    path: PathBuf,
    system: bool,
    found: bool,
}
#[derive(Default)]
pub struct Names {
    targets: Vec<Target>,
    objects: HashMap<Id, Vec<usize>>,
    devices: HashMap<(u64, u64), Vec<usize>>,
    /// -b: ask nothing that a file system could be slow to answer.
    pub careful: bool,
    pub spared: Spared,
}
/// How far to look below a directory.
pub struct Walk {
    pub all: bool,
    pub mounts: bool,
    pub links: bool,
}
fn warn(err: &mut dyn Write, path: &Path, error: &io::Error) -> io::Result<()> {
    write!(err, "lsof: WARNING: can't stat(")?;
    err.write_all(&escaped(path.as_os_str().as_bytes()))?;
    writeln!(err, "): {}", bu_diag::file_error(error))
}
fn shown(path: &Path) -> String {
    String::from_utf8_lossy(&escaped(path.as_os_str().as_bytes())).into_owned()
}
/// The table of mounted file systems.
pub fn mounts(p: &Proc) -> io::Result<Vec<bu_sys::Mount>> {
    // The live macOS system has no proc(5) table; a fixture root does.
    if p.native() {
        return bu_sys::mounts();
    }
    bu_sys::Mount::parse(&fs::read(p.procfs().join("mounts"))?)
}
fn unavailable() -> io::Error {
    io::Error::other("Resource temporarily unavailable")
}
impl Names {
    /// stat(2), unless the file system is not to be asked.
    fn stat(&self, path: &Path) -> io::Result<fs::Metadata> {
        if self.careful || self.spared.by(&std::path::absolute(path)?).is_some() {
            return Err(unavailable());
        }
        fs::metadata(path)
    }
    pub fn given(&self) -> bool {
        !self.targets.is_empty()
    }
    fn target(&mut self, path: &Path, system: bool) -> usize {
        self.targets.push(Target {
            path: path.to_owned(),
            system,
            found: false,
        });
        self.targets.len() - 1
    }
    /// An operand. `kind` is Some(false) to take it as a plain file, even where a file
    /// system is mounted, and Some(true) to refuse anything but a file system. Returns
    /// whether there is such a name.
    pub fn name(
        &mut self,
        p: &Proc,
        path: &Path,
        kind: Option<bool>,
        err: &mut dyn Write,
    ) -> io::Result<bool> {
        let meta = match self.stat(path) {
            Ok(meta) => meta,
            Err(e) => {
                // A name that is not there is one that no open file matches.
                self.target(path, false);
                write!(err, "lsof: status error on ")?;
                err.write_all(&escaped(path.as_os_str().as_bytes()))?;
                writeln!(err, ": {}", bu_diag::file_error(&e))?;
                return Ok(false);
            }
        };
        let id = Id::of(&meta);
        let block = meta.file_type().is_block_device();
        let mut devices = Vec::new();
        if kind != Some(false) && (block || meta.is_dir() || kind == Some(true)) {
            for mount in mounts(p)? {
                let here = if block {
                    Path::new(&mount.source).is_absolute()
                        && self.stat(Path::new(&mount.source)).is_ok_and(|m| {
                            m.file_type().is_block_device() && m.rdev() == meta.rdev()
                        })
                } else {
                    self.stat(Path::new(&mount.target))
                        .is_ok_and(|m| Id::of(&m) == id)
                };
                if here {
                    let meta = self.stat(Path::new(&mount.target));
                    devices.extend(meta.map(|m| Id::of(&m).device));
                }
            }
        }
        if devices.is_empty() && kind == Some(true) {
            return refuse(format!("not a file system: {}", shown(path)));
        }
        let index = self.target(path, !devices.is_empty());
        for device in &devices {
            self.devices.entry(*device).or_default().push(index);
        }
        if devices.is_empty() || block {
            self.objects.entry(id).or_default().push(index);
        }
        Ok(true)
    }
    /// +d and +D: a directory with its entries, each a name of its own. Without -x the walk
    /// follows neither symbolic links nor mount points.
    pub fn directory(
        &mut self,
        path: &Path,
        walk: &Walk,
        warnings: bool,
        err: &mut dyn Write,
    ) -> io::Result<()> {
        let mut problem = |path: &Path, error: &io::Error| {
            if warnings {
                warn(err, path, error)?;
            }
            Ok::<_, io::Error>(())
        };
        let meta = match self.stat(path) {
            Ok(meta) => meta,
            Err(e) => {
                let e = bu_diag::file_error(&e);
                return refuse(format!("WARNING: can't stat({}): {e}", shown(path)));
            }
        };
        if !meta.is_dir() {
            return refuse(format!("WARNING: not a directory: {}", shown(path)));
        }
        let top = Id::of(&meta);
        let mut known = HashSet::from([top]);
        let index = self.target(path, false);
        self.objects.entry(top).or_default().push(index);
        let mut waiting = vec![path.to_owned()];
        while let Some(dir) = waiting.pop() {
            let entries = match fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(e) => {
                    problem(&dir, &e)?;
                    continue;
                }
            };
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(e) => {
                        problem(&dir, &e)?;
                        continue;
                    }
                };
                let path = entry.path();
                if self.spared.by(&std::path::absolute(&path)?).is_some() {
                    problem(&path, &unavailable())?;
                    continue;
                }
                let mut meta = entry.metadata();
                if meta.as_ref().is_ok_and(fs::Metadata::is_symlink) {
                    if !walk.links {
                        continue;
                    }
                    meta = self.stat(&path);
                }
                let meta = match meta {
                    Ok(meta) => meta,
                    Err(e) => {
                        problem(&path, &e)?;
                        continue;
                    }
                };
                let id = Id::of(&meta);
                if id.device != top.device && !walk.mounts || !known.insert(id) {
                    continue;
                }
                let index = self.target(&path, false);
                self.objects.entry(id).or_default().push(index);
                if meta.is_dir() && walk.all {
                    waiting.push(path);
                }
            }
        }
        Ok(())
    }
    /// The names that an open file answers to. A UNIX domain socket answers to its path.
    pub fn hits(&self, file: &File, socket: Option<&[u8]>) -> Vec<usize> {
        let mut hits = Vec::new();
        let bound = socket
            .filter(|path| path.starts_with(b"/") && self.given())
            .and_then(|path| self.stat(Path::new(std::ffi::OsStr::from_bytes(path))).ok())
            .map(|meta| Id::of(&meta));
        let own = file.id.filter(|_| socket.is_none());
        for id in own.into_iter().chain(bound) {
            hits.extend(self.objects.get(&id).into_iter().flatten());
        }
        if let Some(id) = own {
            hits.extend(self.devices.get(&id.device).into_iter().flatten());
        }
        hits
    }
    pub fn found(&mut self, hits: Vec<usize>) {
        for index in hits {
            self.targets[index].found = true;
        }
    }
    /// What to say of each name that nothing has open.
    pub fn missing(&self) -> Vec<String> {
        let missing = self.targets.iter().filter(|t| !t.found);
        missing
            .map(|t| {
                let system = if t.system { "file system" } else { "file" };
                format!("no {system} use located: {}", shown(&t.path))
            })
            .collect()
    }
}
