//! Byte-oriented proc(5) snapshots. Pass the filesystem root (normally "/").
//!
//! macOS has no proc(5), and FreeBSD does not mount one. There the running system's root, "/", reads the
//! native process table through bu-sys, presented in the same proc(5)
//! formats, and any other root reads its proc directory as on Linux.
#![forbid(unsafe_code)]
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{self, Read, Result},
    net::SocketAddrV4,
    path::{Path, PathBuf},
    str::FromStr,
};

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
mod native;
mod task;
pub use task::{container, memory_node};

/// Ticks a second in the time fields of proc_pid_stat(5) and proc_stat(5):
/// USER_HZ on Linux and Breenix, and what the native records are written in.
/// It is not sysconf(3)'s _SC_CLK_TCK, which is 128 on FreeBSD.
pub const USER_HZ: u64 = 100;

pub struct Proc {
    root: PathBuf,
    /// The process and its thread that `thread` was asked for.
    thread: Option<(u32, u32)>,
    /// The running macOS or FreeBSD system, read natively.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    native: bool,
}
/// What gives the attributes of an open file, from its name, its record, and where to ask.
pub type Ask<'a> = &'a dyn Fn(&Path, Option<&[u8]>, &Path) -> Option<fs::Metadata>;
/// An open descriptor's link text, the status of the file it refers to, and its
/// fdinfo record, where each can be read.
pub struct Open {
    pub path: PathBuf,
    pub metadata: Option<fs::Metadata>,
    pub info: Option<Vec<u8>>,
    /// macOS and FreeBSD give a socket's addresses with its descriptor. Elsewhere they are
    /// in the tables under `net`, by inode.
    pub internet: Option<Internet>,
}
/// An IPv4 socket. `state` is numbered as in proc_net_tcp's `st` field.
pub struct Internet {
    pub tcp: bool,
    pub local: SocketAddrV4,
    pub peer: Option<SocketAddrV4>,
    pub state: u8,
}
pub type Fields = BTreeMap<Vec<u8>, Vec<u8>>;
pub type Counters = BTreeMap<Vec<u8>, u64>;
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "malformed proc record")
}
fn number<T: FromStr>(s: &[u8]) -> Result<T> {
    std::str::from_utf8(s)
        .ok()
        .and_then(|v| v.parse().ok())
        .ok_or_else(invalid)
}
/// The lines of proc_pid_status(5), found when they are asked for: a list of processes needs
/// few of the sixty that each one has.
#[derive(Default)]
pub struct Status {
    data: Vec<u8>,
    /// Where the name ends, and the lines after it start.
    name: usize,
}
impl Status {
    const NAME: &[u8] = b"Name:\t";
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        // Breenix writes Name verbatim, including newlines. Only the last
        // Pid marker can end it, even if the name itself contains one.
        let marker = b"\nPid:\t";
        let name = if data.starts_with(Self::NAME) {
            data.windows(marker.len()).rposition(|w| w == marker)
        } else {
            None
        };
        let name = name.unwrap_or(0);
        if lines(&data[name..]).all(|line| line.contains(&b':')) {
            Ok(Self { data, name })
        } else {
            Err(invalid())
        }
    }
    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        if self.name > 0 && key == b"Name" {
            return Some(&self.data[Self::NAME.len()..self.name]);
        }
        lines(&self.data[self.name..]).find_map(|line| {
            let value = line.strip_prefix(key)?.strip_prefix(b":")?;
            Some(value.trim_ascii())
        })
    }
}
/// A number of proc_pid_stat(5), nearly all of which are short and have no sign.
fn counter(s: &[u8]) -> Result<i128> {
    if s.len() > 18 || !s.iter().all(u8::is_ascii_digit) {
        return number(s);
    }
    let n = s.iter().fold(0, |n: u64, b| n * 10 + u64::from(b - b'0'));
    Ok(n.into())
}
/// A number without a sign.
fn digits(s: &[u8], radix: u32) -> Option<u64> {
    let digit = |n: u64, &b: &u8| {
        let digit = char::from(b).to_digit(radix)?;
        n.checked_mul(radix.into())?.checked_add(digit.into())
    };
    (!s.is_empty()).then(|| s.iter().try_fold(0, digit))?
}
fn hex(s: &[u8]) -> Result<u64> {
    u64::from_str_radix(std::str::from_utf8(s).map_err(|_| invalid())?, 16).map_err(|_| invalid())
}
fn word<'a>(s: &mut &'a [u8]) -> Result<&'a [u8]> {
    *s = s.trim_ascii_start();
    if s.is_empty() {
        return Err(invalid());
    }
    let (a, b) = s.split_at(
        s.iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(s.len()),
    );
    *s = b;
    Ok(a)
}
fn words(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(u8::is_ascii_whitespace).filter(|s| !s.is_empty())
}
fn lines(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|&b| b == b'\n').filter(|s| !s.is_empty())
}
fn pair(s: &[u8], sep: u8) -> Result<(&[u8], &[u8])> {
    let n = s.iter().position(|&b| b == sep).ok_or_else(invalid)?;
    Ok((&s[..n], &s[n + 1..]))
}
fn ids(names: Vec<OsString>) -> Vec<u32> {
    let mut values: Vec<u32> = names
        .iter()
        .filter_map(|name| number(name.as_encoded_bytes()).ok())
        .collect();
    values.sort_unstable();
    values
}

