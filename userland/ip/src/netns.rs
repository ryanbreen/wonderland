//! ip netns: ip-netns(8). A network namespace has a name while a file under
//! /run/netns is bound to it. setns(2), unshare(2), and rtnetlink(7)'s
//! namespace messages do the rest.
//!
//! setns(2) and unshare(2) move the calling thread alone, and a process that
//! a thread starts inherits the thread's namespaces. So whatever must leave
//! this command's own namespaces as they are runs in a thread of its own.
use crate::args::*;
use crate::out::Json;
use crate::{vrf, Ip};
use bu_diag::file_error;
use bu_netcfg::kernel::{Attrs, Message, Request, DUMP};
use bu_netcfg::netns::{self, DIRECTORY};
use bu_netcfg::netns::{file, under};
use bu_netcfg::{invalid, refuse, Net, Refusal, Result};
use bu_sys::watch::{Change, Watch};
use bu_sys::{disk, namespace, process::flock, unmount};
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

/// The type of an address family header with its padding, struct rtgenmsg.
const ANY: [u8; 4] = [0; 4];
pub const NEW: u16 = 88;
const DELETE: u16 = 89;
const GET: u16 = 90;
// Attributes of the namespace messages: the kernel's NETNSA_*.
const ID: u16 = 1;
const DESCRIPTOR: u16 = 3;
const TARGET: u16 = 4;
const CURRENT: u16 = 5;
// Flags of mount(2) and umount2(2).
const BIND: u64 = 1 << 12;
const RECURSIVE: u64 = 1 << 14;
const SLAVE: u64 = 1 << 19;
const SHARED: u64 = 1 << 20;
const DETACH: u32 = 2;
/// LOCK_EX of flock(2), which waits for its turn.
const EXCLUSIVE: i32 = 2;

const HELP: &str = "Usage: ip netns [list]
       ip netns add NAME
       ip netns attach NAME PID
       ip netns set NAME {NUMBER | auto}
       ip [-all] netns delete [NAME]
       ip netns identify [PID]
       ip netns pids NAME
       ip [-all] netns exec [NAME] COMMAND [ARGUMENT]...
       ip netns monitor
       ip netns list-id [target-nsid NUMBER] [nsid NUMBER]
";

