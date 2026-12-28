//! File references for fuser(1) and lsof(8). Keep the proc link text for
//! display and the object's device/inode for selection, even after unlink.
#![forbid(unsafe_code)]
use bu_proc::{Open, Proc};
pub mod mounts;
pub mod net;
pub mod patience;
pub mod quick;
use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
    ffi::OsStr,
    fs::Metadata,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
pub struct Id {
    pub device: (u64, u64),
    pub inode: u64,
}
impl Id {
    fn mapped(device: (u64, u64), inode: u64) -> Self {
        // Breenix maps prints 00:<mount> in hex. stat encodes the same
        // mount as the raw dev_t mount + 1, even across a minor rollover.
        let device = match device {
            (0, mount) if mount < u64::MAX => Self::device(mount + 1),
            pair => pair,
        };
        Self { device, inode }
    }
    pub fn of(m: &Metadata) -> Self {
        Self {
            device: Self::device(m.dev()),
            inode: m.ino(),
        }
    }
    /// The number that a device file stands for.
    pub fn device_of(m: &Metadata) -> (u64, u64) {
        Self::device(m.rdev())
    }
    fn device(d: u64) -> (u64, u64) {
        // Same dev_t decomposition as userland/stat (major(3), minor(3)).
        (
            ((d >> 8) & 0xfff) | ((d >> 32) & 0xfffff000),
            (d & 0xff) | ((d >> 12) & 0xffffff00),
        )
    }
}
/// Where a file is, as far as proc(5) says so without a look at the file itself.
pub struct Place<'a> {
    pub path: &'a Path,
    /// Where to ask for its attributes. Two files can have one name, in two processes.
    pub at: &'a Path,
    /// The number of the mount, which proc(5) gives for descriptors alone.
    pub mount: Option<u64>,
    /// The device of the file system, which mapped files have.
    pub device: Option<(u64, u64)>,
}
/// How to ask a file system for the attributes of a file.
pub trait Care {
    /// The number of the mount of a file that has no descriptor, if that is worth a question.
    fn number(&self, _place: &Place) -> Option<u64> {
        None
    }
    /// Whether to leave a file alone, because its file system may not answer.
    fn spare(&self, place: &Place) -> bool;
    /// stat(2) of a file that is not spared.
    fn stat(&self, place: &Place) -> Option<Metadata> {
        std::fs::metadata(place.at).ok()
    }
}
/// Ask about every file.
pub struct Ask;
impl Care for Ask {
    fn spare(&self, _place: &Place) -> bool {
        false
    }
}
/// The number of the mount in proc_pid_fdinfo(5). Breenix writes 0 where it knows none.
fn mount(info: &[u8]) -> Option<u64> {
    let mut lines = info.split(|&b| b == b'\n');
    let number = lines.find_map(|line| number(line.strip_prefix(b"mnt_id:")?, 10));
    number.filter(|&n| n != 0)
}
pub struct File {
    pub fd: String,
    pub path: PathBuf,
    pub id: Option<Id>,
    pub rdev: Option<(u64, u64)>,
    pub kind: &'static str,
    pub inode: Option<u64>,
    pub size: Option<u64>,
    pub pos: Option<u64>,
    pub links: Option<u64>,
    /// proc_pid_fdinfo(5), empty where there is none.
    pub info: Vec<u8>,
    /// The number of the mount that it is on, where something tells.
    pub mount: Option<u64>,
    pub access: u8,
    /// Whether the file's attributes were left alone.
    pub spared: bool,
    /// The device of the file system it belongs to, for a caller that knows it from
    /// elsewhere to fill in.
    pub system: Option<(u64, u64)>,
    /// The file that a UNIX domain socket is bound to, and whether that is certain, for a
    /// caller that asks `Sockets::bound` to fill in.
    pub bound: Option<(Id, bool)>,
    /// The socket itself, where the descriptor's record holds its addresses.
    socket: Option<net::Socket>,
}
impl File {
    fn new(fd: String, path: PathBuf, meta: Option<Metadata>, access: u8) -> Self {
        let id = meta.as_ref().map(Id::of);
        let raw = path.as_os_str().as_encoded_bytes();
        let kind = if raw.starts_with(b"pipe:[") {
            "FIFO"
        } else if raw.starts_with(b"socket:[") {
            "sock"
        } else if raw.starts_with(b"anon_inode:") {
            "a_inode"
        } else if let Some(m) = &meta {
            let ty = m.file_type();
            if ty.is_dir() {
                "DIR"
            } else if ty.is_char_device() {
                "CHR"
            } else if ty.is_block_device() {
                "BLK"
            } else if ty.is_fifo() {
                "FIFO"
            } else if ty.is_socket() {
                "sock"
            } else {
                "REG"
            }
        } else {
            "unknown"
        };
        let inode = id.map(|v| v.inode).or_else(|| {
            let (_, s) = split(raw, b'[')?;
            number(s.strip_suffix(b"]")?, 10)
        });
        let rdev = meta
            .as_ref()
            .filter(|m| m.file_type().is_char_device() || m.file_type().is_block_device())
            .map(|m| Id::device(m.rdev()));
        let links = meta.as_ref().map(MetadataExt::nlink);
        let size = meta.filter(|m| m.is_file() || m.is_dir()).map(|m| m.len());
        Self {
            fd,
            path,
            id,
            kind,
            rdev,
            inode,
            size,
            pos: None,
            links,
            info: Vec::new(),
            mount: None,
            bound: None,
            access,
            spared: false,
            system: None,
            socket: None,
        }
    }
    /// What proc(5) says of where the file is.
    pub fn place(&self) -> Place<'_> {
        Place {
            path: &self.path,
            at: &self.path,
            mount: self.mount,
            device: self.id.map(|id| id.device),
        }
    }
    // proc_pid_fdinfo(5) gives octal flags. open(2) defines the two low
    // access bits as read-only (0), write-only (1) or read-write (2).
    fn info(&mut self, bytes: &[u8]) {
        for line in bytes.split(|b| *b == b'\n') {
            let Some((key, value)) = split(line, b':') else {
                continue;
            };
            match key {
                b"pos" => self.pos = number(value, 10),
                b"ino" => {
                    // KB uses zero when the descriptor has no namespace node.
                    if let Some(n) = number(value, 10).filter(|&n| n != 0) {
                        if self.id.is_some_and(|id| id.inode != n) {
                            self.id = None
                        }
                        self.inode = Some(n)
                    }
                }
                b"flags" => {
                    if let Some(flags) = number(value, 8) {
                        // O_PATH has zero access bits but cannot read.
                        if flags & 0x0020_0000 != 0 {
                            continue;
                        }
                        match flags & 3 {
                            0 => self.fd.push('r'),
                            1 => {
                                self.fd.push('w');
                                self.access = b'F'
                            }
                            2 => {
                                self.fd.push('u');
                                self.access = b'F'
                            }
                            _ => (),
                        }
                    }
                }
                _ => (),
            }
        }
    }
}
fn split(s: &[u8], byte: u8) -> Option<(&[u8], &[u8])> {
    let i = s.iter().position(|&b| b == byte)?;
    Some((&s[..i], &s[i + 1..]))
}
fn number(s: &[u8], radix: u32) -> Option<u64> {
    u64::from_str_radix(std::str::from_utf8(s.trim_ascii()).ok()?, radix).ok()
}
/// Preserve path bytes, escaping controls that could change a terminal row.
pub fn escaped(bytes: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(bytes.len());
    for &b in bytes {
        if b.is_ascii_control() {
            result.extend(std::ascii::escape_default(b));
        } else {
            result.push(b);
        }
    }
    result
}
/// Whether a process has a descriptor open to write.
pub fn writes(p: &Proc, pid: u32, fd: u32) -> bool {
    let mut file = File::new(String::new(), PathBuf::new(), None, b'f');
    let info = p.record(format!("{pid}/fdinfo/{fd}"));
    file.info(&info.unwrap_or_default());
    file.access == b'F'
}
pub fn uid(p: &Proc, pid: u32) -> Option<u32> {
    // proc_pid_status(5), second Uid entry is the effective ID.
    let fields = p.status(pid).ok()?;
    let raw = fields
        .get(b"Uid".as_slice())?
        .split(u8::is_ascii_whitespace)
        .filter(|field| !field.is_empty())
        .nth(1)?;
    number(raw, 10)?.try_into().ok()
}
pub fn user(p: &Proc, id: Option<u32>) -> Vec<u8> {
    id.map(|id| p.user(id).unwrap_or_else(|_| id.to_string().into_bytes()))
        .unwrap_or_else(|| b"?".to_vec())
}
fn open_files(p: &Proc, pid: u32, care: &dyn Care) -> std::io::Result<BTreeMap<u32, Open>> {
    p.open_files_asking(pid, &|path, info, at| {
        let place = Place {
            path,
            at,
            mount: info.and_then(mount),
            device: None,
        };
        (!care.spare(&place)).then(|| care.stat(&place))?
    })
}
thread_local! {
    /// Room for the maps of a process, which serves the next one too.
    static MAPS: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}