/// Names by ID from a passwd or group file, or looked up and kept on first
/// use where the system answers each lookup.
pub struct Names {
    table: std::cell::RefCell<BTreeMap<u32, Option<Vec<u8>>>>,
    lookup: Option<Lookup>,
}
type Lookup = fn(u32) -> Option<Vec<u8>>;
impl Names {
    pub fn get(&self, id: u32) -> Option<Vec<u8>> {
        if let Some(found) = self.table.borrow().get(&id) {
            return found.clone();
        }
        let found = self.lookup.and_then(|lookup| lookup(id));
        self.table.borrow_mut().insert(id, found.clone());
        found
    }
}

/// proc_pid_stat(5). Preserve unsigned counters and signed sentinel values.
pub struct Stat {
    pub pid: u32,
    pub comm: Vec<u8>,
    pub state: u8,
    pub ppid: u32,
    pub tty: u32,
    /// The fields from the fourth on. A list of processes needs few of them.
    rest: Vec<u8>,
}
impl Stat {
    /// One-based numeric field number from the manual.
    pub fn field(&self, n: usize) -> Option<i128> {
        if n == 1 {
            return Some(self.pid.into());
        }
        counter(words(&self.rest).nth(n.checked_sub(4)?)?).ok()
    }
    /// All fields from the fourth on, for a program that shows many of them.
    pub fn numbers(&self) -> impl Iterator<Item = i128> + '_ {
        words(&self.rest).map(|s| counter(s).unwrap_or(0))
    }
    fn parse(data: &[u8]) -> Result<Self> {
        let (id, tail) = pair(data, b'(')?;
        let end = tail.iter().rposition(|&b| b == b')').ok_or_else(invalid)?;
        let mut rest = &tail[end + 1..];
        let [state] = word(&mut rest)? else {
            return Err(invalid());
        };
        let mut values = words(rest).take(4).map(counter);
        let mut value = || values.next().ok_or_else(invalid)?;
        let [ppid, _, _, tty] = [value()?, value()?, value()?, value()?];
        Ok(Self {
            pid: number(id.trim_ascii())?,
            comm: tail[..end].to_vec(),
            state: *state,
            ppid: ppid.try_into().map_err(|_| invalid())?,
            tty: tty as u32,
            rest: rest.to_vec(),
        })
    }
}
pub struct Mapping {
    pub start: u64,
    pub end: u64,
    pub permissions: Vec<u8>,
    pub offset: u64,
    pub device: (u64, u64),
    pub inode: u64,
    pub path: Vec<u8>,
    pub details: Fields,
}
/// proc_pid_maps(5), proc_pid_smaps(5). Only the first five fields are words.
fn mappings(data: &[u8], mut columns: Option<&mut Vec<Vec<u8>>>) -> Result<Vec<Mapping>> {
    let mut out: Vec<Mapping> = Vec::new();
    for mut line in lines(data) {
        let first = word(&mut line)?;
        if first.ends_with(b":") {
            let row = out.last_mut().ok_or_else(invalid)?;
            if let Some(keys) = columns.as_deref_mut() {
                let key = &first[..first.len() - 1];
                if !keys.iter().any(|k| k == key) {
                    keys.push(key.to_vec());
                }
            }
            row.details.insert(
                first[..first.len() - 1].to_vec(),
                line.trim_ascii().to_vec(),
            );
            continue;
        }
        let (start, end) = pair(first, b'-')?;
        let permissions = word(&mut line)?.to_vec();
        let offset = hex(word(&mut line)?)?;
        let (major, minor) = pair(word(&mut line)?, b':')?;
        let inode = number(word(&mut line)?)?;
        out.push(Mapping {
            start: hex(start)?,
            end: hex(end)?,
            permissions,
            offset,
            device: (hex(major)?, hex(minor)?),
            inode,
            path: line.trim_ascii_start().to_vec(),
            details: Fields::new(),
        });
    }
    Ok(out)
}
/// The device, the inode number, and the name of each mapped file in proc_pid_maps(5).
pub fn mapped(data: &[u8]) -> impl Iterator<Item = ((u64, u64), u64, &[u8])> {
    lines(data).filter_map(|line| {
        // The addresses, the permissions, the offset, the device, and the inode number.
        let mut rest = line;
        let mut word = || {
            rest = rest.trim_ascii_start();
            let (word, tail) = pair(rest, b' ').unwrap_or((rest, b""));
            rest = tail;
            word
        };
        let [_, _, _, device, inode] = std::array::from_fn(|_| word());
        // Most of what is mapped is no file.
        let inode = digits(inode, 10).filter(|&inode| inode != 0)?;
        let (major, minor) = pair(device, b':').ok()?;
        let device = (digits(major, 16)?, digits(minor, 16)?);
        Some((device, inode, rest.trim_ascii_start()))
    })
}
/// proc_loadavg(5). macOS and FreeBSD report only the averages.
pub struct Load {
    pub averages: [f64; 3],
    pub runnable: Option<u32>,
    pub total: Option<u32>,
    pub newest: Option<u32>,
}
pub enum Net {
    Tcp,
    Tcp6,
    Udp,
    Udp6,
    Unix,
}
/// proc_pid_net(5). Keep the original hex addresses, queues and timers.
/// The short TCP format carries no inode. Unix paths can contain spaces.
pub struct Socket {
    pub columns: Vec<Vec<u8>>,
    pub inode: Option<u64>,
    pub path: Vec<u8>,
}
/// A process that ends between open(2) and read(2) fails the read with ESRCH. It is as
/// absent then as one whose directory is gone.
fn gone(e: io::Error) -> io::Error {
    const ENOENT: i32 = 2;
    const ESRCH: i32 = 3;
    match e.raw_os_error() {
        Some(ESRCH) => io::Error::from_raw_os_error(ENOENT),
        _ => e,
    }
}
fn arguments(data: &[u8]) -> Vec<Vec<u8>> {
    if data.is_empty() {
        return Vec::new();
    }
    let data = data.strip_suffix(&[0]).unwrap_or(data);
    data.split(|&b| b == 0).map(<[u8]>::to_vec).collect()
}
impl Proc {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            #[cfg(any(target_os = "macos", target_os = "freebsd"))]
            native: root == Path::new("/"),
            root,
            thread: None,
        }
    }
    /// The same files, but those below the process's own directory are the thread's where
    /// it has them: proc_pid_task(5) keeps its IDs, namespaces, and counters apart from
    /// those of the leader. macOS and FreeBSD give only the process's.
    pub fn thread(&self, pid: u32, tid: u32) -> Self {
        Self {
            #[cfg(any(target_os = "macos", target_os = "freebsd"))]
            native: self.native,
            root: self.root.clone(),
            thread: Some((pid, tid)),
        }
    }
    fn path(&self, name: &Path) -> PathBuf {
        let whole = self.procfs().join(name);
        let Some((pid, tid)) = self.thread else {
            return whole;
        };
        let Ok(rest) = name.strip_prefix(pid.to_string()) else {
            return whole;
        };
        let task = self.process(pid).join(format!("task/{tid}"));
        let own = task.join(rest);
        // A thread that has ended does not become its leader.
        if own.symlink_metadata().is_ok() || !task.exists() {
            own
        } else {
            whole
        }
    }
    fn open(&self, name: &Path) -> Result<fs::File> {
        let open = |name: &Path| bu_sys::Entry { parent: None, name }.open_read(true, false);
        if let Some((pid, tid)) = self.thread {
            if let Ok(rest) = name.strip_prefix(pid.to_string()) {
                // Nearly every file of a thread is there, which nobody has to ask first.
                let own = self.process(pid).join(format!("task/{tid}")).join(rest);
                if let Ok(file) = open(&own) {
                    return Ok(file);
                }
            }
        }
        open(&self.path(name))
    }
    /// Whether this reads the running macOS or FreeBSD system through bu-sys
    /// rather than proc(5) files.
    pub fn native(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        return self.native;
        #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
        false
    }
    /// The bytes in a page, which proc_pid_stat(5) and proc_pid_statm(5) count in.
    /// It is 16 or 64 KiB on some Linux kernels for ARM64. Breenix has 4 KiB, and
    /// the native records and another root's files count in the same.
    pub fn page(&self) -> u64 {
        #[cfg(target_os = "linux")]
        if self.root == Path::new("/") {
            // sysconf(3) _SC_PAGESIZE.
            if let Ok(Some(size @ 1..)) = bu_sys::configuration::system(30) {
                return size as u64;
            }
        }
        4096
    }
    pub fn procfs(&self) -> PathBuf {
        self.root.join("proc")
    }
    pub fn process(&self, pid: u32) -> PathBuf {
        self.procfs().join(pid.to_string())
    }
    /// The bytes of a file under the proc directory, such as `uptime` or
    /// `42/environ`.
    pub fn read(&self, name: impl AsRef<Path>) -> Result<Vec<u8>> {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return native::read(name.as_ref());
        }
        let mut all = Vec::new();
        self.read_into(name, &mut all)?;
        Ok(all)
    }
    /// The same into a buffer, whose room serves the next file too. It is for the files that
    /// have no size to ask for first and that the kernel gives in pieces, such as `42/maps`.
    pub fn read_into(&self, name: impl AsRef<Path>, buffer: &mut Vec<u8>) -> Result<()> {
        buffer.clear();
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            buffer.extend(native::read(name.as_ref())?);
            return Ok(());
        }
        let mut read = || {
            let mut file = self.open(name.as_ref())?;
            loop {
                let end = buffer.len();
                buffer.resize(end + 4096, 0);
                let n = file.read(&mut buffer[end..]);
                buffer.truncate(end + *n.as_ref().unwrap_or(&0));
                match n {
                    Ok(0) => return Ok(()),
                    Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                    _ => (),
                }
            }
        };
        read().map_err(gone)
    }
    /// The same for a file that the kernel gives whole in one read, as it does the `stat`,
    /// `statm`, and `status` of a task, or as much of it as there is room for. They have no
    /// size to ask for first.
    pub fn record(&self, name: impl AsRef<Path>) -> Result<Vec<u8>> {
        self.start(name.as_ref(), u64::MAX)
    }
    /// The start of a file that a process can make as long as it likes: its `cmdline` and its
    /// `environ` are what it says is there, prctl(2) with PR_SET_MM. Debian's ps and pgrep
    /// stop at the same length.
    pub fn text(&self, name: impl AsRef<Path>) -> Result<Vec<u8>> {
        const MOST: usize = (128 << 10) - 1;
        let mut text = self.start(name.as_ref(), MOST as u64)?;
        text.truncate(MOST);
        Ok(text)
    }
    /// All of such a file, or None where it is longer than any program gets: execve(2) takes
    /// 6 MiB for arguments and environment together. What is chosen by such a text needs its
    /// end too.
    pub fn whole_text(&self, name: impl AsRef<Path>) -> Result<Option<Vec<u8>>> {
        const MOST: usize = 6 << 20;
        let text = self.start(name.as_ref(), MOST as u64 + 1)?;
        Ok((text.len() <= MOST).then_some(text))
    }
    fn start(&self, name: &Path, most: u64) -> Result<Vec<u8>> {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return native::read(name);
        }
        let read = || {
            let mut file = self.open(name)?;
            let mut buffer = [0; 4096];
            let n = loop {
                match file.read(&mut buffer) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                    result => break result?,
                }
            };
            let mut out = buffer[..n].to_vec();
            if n == buffer.len() {
                file.take(most - n as u64).read_to_end(&mut out)?;
            }
            Ok(out)
        };
        read().map_err(gone)
    }
    /// The target of a link under the proc directory, such as `42/cwd`.
    pub fn read_link(&self, name: impl AsRef<Path>) -> Result<PathBuf> {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return native::read_link(name.as_ref());
        }
        fs::read_link(self.path(name.as_ref()))
    }
    /// The status of the file a link under the proc directory refers to.
    pub fn metadata(&self, name: impl AsRef<Path>) -> Result<fs::Metadata> {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return native::metadata(name.as_ref());
        }
        fs::metadata(self.path(name.as_ref()))
    }
    /// Whether a file, found by the name in a link such as `42/exe`, is the one that the
    /// process uses. A link under Linux's proc directory leads to the file itself. macOS and
    /// FreeBSD give a name, which another file can have by now.
    pub fn is_same(&self, link: impl AsRef<Path>, file: &fs::Metadata) -> bool {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return native::is_same(link.as_ref(), file);
        }
        let _ = (link, file);
        true
    }
    /// The names in a directory under the proc directory, such as `42/fd`.
    pub fn entries(&self, name: impl AsRef<Path>) -> Result<Vec<OsString>> {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return native::entries(name.as_ref());
        }
        fs::read_dir(self.path(name.as_ref()))?
            .map(|entry| Ok(entry?.file_name()))
            .collect()
    }
    pub fn stat(&self, pid: u32) -> Result<Stat> {
        Stat::parse(&self.record(format!("{pid}/stat"))?)
    }
    pub fn task_stat(&self, pid: u32, tid: u32) -> Result<Stat> {
        Stat::parse(&self.record(format!("{pid}/task/{tid}/stat"))?)
    }
    pub fn tasks(&self, pid: u32) -> Result<Vec<u32>> {
        Ok(ids(self.entries(format!("{pid}/task"))?))
    }
    /// The IDs of all processes.
    pub fn pids(&self) -> Result<Vec<u32>> {
        Ok(ids(self.entries("")?))
    }
    pub fn select(&self, matches: impl FnMut(&Stat) -> bool) -> Result<Vec<Stat>> {
        self.among(self.pids()?, matches)
    }
    /// Those of some processes that are still there and match.
    pub fn among(
        &self,
        pids: Vec<u32>,
        mut matches: impl FnMut(&Stat) -> bool,
    ) -> Result<Vec<Stat>> {
        let mut list = Vec::new();
        for pid in pids {
            match self.stat(pid) {
                Ok(s) if s.pid == pid && matches(&s) => list.push(s),
                Ok(_) => (),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::PermissionDenied | io::ErrorKind::NotFound
                    ) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(list)
    }
    pub fn status(&self, pid: u32) -> Result<Status> {
        self.status_at(&pid.to_string())
    }
    /// The same of a process such as "42", or of one of its threads, such as "42/task/43".
    pub fn status_at(&self, place: &str) -> Result<Status> {
        Status::parse(self.record(format!("{place}/status"))?)
    }
    pub fn cmdline(&self, pid: u32) -> Result<Vec<Vec<u8>>> {
        Ok(arguments(&self.text(format!("{pid}/cmdline"))?))
    }
    /// The same from `whole_text`.
    pub fn whole_cmdline(&self, pid: u32) -> Result<Option<Vec<Vec<u8>>>> {
        let data = self.whole_text(format!("{pid}/cmdline"))?;
        Ok(data.map(|data| arguments(&data)))
    }
    pub fn maps(&self, pid: u32) -> Result<Vec<Mapping>> {
        mappings(&self.read(format!("{pid}/maps"))?, None)
    }
    pub fn smaps(&self, pid: u32) -> Result<Vec<Mapping>> {
        mappings(&self.read(format!("{pid}/smaps"))?, None)
    }
    /// Preserve first-seen field order for tabular smaps output.
    pub fn smaps_columns(&self, pid: u32, columns: &mut Vec<Vec<u8>>) -> Result<Vec<Mapping>> {
        mappings(&self.read(format!("{pid}/smaps"))?, Some(columns))
    }
    pub fn fd(&self, pid: u32) -> Result<BTreeMap<u32, PathBuf>> {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return native::links(pid);
        }
        let mut links = BTreeMap::new();
        for n in ids(self.entries(format!("{pid}/fd"))?) {
            match self.read_link(format!("{pid}/fd/{n}")) {
                Ok(path) => {
                    links.insert(n, path);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        Ok(links)
    }
    /// The descriptors of `fd`, with the files they refer to. A native host answers a
    /// lookup of one descriptor from a list of them all, so there one pass reads
    /// every record.
    pub fn open_files(&self, pid: u32) -> Result<BTreeMap<u32, Open>> {
        self.open_files_asking(pid, &|_, _, at| fs::metadata(at).ok())
    }
    /// The same, where `ask` gives the attributes of a file from its name, its record, and
    /// the path to ask at. A file system that does not answer can hold up a question.
    pub fn open_files_asking(&self, pid: u32, ask: Ask<'_>) -> Result<BTreeMap<u32, Open>> {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return native::open_files(pid, ask);
        }
        let open = |(n, path): (u32, PathBuf)| {
            let info = self.record(format!("{pid}/fdinfo/{n}")).ok();
            let at = self.process(pid).join(format!("fd/{n}"));
            let metadata = ask(&path, info.as_deref(), &at);
            (
                n,
                Open {
                    path,
                    metadata,
                    info,
                    internet: None,
                },
            )
        };
        Ok(self.fd(pid)?.into_iter().map(open).collect())
    }
    pub fn user_id(&self, name: &[u8]) -> Result<Option<u32>> {
        if name.iter().all(u8::is_ascii_digit) {
            return number(name).map(Some);
        }
        // The running macOS system keeps its accounts in a directory
        // service. getpwnam(3) reads it.
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return Ok(bu_sys::identity::user_by_name(name).map(|a| a.uid));
        }
        for line in lines(&fs::read(self.root.join("etc/passwd"))?) {
            let mut fields = line.split(|&b| b == b':');
            if fields.next() == Some(name) {
                return fields.nth(1).map(number).transpose();
            }
        }
        #[cfg(target_os = "linux")]
        if self.is_live() {
            return Ok(bu_sys::accounts::user(name).map(|user| user.uid));
        }
        Ok(None)
    }
    /// Whether the files are this system's, which can have accounts from other sources too, such
    /// as a directory.
    #[cfg(target_os = "linux")]
    fn is_live(&self) -> bool {
        self.root == Path::new("/")
    }
    pub fn group_id(&self, name: &[u8]) -> Result<Option<u32>> {
        if name.iter().all(u8::is_ascii_digit) {
            return number(name).map(Some);
        }
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return Ok(bu_sys::identity::group_id(name));
        }
        for line in lines(&fs::read(self.root.join("etc/group"))?) {
            let mut fields = line.split(|&b| b == b':');
            if fields.next() == Some(name) {
                return fields.nth(1).map(number).transpose();
            }
        }
        #[cfg(target_os = "linux")]
        if self.is_live() {
            return Ok(bu_sys::accounts::group(name).map(|group| group.gid));
        }
        Ok(None)
    }
    pub fn user(&self, uid: u32) -> Result<Vec<u8>> {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return Ok(bu_sys::owner_name(uid).map_or_else(
                || uid.to_string().into_bytes(),
                OsString::into_encoded_bytes,
            ));
        }
        self.account("etc/passwd", uid)
    }
    pub fn group(&self, gid: u32) -> Result<Vec<u8>> {
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return Ok(bu_sys::group_name(gid).map_or_else(
                || gid.to_string().into_bytes(),
                OsString::into_encoded_bytes,
            ));
        }
        self.account("etc/group", gid)
    }
    /// Account or group names by ID, for listings that name many owners.
    pub fn names(&self, group: bool) -> Names {
        let mut table = BTreeMap::new();
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if self.native {
            return Names {
                table: table.into(),
                lookup: Some(if group {
                    |id| bu_sys::group_name(id).map(OsString::into_encoded_bytes)
                } else {
                    |id| bu_sys::owner_name(id).map(OsString::into_encoded_bytes)
                }),
            };
        }
        let file = if group { "etc/group" } else { "etc/passwd" };
        for line in lines(&fs::read(self.root.join(file)).unwrap_or_default()) {
            let mut fields = line.split(|&b| b == b':');
            let name = fields.next().unwrap();
            if let Some(id) = fields.nth(1).and_then(|v| number(v).ok()) {
                table.entry(id).or_insert_with(|| Some(name.to_vec()));
            }
        }
        Names {
            table: table.into(),
            #[cfg(target_os = "linux")]
            lookup: self.is_live().then_some(if group {
                |id| bu_sys::accounts::group_by_id(id).map(|group| group.name)
            } else {
                |id| bu_sys::accounts::user_by_id(id).map(|user| user.name)
            }),
            #[cfg(not(target_os = "linux"))]
            lookup: None,
        }
    }
    fn account(&self, file: &str, id: u32) -> Result<Vec<u8>> {
        for line in lines(&fs::read(self.root.join(file))?) {
            let mut f = line.split(|&b| b == b':');
            let name = f.next().unwrap();
            if f.nth(1).and_then(|v| number(v).ok()) == Some(id) {
                return Ok(name.to_vec());
            }
        }
        #[cfg(target_os = "linux")]
        if self.is_live() {
            use bu_sys::accounts::Table;
            let table = if file == "etc/group" { Table::Groups } else { Table::Users };
            return Ok(table.name_of(id).unwrap_or_else(|| id.to_string().into_bytes()));
        }
        Ok(id.to_string().into_bytes())
    }
    /// proc_stat(5), including repeated rows and the older two-counter cpuN format.
    pub fn system_stat(&self) -> Result<Vec<(Vec<u8>, Vec<u64>)>> {
        lines(&self.read("stat")?)
            .map(|mut s| {
                let key = word(&mut s)?.to_vec();
                let values = s
                    .split(u8::is_ascii_whitespace)
                    .filter(|x| !x.is_empty())
                    .map(number)
                    .collect::<Result<_>>()?;
                Ok((key, values))
            })
            .collect()
    }
    fn counters(&self, file: &str) -> Result<Counters> {
        lines(&self.read(file)?)
            .map(|mut s| {
                let key = word(&mut s)?;
                Ok((
                    key.strip_suffix(b":").unwrap_or(key).to_vec(),
                    number(word(&mut s)?)?,
                ))
            })
            .collect()
    }
    /// proc_meminfo(5), in the file's units (kB or count).
    pub fn meminfo(&self) -> Result<Counters> {
        self.counters("meminfo")
    }
    pub fn vmstat(&self) -> Result<Counters> {
        self.counters("vmstat")
    }
    pub fn loadavg(&self) -> Result<Load> {
        let data = self.read("loadavg")?;
        let mut s = data.as_slice();
        let averages = [
            number(word(&mut s)?)?,
            number(word(&mut s)?)?,
            number(word(&mut s)?)?,
        ];
        let (mut runnable, mut total, mut newest) = (None, None, None);
        if !s.trim_ascii().is_empty() {
            let (r, t) = pair(word(&mut s)?, b'/')?;
            runnable = Some(number(r)?);
            total = Some(number(t)?);
            newest = Some(number(word(&mut s)?)?);
        }
        Ok(Load {
            averages,
            runnable,
            total,
            newest,
        })
    }
    pub fn net(&self, table: Net) -> Result<Vec<Socket>> {
        let name = match table {
            Net::Tcp => "tcp",
            Net::Tcp6 => "tcp6",
            Net::Udp => "udp",
            Net::Udp6 => "udp6",
            Net::Unix => "unix",
        };
        lines(&self.read(Path::new("net").join(name))?)
            .skip(1)
            .map(|mut s| {
                let unix = matches!(table, Net::Unix);
                let mut columns = Vec::new();
                while !s.trim_ascii_start().is_empty() && (!unix || columns.len() < 7) {
                    columns.push(word(&mut s)?.to_vec())
                }
                let inode = if !unix && columns.len() == 4 {
                    None
                } else {
                    Some(number(
                        columns.get(if unix { 6 } else { 9 }).ok_or_else(invalid)?,
                    )?)
                };
                Ok(Socket {
                    columns,
                    inode,
                    path: s.trim_ascii_start().to_vec(),
                })
            })
            .collect()
    }
}
/// proc_pid_stat(5) device encoding and Breenix procfs terminal assignments.
/// On macOS, major 16 is the pseudo-terminal slaves, /dev/ttysNNN. FreeBSD
/// numbers its devices as they appear, so there the system is asked first.
pub fn terminal(dev: u32) -> String {
    #[cfg(target_os = "freebsd")]
    if let Some(name) = bu_sys::procinfo::device_name(dev.into()) {
        return String::from_utf8_lossy(&name).into_owned();
    }
    let minor = (dev & 255) | ((dev >> 12) & 0xfff00);
    match ((dev >> 8) & 0xfff, minor) {
        (0, 0) => "?".into(),
        #[cfg(target_os = "macos")]
        (16, n) => format!("ttys{n:03}"),
        (5, 1) => "console".into(),
        (4, n @ ..64) => format!("tty{n}"),
        (136, n) => format!("pts/{n}"),
        (m, n) => {
            static DRIVERS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            let drivers =
                DRIVERS.get_or_init(|| fs::read_to_string("/proc/tty/drivers").unwrap_or_default());
            driven(drivers, m, n).unwrap_or_else(|| format!("{m}:{n}"))
        }
    }
}