pub fn mount(source: &OsStr, target: &OsStr, kind: &str, flags: u64) -> io::Result<()> {
    disk::attach(source, target, kind.as_ref(), flags, "".as_ref())
}
/// A fixture stands in for the kernel, which must not change then, and no
/// command must run in one of its namespaces.
pub fn real(net: &Net) -> Result<()> {
    match net.fixture() {
        true => Err(unsupported()),
        false => Ok(()),
    }
}
/// A file name's text in a diagnostic.
fn quoted(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}
/// Refuse a name that would lead out of the directory.
fn valid(name: &[u8]) -> Result<&[u8]> {
    if matches!(name, b"" | b"." | b"..") || name.contains(&b'/') || name.len() > 255 {
        return Err(say(&[b"Invalid netns name \"", name, b"\""], 255));
    }
    Ok(name)
}
fn name<'a>(words: &mut Words<'a>) -> Result<&'a [u8]> {
    valid(
        words
            .next()
            .ok_or_else(|| say(&[b"No netns name specified"], 1))?,
    )
}
/// The file that a setting of a link names: that of a name, or a path of any
/// other place.
pub fn named(net: &Net, word: &[u8]) -> PathBuf {
    match word.contains(&b'/') && !net.fixture() {
        true => std::ffi::OsString::from_vec(word.into()).into(),
        false => under(net, &file(word)),
    }
}
/// Whether there is a process with this number.
pub fn runs(net: &Net, id: u32) -> bool {
    net.fixture() || Path::new(&format!("/proc/{id}")).exists()
}
/// Move this thread to a named network namespace.
pub fn enter(net: &Net, name: &[u8]) -> Result<()> {
    netns::enter(net, name, 255)
}
/// The directory of files that take the place of those in /etc.
fn own_files(name: &[u8]) -> PathBuf {
    std::ffi::OsString::from_vec([b"/etc/netns/", name].concat()).into()
}
/// Whether a namespace has files of its own.
pub fn has_files(name: &[u8]) -> bool {
    own_files(name).is_dir()
}
/// Give this thread mounts of its own: the /sys of its network namespace,
/// and the files of /etc/netns/NAME over those in /etc. Mounts that the rest
/// of the system makes later still arrive.
pub fn dress(name: &[u8]) -> Result<()> {
    let failed = |what: &str| {
        let what = what.to_owned();
        move |e: io::Error| refuse(format!("{what} failed: {}\n", file_error(&e)), 255)
    };
    namespace::unshare(namespace::NEWNS).map_err(failed("unshare of the mount namespace"))?;
    let (none, root, sys) = (OsStr::new("none"), OsStr::new("/"), OsStr::new("/sys"));
    mount(none, root, "none", SLAVE | RECURSIVE).map_err(failed("\"mount --make-rslave /\""))?;
    // The old one shows the devices of the namespace it was mounted in.
    let _ = unmount(sys, DETACH);
    mount(OsStr::new("sysfs"), sys, "sysfs", 0).map_err(failed("mount of /sys"))?;
    let from = own_files(name);
    for entry in fs::read_dir(&from).into_iter().flatten().flatten() {
        let source = from.join(entry.file_name());
        let target = Path::new("/etc").join(entry.file_name());
        if let Err(e) = mount(source.as_os_str(), target.as_os_str(), "none", BIND) {
            let why = file_error(&e);
            let (from, to) = (quoted(&source), quoted(&target));
            let line = [b"Bind ", from, b" -> ", to, b" failed: ", why.as_bytes()];
            io::stderr()
                .lock()
                .write_all(&[&line.concat()[..], b"\n"].concat())?
        }
    }
    Ok(())
}
/// Read something from the /sys of this thread's network namespace, a named
/// one.
pub fn with_sys<T: Send>(name: &[u8], read: impl FnOnce() -> T + Send) -> Result<T> {
    apart(|| {
        dress(name)?;
        Ok(read())
    })
}
/// Run something in a thread, whose namespaces end with it.
fn apart<T: Send>(run: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().spawn_scoped(scope, run)?;
        thread
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("a thread failed")))
    })
}
pub fn exec_error(word: &OsStr, e: &io::Error) -> io::Error {
    let why = file_error(e);
    let what = [b"exec of \"", word.as_bytes(), b"\" failed: "].concat();
    say(&[&what, why.as_bytes()], 1)
}
/// Run a command, and come back.
pub fn start(command: &[&OsStr]) -> Result<ExitStatus> {
    Command::new(command[0])
        .args(&command[1..])
        .status()
        .map_err(|e| exec_error(command[0], &e))
}
/// What a command does to the batch that it is a line of: one that fails is one
/// failed line, whatever its status.
pub fn line(result: Result<()>) -> Result<()> {
    result.map_err(
        |e| match e.get_ref().and_then(|x| x.downcast_ref::<Refusal>()) {
            Some(r) => refuse(&r.text[..], 1),
            None => e,
        },
    )
}
pub fn success(status: ExitStatus) -> Result<()> {
    match status.success() {
        true => Ok(()),
        false => Err(refuse("", 1)),
    }
}
/// Run a command in a namespace, and come back.
fn run(net: &Net, name: &[u8], command: &[&OsStr]) -> Result<ExitStatus> {
    let back = vrf::leave(net)?;
    let result = apart(|| {
        enter(net, name)?;
        dress(name)?;
        start(command)
    });
    if let Some(group) = back {
        group.enter()?
    }
    result
}
/// Become a command in a namespace. This returns only on failure.
fn become_command(net: &Net, name: &[u8], command: &[&OsStr]) -> Result<()> {
    vrf::leave(net)?;
    enter(net, name)?;
    dress(name)?;
    let e = bu_sys::shell::Environment::current().exec(command);
    Err(exec_error(command[0], &e))
}