fn denied(fd: &str, link: PathBuf, op: &str, error: std::io::Error) -> File {
    let mut name = link.into_os_string();
    let error = match error.kind() {
        std::io::ErrorKind::PermissionDenied => "Permission denied".into(),
        _ => error.to_string(),
    };
    name.push(format!(" ({op}: {error})"));
    File::new(fd.into(), name.into(), None, 0)
}
pub fn files(p: &Proc, pid: u32) -> Vec<File> {
    files_with(p, pid, &Ask)
}
/// The files of a process, asked about with care.
pub fn files_with(p: &Proc, pid: u32, care: &dyn Care) -> Vec<File> {
    let dir = p.process(pid);
    let mut files = vec![];
    let mut seen = HashSet::new();
    for (name, fd, access) in [
        ("cwd", "cwd", b'c'),
        ("root", "rtd", b'r'),
        ("exe", "txt", b'e'),
    ] {
        let link = format!("{pid}/{name}");
        match p.read_link(&link) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                files.push(denied(fd, dir.join(name), "readlink", e));
            }
            Err(_) => (),
            Ok(path) => {
                let at = match p.native() {
                    true => path.clone(),
                    false => dir.join(name),
                };
                let mut place = Place {
                    path: &path,
                    at: &at,
                    mount: None,
                    device: None,
                };
                place.mount = care.number(&place);
                let number = place.mount;
                let ask = !care.spare(&place) && (!p.native() || path.is_absolute());
                let meta = ask.then(|| care.stat(&place)).flatten();
                let meta = meta.filter(|file| p.is_same(&link, file));
                // A question without an answer changes what is spared.
                let spared = care.spare(&place);
                let mut file = File::new(fd.into(), path, meta, access);
                (file.spared, file.mount) = (spared, number);
                if let (b'e', Some(id)) = (access, file.id) {
                    seen.insert(id);
                }
                files.push(file)
            }
        }
    }
    // macOS reports a process's mappings one region per call. A walk of 962
    // processes took 4.8 s of CPU, so there a mapped file is found only as
    // the executable.
    let mut maps = MAPS.take();
    maps.clear();
    if !p.native() || !cfg!(target_os = "macos") {
        let _ = p.read_into(format!("{pid}/maps"), &mut maps);
    }
    for (device, inode, path) in bu_proc::mapped(&maps) {
        let id = if cfg!(any(target_os = "linux", target_os = "freebsd")) {
            Id { device, inode }
        } else {
            Id::mapped(device, inode)
        };
        if !path.starts_with(b"/") || !seen.insert(id) {
            continue;
        }
        // A mapped file that has been deleted since.
        let gone = path.strip_suffix(b" (deleted)");
        let fd = if gone.is_some() { "DEL" } else { "mem" };
        let path = PathBuf::from(OsStr::from_bytes(gone.unwrap_or(path)));
        let spared = care.spare(&Place {
            path: &path,
            at: &path,
            mount: None,
            device: Some(id.device),
        });
        let mut file = File::new(fd.into(), path, None, b'm');
        file.spared = spared;
        file.id = Some(id);
        file.inode = Some(id.inode);
        file.kind = "REG";
        files.push(file)
    }
    MAPS.set(maps);
    let descriptors = match open_files(p, pid, care) {
        Ok(entries) => entries,
        Err(e) => {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                // The list of descriptors can be open to a process that may not read them.
                let Ok(names) = p.entries(format!("{pid}/fd")) else {
                    files.push(denied("NOFD", dir.join("fd"), "opendir", e));
                    return files;
                };
                let names = names.iter().filter_map(|name| name.to_str());
                let mut numbers: Vec<u32> = names.filter_map(|n| n.parse().ok()).collect();
                numbers.sort_unstable();
                for n in numbers {
                    let link = dir.join(format!("fd/{n}"));
                    let error = std::io::ErrorKind::PermissionDenied.into();
                    files.push(denied(&n.to_string(), link, "readlink", error));
                }
            }
            return files;
        }
    };
    let mut at = dir.join("fd");
    for (n, open) in descriptors {
        let n = n.to_string();
        at.push(&n);
        let mut file = File::new(n, open.path, open.metadata, b'f');
        if let Some(info) = open.info {
            file.info(&info);
            file.mount = mount(&info);
            file.info = info;
        }
        file.spared = care.spare(&Place {
            at: &at,
            device: None,
            ..file.place()
        });
        at.pop();
        file.socket = open.internet.map(Into::into);
        files.push(file)
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapped_device_matches_stat() {
        assert_eq!(Id::mapped((0, 0), 31).device, (0, 1));
        assert_eq!(Id::mapped((0, 0xff), 31).device, (1, 0));
    }

    #[test]
    fn path_handle_keeps_stat_identity_without_read_access() {
        let path = std::env::current_exe().unwrap();
        let meta = path.metadata().unwrap();
        let id = Id::of(&meta);
        let mut file = File::new("7".into(), path, Some(meta), b'f');
        file.info(b"pos:\t0\nflags:\t010000000\nmnt_id:\t0\nino:\t0\n");
        assert_eq!(file.fd, "7");
        assert!(file.id == Some(id));
        assert_eq!(file.inode, Some(id.inode));
    }
}