/// The name of a serial or virtual terminal from proc(5) tty/drivers: a driver, its files,
/// their major number, and the range of their minor numbers.
fn driven(drivers: &str, major: u32, minor: u32) -> Option<String> {
    drivers.lines().find_map(|line| {
        let mut words = line.split_whitespace().skip(1);
        let name = words.next()?.strip_prefix("/dev/")?;
        let own = words.next()?.parse() == Ok(major);
        let range = words.next()?;
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        let (first, last): (u32, u32) = (first.parse().ok()?, last.parse().ok()?);
        (own && (first..=last).contains(&minor)).then(|| format!("{name}{}", minor - first))
    })
}

#[test]
fn a_serial_terminal_has_the_name_of_its_driver() {
    let drivers = "hvc                  /dev/hvc      229 0-7 system\n\
        serial               /dev/ttyS       4 64-67 serial\n";
    assert_eq!(driven(drivers, 4, 65).as_deref(), Some("ttyS1"));
    assert_eq!(driven(drivers, 229, 0).as_deref(), Some("hvc0"));
    assert_eq!(driven(drivers, 4, 68), None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_that_ends_while_it_is_read_is_absent() {
        assert_eq!(
            gone(io::Error::from_raw_os_error(3)).kind(),
            io::ErrorKind::NotFound
        );
        let denied = io::ErrorKind::PermissionDenied;
        assert_eq!(gone(denied.into()).kind(), denied);
    }
}