/// The namespaces that have a name, in order.
fn names(net: &Net) -> Result<Option<Vec<Vec<u8>>>> {
    let list = match fs::read_dir(under(net, Path::new(DIRECTORY))) {
        Ok(list) => list,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            let why = file_error(&e);
            return Err(refuse(format!("Cannot read {DIRECTORY}: {why}\n"), 1));
        }
    };
    let mut names = list
        .map(|entry| Ok(entry?.file_name().into_vec()))
        .collect::<Result<Vec<_>>>()?;
    names.sort();
    Ok(Some(names))
}
/// What identifies the namespace that a file stands for.
fn identity(path: impl AsRef<Path>) -> io::Result<(u64, u64)> {
    fs::metadata(path).map(|m| (m.dev(), m.ino()))
}
/// The name of the namespace that a process is in.
pub fn name_of(net: &Net, process: &[u8]) -> Result<Option<Vec<u8>>> {
    let wanted = identity(under(net, &network(process))).map_err(|e| unopened(&e))?;
    let names = names(net)?.unwrap_or_default();
    let same = |name: &Vec<u8>| identity(under(net, &file(name))).is_ok_and(|i| i == wanted);
    Ok(names.into_iter().find(same))
}
/// Whether a process is in the namespace of this one, or None where this user cannot tell.
pub fn shared(net: &Net, process: &[u8]) -> Option<bool> {
    let of = |process| identity(under(net, &network(process))).ok();
    Some(of(process)? == of(b"self")?)
}
/// The number of the namespace of this process.
pub fn own_number(net: &Net) -> Result<u64> {
    let own = identity(under(net, &network(b"self"))).map_err(|e| unopened(&e))?;
    Ok(own.1)
}
/// A process ID, as a name in proc(5).
fn process(word: &[u8]) -> bool {
    !word.is_empty() && word.iter().all(u8::is_ascii_digit)
}
fn network(process: &[u8]) -> PathBuf {
    let process = OsStr::from_bytes(process);
    Path::new("/proc").join(process).join("ns/net")
}
fn unopened(e: &io::Error) -> io::Error {
    let why = file_error(e);
    refuse(format!("Cannot open network namespace: {why}\n"), 1)
}

/// Make the directory of names, shared so that a name reaches the processes
/// that have mounts of their own. The first name mounts it, and a lock keeps
/// two of them from doing that at once.
fn prepare() -> Result<()> {
    let at = OsStr::new(DIRECTORY);
    let failed = |how: &str, what: &str| {
        let what = format!("mount --{how} {what} failed");
        move |e: io::Error| refuse(format!("{what}: {}\n", file_error(&e)), 1)
    };
    if let Err(e) = DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(DIRECTORY)
    {
        let why = file_error(&e);
        return Err(refuse(format!("mkdir {DIRECTORY} failed: {why}\n"), 1));
    }
    let lock = File::open(DIRECTORY).and_then(|dir| {
        flock(dir.as_fd(), EXCLUSIVE)?;
        Ok(dir)
    });
    let _lock = lock.map_err(|e| {
        let why = file_error(&e);
        refuse(format!("Cannot lock {DIRECTORY}: {why}\n"), 1)
    })?;
    let share = || mount(OsStr::new(""), at, "none", SHARED | RECURSIVE);
    match share() {
        // It is not a mount point yet.
        Err(e) if e.raw_os_error() == Some(22) => {
            mount(at, at, "none", BIND | RECURSIVE)
                .map_err(failed("bind", &format!("{DIRECTORY} {DIRECTORY}")))?;
            share()
        }
        other => other,
    }
    .map_err(failed("make-shared", DIRECTORY))
}
/// Name the network namespace of `process`, or a new one.
fn create(name: &[u8], process: Option<&[u8]>) -> Result<()> {
    prepare()?;
    let path = file(name);
    // The file is only a place to mount on, so nobody needs to read it.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o000)
        .open(&path)
        .map_err(|e| {
            let why = file_error(&e);
            let what = b"Cannot create namespace file \"";
            say(&[what, quoted(&path), b"\": ", why.as_bytes()], 1)
        })?;
    let bind = |source: &Path| {
        mount(source.as_os_str(), path.as_os_str(), "none", BIND).map_err(|e| {
            let why = file_error(&e);
            let (from, to) = (quoted(source), quoted(&path));
            say(
                &[b"Bind ", from, b" -> ", to, b" failed: ", why.as_bytes()],
                1,
            )
        })
    };
    let made = match process {
        Some(process) => bind(&network(process)),
        None => apart(|| {
            namespace::unshare(namespace::NEWNET).map_err(|e| {
                let why = file_error(&e);
                let what = b"Failed to create a new network namespace \"";
                say(&[what, name, b"\": ", why.as_bytes()], 1)
            })?;
            bind(Path::new("/proc/thread-self/ns/net"))
        }),
    };
    if made.is_err() {
        let _ = fs::remove_file(&path);
    }
    made
}
fn delete(net: &Net, name: &[u8]) -> Result<()> {
    let path = file(name);
    let removed = if net.fixture() {
        under(net, &path).symlink_metadata().map(drop)
    } else {
        // A name whose mount is gone can still be deleted.
        let _ = unmount(path.as_os_str(), DETACH);
        fs::remove_file(&path)
    };
    removed.map_err(|e| {
        let why = file_error(&e);
        let what = b"Cannot remove namespace file \"";
        say(&[what, quoted(&path), b"\": ", why.as_bytes()], 1)
    })?;
    real(net)
}

