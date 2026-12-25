//! The files, file systems, and directories to look for, by identity rather than name: an
//! object may be open under an alias.
use crate::{
    options::refuse,
    spared::{unavailable, Spared},
};
use bu_holds::{escaped, File, Id};
use bu_proc::Proc;
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

/// One name to find, and whether something has it open.
struct Target {
    path: PathBuf,
    /// What the listing calls a file that this name finds.
    shown: PathBuf,
    system: bool,
    found: bool,
}
#[derive(Default)]
pub struct Names {
    targets: Vec<Target>,
    objects: HashMap<Id, Vec<usize>>,
    devices: HashMap<(u64, u64), Vec<usize>>,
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
/// A name with its symbolic links followed, and otherwise as it was given.
fn resolved(path: &Path) -> PathBuf {
    let raw = path.as_os_str().as_bytes();
    let end = raw
        .iter()
        .rposition(|&b| b != b'/')
        .map_or(raw.len().min(1), |at| at + 1);
    let mut rest = raw[..end].to_vec();
    let mut done = Vec::new();
    // As many links as Linux follows, path_resolution(7).
    let mut links = 0;
    while !rest.is_empty() {
        let slashes = rest.iter().take_while(|&&b| b == b'/').count();
        let name = rest[slashes..].iter().take_while(|&&b| b != b'/').count();
        let next = [&done, &rest[..slashes + name]].concat();
        match fs::read_link(OsStr::from_bytes(&next)) {
            Ok(to) if links < 40 => {
                links += 1;
                let to = to.as_os_str().as_bytes();
                if to.starts_with(b"/") {
                    done.clear();
                } else {
                    done.extend_from_slice(&rest[..slashes]);
                }
                rest.splice(..slashes + name, to.iter().copied());
            }
            _ => {
                done = next;
                rest.drain(..slashes + name);
            }
        }
    }
    PathBuf::from(OsString::from_vec(done))
}
/// The table of mounted file systems.
pub fn mounts(p: &Proc) -> io::Result<Vec<bu_sys::Mount>> {
    // The live macOS system has no proc(5) table; a fixture root does.
    if p.native() {
        return bu_sys::mounts();
    }
    bu_sys::Mount::parse(&fs::read(p.procfs().join("mounts"))?)
}
impl Names {
    /// stat(2), which -b keeps from every name that is given.
    fn stat(&self, path: &Path) -> io::Result<fs::Metadata> {
        if self.spared.careful {
            return Err(unavailable());
        }
        self.spared.stat(path)
    }
    pub fn given(&self) -> bool {
        !self.targets.is_empty()
    }
    fn target(&mut self, path: &Path, shown: PathBuf, system: bool) -> usize {
        self.targets.push(Target {
            path: path.to_owned(),
            shown,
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
                self.target(path, path.to_owned(), false);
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
        let index = self.target(path, resolved(path), !devices.is_empty());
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
        let base = resolved(path);
        let index = self.target(path, base.clone(), false);
        self.objects.entry(top).or_default().push(index);
        let mut waiting = vec![(path.to_owned(), base)];
        while let Some((dir, base)) = waiting.pop() {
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
                if let Err(e) = self.spared.reach(&path) {
                    problem(&path, &e)?;
                    continue;
                }
                let mut meta = self.spared.lstat(&path);
                if meta.as_ref().is_ok_and(fs::Metadata::is_symlink) {
                    if !walk.links {
                        continue;
                    }
                    meta = self.stat(&path);
                    if meta
                        .as_ref()
                        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                    {
                        continue;
                    }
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
                let shown = base.join(entry.file_name());
                let index = self.target(&path, shown.clone(), false);
                self.objects.entry(id).or_default().push(index);
                if meta.is_dir() && walk.all {
                    waiting.push((path, shown));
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
            .and_then(|path| self.stat(Path::new(OsStr::from_bytes(path))).ok())
            .map(|meta| Id::of(&meta));
        let own = file.id.filter(|_| socket.is_none());
        for id in own.into_iter().chain(bound) {
            hits.extend(self.objects.get(&id).into_iter().flatten());
        }
        if let Some(id) = own {
            hits.extend(self.devices.get(&id.device).into_iter().flatten());
        }
        // A socket that was bound to a relative path tells nothing of its directory.
        if let Some(name) = socket.filter(|name| !name.is_empty() && !name.starts_with(b"/")) {
            let same = |target: &Target| target.path.as_os_str().as_bytes() == name;
            hits.extend((0..self.targets.len()).filter(|&i| same(&self.targets[i])));
        }
        hits
    }
    /// The name of a file that these found: the last one, unless it stands for a whole file
    /// system.
    pub fn shown(&self, hits: &[usize]) -> Option<&Path> {
        let last = hits.iter().filter(|&&i| !self.targets[i].system).max()?;
        Some(&self.targets[*last].shown)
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