/// The number in an attribute. The kernel's -1 is no number.
fn number_in(attrs: &Attrs, kind: u16) -> Option<Option<u32>> {
    attrs.u32(kind).map(|n| i32::try_from(n).ok().map(|_| n))
}
fn attributes(m: &Message) -> Result<Attrs<'_>> {
    if !matches!(m.kind, NEW | DELETE) {
        return Err(invalid());
    }
    Attrs::parse(m.body.get(ANY.len()..).ok_or_else(invalid)?)
}
/// A number from 0 to the greatest that the kernel takes.
fn id(word: &[u8], option: &str) -> Result<u32> {
    if word.starts_with(b"-") && process(&word[1..]) {
        let why = format!("\"{option}\" value should be >= 0");
        return Err(wrong(word, &why));
    }
    let n = number(word).filter(|&n| n <= i32::MAX as u32);
    n.ok_or_else(|| wrong(word, &format!("\"{option}\" value is invalid")))
}

impl Ip<'_> {
    pub fn namespaces(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"list");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("list") || is("show") || matches!(command, b"lst" | b"ls") {
            self.namespace_list()
        } else if command.len() > 4 && is("list-id") {
            self.namespace_numbers(words)
        } else if is("help") {
            Err(refuse(HELP, 255))
        } else if is("add") {
            let name = name(&mut words)?;
            self.new_name()?;
            create(name, None)
        } else if is("set") {
            self.namespace_set(words)
        } else if is("delete") {
            self.namespace_delete(words)
        } else if is("identify") {
            self.namespace_identify(words)
        } else if is("pids") {
            self.namespace_processes(words)
        } else if is("exec") {
            self.namespace_exec(words)
        } else if is("monitor") {
            self.namespace_monitor()
        } else if is("attach") {
            let (Some(name), Some(process)) = (words.next(), words.next()) else {
                return Err(say(&[b"No netns name and PID specified"], 1));
            };
            let name = valid(name)?;
            if !self::process(process) {
                return Err(say(&[b"Invalid PID: ", process], 1));
            }
            self.new_name()?;
            create(name, Some(process))
        } else {
            Err(unknown(command, "netns"))
        }
    }
    /// Tell of each name as it is made and as it is deleted, until something
    /// ends this command.
    fn namespace_monitor(&mut self) -> Result<()> {
        real(self.net)?;
        let directory = Path::new(DIRECTORY);
        let _ = DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(directory);
        let failed = |e: io::Error| {
            let why = file_error(&e);
            refuse(format!("Cannot watch {DIRECTORY}: {why}\n"), 1)
        };
        let mut watch = Watch::new(directory).map_err(failed)?;
        self.w.flush()?;
        loop {
            for (change, name) in watch.next().map_err(failed)? {
                let what: &[u8] = match change {
                    Change::Made => b"add ",
                    Change::Removed => b"delete ",
                };
                self.w.write_all(&[what, &name, b"\n"].concat())?
            }
            self.w.flush()?
        }
    }
    /// A name made among the mounts that -netns gave this command would be
    /// seen by no other process.
    fn new_name(&self) -> Result<()> {
        real(self.net)?;
        if self.opt.dressed {
            let what = "a batch that uses the files of /etc/netns cannot name a namespace";
            return Err(refuse(format!("{what}\n"), 1));
        }
        Ok(())
    }

    /// The number that this namespace knows another one by.
    fn namespace_number(&mut self, name: &[u8]) -> Result<Option<u32>> {
        let Ok(file) = File::open(named(self.net, name)) else {
            return Ok(None);
        };
        let mut r = Request::new(GET, 0, &ANY);
        r.u32(DESCRIPTOR, file.as_raw_fd() as u32);
        for m in self.ask(r)? {
            if let Some(n) = number_in(&attributes(&m)?, ID) {
                return Ok(n);
            }
        }
        Ok(None)
    }
    /// The same, with a number of the kernel's choice for one that has none.
    /// None when no namespace has this name.
    pub fn numbered_namespace(&mut self, name: &[u8]) -> Result<Option<u32>> {
        if !named(self.net, name).exists() {
            return Ok(None);
        }
        if self.namespace_number(name)?.is_none() {
            self.number_namespace(name, u32::MAX)?
        }
        self.namespace_number(name)
    }
    /// The name of the namespace that a link's peer is in.
    pub fn namespace_name(&mut self, number: u32) -> Option<Vec<u8>> {
        if self.net.fixture() || !self.net.netlink() {
            return None;
        }
        if self.namespaces.is_none() {
            let names = names(self.net).ok().flatten();
            let mut known = vec![];
            for name in names.unwrap_or_default() {
                // A file that stands for no namespace has no number.
                if let Ok(Some(n)) = self.namespace_number(&name) {
                    known.push((n, name))
                }
            }
            self.namespaces = Some(known)
        }
        let known = self.namespaces.iter().flatten();
        known
            .into_iter()
            .find(|k| k.0 == number)
            .map(|k| k.1.clone())
    }

    fn namespace_list(&mut self) -> Result<()> {
        let Some(names) = names(self.net)? else {
            return Ok(());
        };
        for name in names {
            let number = if self.net.netlink() {
                self.namespace_number(&name).or_else(|e| {
                    // The rest of the list still has its numbers.
                    let refusal = e.get_ref().and_then(|x| x.downcast_ref::<Refusal>());
                    match refusal {
                        Some(r) => io::stderr().lock().write_all(&r.text).map(|_| None),
                        None => Err(e),
                    }
                })?
            } else {
                None
            };
            let mut row = self.out.row();
            row.text(&name);
            row.put("name", name);
            if let Some(n) = number {
                row.text(format!(" (id: {n})"));
                row.put("id", n)
            }
            self.out.emit(self.w, row)?
        }
        self.out.close(self.w)
    }
    fn namespace_numbers(&mut self, mut words: Words) -> Result<()> {
        let (mut target, mut wanted) = (None, None);
        while let Some(key) = words.next() {
            match key {
                b"target-nsid" => {
                    let n = id(words.value()?, "target-nsid")?;
                    once(&mut target, "target-nsid", key, n)?
                }
                b"nsid" => {
                    let n = id(words.value()?, "nsid")?;
                    once(&mut wanted, "nsid", key, n)?
                }
                _ => return Err(refuse(HELP, 255)),
            }
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        let flags = if wanted.is_some() { 0 } else { DUMP };
        let mut r = Request::new(GET, flags, &ANY);
        for (kind, n) in [(TARGET, target), (ID, wanted)] {
            if let Some(n) = n {
                r.u32(kind, n);
            }
        }
        for m in self.ask(r)? {
            self.number_row(&m)?
        }
        self.out.close(self.w)
    }
    /// A namespace's number, and its name if it has one.
    pub fn number_row(&mut self, m: &Message) -> Result<()> {
        let attrs = attributes(m)?;
        let Some(number) = number_in(&attrs, ID) else {
            return Ok(());
        };
        let mut row = self.out.row();
        if m.kind == DELETE {
            row.put("deleted", true);
            row.text("Deleted ")
        }
        let text = number.map_or("unassigned".into(), |n| n.to_string());
        row.text(format!("nsid {text} "));
        row.put("nsid", number.map_or(Json::from("unassigned"), Json::from));
        let current = number_in(&attrs, CURRENT);
        if let Some(current) = current {
            let text = current.map_or("unassigned".into(), |n| n.to_string());
            row.text(format!("current-nsid {text} "));
            row.put(
                "current-nsid",
                current.map_or(Json::from("unassigned"), Json::from),
            )
        }
        // The names are those of the numbers that this namespace gives.
        let own = current.unwrap_or(number);
        if let Some(name) = own.and_then(|n| self.namespace_name(n)) {
            row.text("(iproute2 netns name: ");
            row.text(&name);
            row.text(")");
            row.put("name", name)
        }
        self.out.emit(self.w, row)
    }
    fn namespace_set(&mut self, mut words: Words) -> Result<()> {
        let name = name(&mut words)?;
        let word = words
            .next()
            .ok_or_else(|| say(&[b"No nsid specified"], 1))?;
        let number = match word {
            b"auto" => u32::MAX,
            [b'-', rest @ ..] if process(rest) => id(word, "netnsid")?,
            _ => id(word, "").map_err(|_| wrong(word, "Invalid \"netnsid\" value"))?,
        };
        self.number_namespace(name, number)
    }
    fn number_namespace(&mut self, name: &[u8], number: u32) -> Result<()> {
        let file = File::open(named(self.net, name)).map_err(|e| unopened(&e))?;
        if !self.net.netlink() {
            return Err(unsupported());
        }
        let mut r = Request::new(NEW, 0, &ANY);
        r.u32(DESCRIPTOR, file.as_raw_fd() as u32).u32(ID, number);
        self.ask(r).map(drop)
    }
    fn namespace_delete(&mut self, mut words: Words) -> Result<()> {
        if !self.opt.all {
            return delete(self.net, name(&mut words)?);
        }
        let names = names(self.net)?.unwrap_or_default();
        names.iter().try_for_each(|name| delete(self.net, name))
    }
    fn namespace_identify(&mut self, mut words: Words) -> Result<()> {
        let given = words.next();
        if words.next().is_some() {
            return Err(say(&[b"extra arguments specified"], 1));
        }
        if let Some(word) = given.filter(|word| !process(word)) {
            let what = b"Specified string '";
            return Err(say(&[what, word, b"' is not a pid"], 1));
        }
        let found = name_of(self.net, given.unwrap_or(b"self"))?;
        self.w.write_all(&found.unwrap_or_default())?;
        writeln!(self.w)
    }
    fn namespace_processes(&mut self, mut words: Words) -> Result<()> {
        let file = under(self.net, &file(name(&mut words)?));
        let wanted = identity(file).map_err(|e| unopened(&e))?;
        let mut found = vec![];
        for entry in fs::read_dir(under(self.net, Path::new("/proc")))? {
            let name = entry?.file_name().into_vec();
            let namespace = under(self.net, &network(&name));
            // One that ends meanwhile, or that belongs to another user, has
            // no namespace to compare.
            if process(&name) && identity(namespace).is_ok_and(|i| i == wanted) {
                found.extend(number(&name))
            }
        }
        found.sort_unstable();
        for process in found {
            writeln!(self.w, "{process}")?
        }
        Ok(())
    }
    fn namespace_exec(&mut self, mut words: Words) -> Result<()> {
        let name = if self.opt.all {
            None
        } else {
            Some(name(&mut words)?)
        };
        let command: Vec<&OsStr> = words.0.iter().map(|word| OsStr::from_bytes(word)).collect();
        if command.is_empty() {
            return Err(say(&[b"No command specified"], 1));
        }
        self.w.flush()?;
        if let Some(name) = name {
            if !self.opt.batched {
                return become_command(self.net, name, &command);
            }
            return line(run(self.net, name, &command).and_then(success));
        }
        for name in names(self.net)?.unwrap_or_default() {
            real(self.net)?;
            self.w
                .write_all(&[b"\nnetns: ", &name[..], b"\n"].concat())?;
            self.w.flush()?;
            match run(self.net, &name, &command) {
                // A command that a signal ends stops the round.
                Ok(status) if status.code().is_none() => return Err(refuse("", 1)),
                Ok(_) => (),
                Err(e) => match e.get_ref().and_then(|x| x.downcast_ref::<Refusal>()) {
                    Some(r) => io::stderr().lock().write_all(&r.text)?,
                    None => return Err(e),
                },
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_netcfg::kernel::word;

    #[test]
    fn a_name_stays_in_its_directory() {
        let long = [b'x'; 256];
        for bad in [&b""[..], b".", b"..", b"../x", b"/x", b"a/b", &long] {
            assert!(valid(bad).is_err(), "{bad:?}");
        }
        for good in [&b"a"[..], b"...", b"a b", b"-x", &long[1..]] {
            assert_eq!(valid(good).unwrap(), good);
        }
    }

    #[test]
    fn a_number_below_zero_is_not_one() {
        let body = [&ANY[..], &[8, 0, ID as u8, 0], &[255; 4]].concat();
        let m = Message { kind: NEW, body };
        assert_eq!(word(&m.body, 8), Some(u32::MAX));
        let attrs = attributes(&m).unwrap();
        assert_eq!(
            (number_in(&attrs, ID), number_in(&attrs, CURRENT)),
            (Some(None), None)
        );
    }
}
