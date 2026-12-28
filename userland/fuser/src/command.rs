//! psmisc fuser(1). Only process IDs go to stdout.
#[path = "network.rs"]
mod network;
use bu_holds::{
    escaped, files_with,
    mounts::{number, placed, remote, Both, Mounts, Spaces},
    net::{Names, Protocol, Sockets, View},
    patience::{waits, Patience},
    quick::{Hold, Wanted},
    uid, user, writes, Care, File, Id, Place,
};
use bu_proc::{Proc, Program, Stat};
use bu_sys::signal::{signame, LAST_NAMED, SIGIO, SIGKILL};
use network::{namespace, Query};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::{self, Metadata},
    io::{self, BufRead, Write},
    os::unix::{ffi::OsStrExt, fs::FileTypeExt},
    path::{Component, Path, PathBuf},
};

#[derive(Default)]
struct Options {
    all: bool,
    ask: bool,
    four: bool,
    kill: bool,
    /// Only names that something is mounted on.
    mounted: bool,
    signal: Option<i32>,
    silent: bool,
    six: bool,
    user: bool,
    verbose: bool,
    writers: bool,
}
enum Target {
    File(Id, Kind),
    /// The devices of a file system.
    System(Vec<(u64, u64)>),
    Network(Query),
}
/// What a file can be to a process.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Socket,
    Directory,
    /// Something that can be mapped too.
    Other,
}
struct Name<'a> {
    label: Vec<u8>,
    target: Target,
    /// Whether the target is what the name stands for, and not only what it seems to be.
    sure: bool,
    /// The path, which can be that of one command of a file that holds many, as `bu` does. The
    /// file's own name stands for all of them.
    program: Option<Program<'a>>,
    /// The mount that a verbose report shows as a user.
    mount: Option<OsString>,
    hits: Vec<(&'a Stat, Uses)>,
}
impl Name<'_> {
    /// Whether a process that uses the target in this way counts. One that runs another command of
    /// the same file does not.
    fn counts(&self, p: &Proc, pid: u32, access: u8) -> bool {
        self.program.as_ref().filter(|_| access == b'e').is_none_or(|program| {
            p.stat(pid).is_ok_and(|stat| program.is_meant(p, &stat))
        })
    }
}
/// The ways in which a process uses a target, and those of them that are certain. A report has
/// them all, and a signal goes only to a process with a certain one.
#[derive(Default)]
struct Uses {
    all: Vec<u8>,
    sure: Vec<u8>,
}
impl Uses {
    fn add(&mut self, access: u8, sure: bool) {
        for (list, counts) in [(&mut self.all, true), (&mut self.sure, sure)] {
            if counts && !list.contains(&access) {
                list.push(access);
            }
        }
    }
}
/// An option that wants one more word, or the end of the run.
enum Next {
    More,
    Space,
    Done,
}

/// The highest number that kill(2) takes.
const LAST: i32 = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    64
} else {
    LAST_NAMED
};
fn name_of(number: i32) -> &'static str {
    let name = signame(number);
    name.strip_prefix("SIG").unwrap_or(name)
}
/// The signal that a word such as TERM, SIGTERM, or 15 stands for.
fn signal_named(word: &[u8]) -> Option<i32> {
    if word.iter().all(u8::is_ascii_digit) {
        let number = std::str::from_utf8(word).ok()?.parse().ok()?;
        return (0..=LAST).contains(&number).then_some(number);
    }
    let word = word.strip_prefix(b"SIG").unwrap_or(word);
    if word == b"POLL" {
        return Some(SIGIO);
    }
    (1..=LAST_NAMED).find(|&n| name_of(n).as_bytes() == word)
}
fn list_signals() -> io::Result<()> {
    bu_diag::stdout(|out| writeln!(out, "{}", bu_sys::signal::list()))
}
const HELP: &str = "\
Usage: fuser [-aIiMsuvw] [-4 | -6] [-k [-SIGNAL]] [-c | -m | -n SPACE] NAME...
       fuser -l
List the processes that use each NAME: a file, a directory, a file system
with -m, or a TCP or UDP port with -n.

  -4, --ipv4            only IPv4 sockets
  -6, --ipv6            only IPv6 sockets
  -a, --all             show names that nothing uses, too
  -i, --interactive     with -k, ask before each process
  -I, --inode           compare inodes, as fuser always does
  -k, --kill            send KILL, or SIGNAL, to the processes
  -l, --list-signals    list the names of signals
  -m, -c, --mount       every user of the file systems that the names are on
  -M, --ismountpoint    only names that something is mounted on
  -n, --namespace SPACE  file, tcp, or udp
  -s, --silent          no report, only the exit status
  -u, --user            show the owner of each process
  -v, --verbose         show owner, access, and command
  -w                    with -k, only processes that have the file open to write
      --help            show this help
      --version         show the version

A port is PORT[,HOST[,PORT]], or PORT/tcp and PORT/udp without -n.
";
impl Options {
    /// The letters of a word that starts with a dash.
    fn letters(&mut self, word: &[u8], mount: &mut bool) -> io::Result<(Next, usize)> {
        for (i, b) in word.iter().enumerate() {
            match b {
                b'4' => self.four = true,
                b'6' => self.six = true,
                b'a' => self.all = true,
                b'c' | b'm' => *mount = true,
                b'f' | b'I' => {}
                b'h' => {
                    bu_diag::stdout(|out| out.write_all(HELP.as_bytes()))?;
                    return Ok((Next::Done, i));
                }
                b'i' => self.ask = true,
                b'k' => self.kill = true,
                b'l' => {
                    list_signals()?;
                    return Ok((Next::Done, i));
                }
                b'M' => self.mounted = true,
                b'n' => return Ok((Next::Space, i + 1)),
                b's' => self.silent = true,
                b'u' => self.user = true,
                b'v' => self.verbose = true,
                b'V' => {
                    bu_diag::print_version("fuser", env!("CARGO_PKG_VERSION"))?;
                    return Ok((Next::Done, i));
                }
                b'w' => self.writers = true,
                _ => {
                    let signal = b.is_ascii_uppercase() || b.is_ascii_digit();
                    let what = if signal { word } else { &word[i..=i] };
                    let what = String::from_utf8_lossy(&escaped(what)).into_owned();
                    return Err(io::Error::other(if signal {
                        format!("{what}: unknown signal; fuser -l lists signals")
                    } else {
                        format!("invalid option -- '{what}'")
                    }));
                }
            }
        }
        Ok((Next::More, 0))
    }
}
/// The file systems, of which some may not answer.
struct Systems {
    mounts: Mounts,
    spaces: Spaces,
    patience: Patience,
}
/// How to look at the files of one process.
struct Careful<'a> {
    systems: &'a Systems,
    mounts: Both<'a>,
    /// The devices of the files to find, or None where no file needs to be known by its inode.
    wanted: Option<&'a HashSet<(u64, u64)>>,
}
impl Care for Careful<'_> {
    fn number(&self, place: &Place) -> Option<u64> {
        self.wanted?;
        self.systems.patience.number(place, &self.mounts)
    }
    /// The device of a file on a server is in the table of mounts. The server itself has to say
    /// more only of files that could be one of those to find.
    fn spare(&self, place: &Place) -> bool {
        let Some(wanted) = self.wanted else {
            return true;
        };
        let patience = &self.systems.patience;
        let aside = |mount: &bu_mount::Mount| {
            remote(mount)
                && (mount.device.is_some_and(|device| !wanted.contains(&device))
                    || patience.silent(mount))
        };
        patience.lost(place) || self.mounts.find(place, &aside).is_some()
    }
    fn stat(&self, place: &Place) -> Option<Metadata> {
        self.systems.patience.file(place, &self.mounts)
    }
}
impl Systems {
    fn of(&self, p: &Proc, pid: u32) -> Both<'_> {
        Both::of(p, pid, &self.mounts, &self.spaces, false)
    }
    /// The number of the mount that a relative name starts from, if the path of the working
    /// directory leads to another one or nowhere.
    fn covered(&self, name: &Path) -> Option<u64> {
        if name.is_absolute() {
            return None;
        }
        let number = number(".".into()).ok()??;
        let here = std::env::current_dir().ok();
        let there = here.and_then(|here| self.mounts.over(&here)?.id);
        // Without a table there is nothing to compare it with.
        let known = self.mounts.any(&|mount| mount.id.is_some());
        (known && there != Some(number)).then_some(number)
    }
    /// The files of a process, with the device of each that its file system was not asked about,
    /// and the file of each socket if one of `sockets` has an inode number that is asked for.
    fn files(
        &self,
        p: &Proc,
        pid: u32,
        wanted: Option<&HashSet<(u64, u64)>>,
        (sockets, bound): (&Sockets, &HashSet<u32>),
    ) -> Vec<File> {
        let care = Careful {
            systems: self,
            mounts: self.of(p, pid),
            wanted,
        };
        let mut files = files_with(p, pid, &care);
        for file in files.iter_mut().filter(|f| f.spared && f.id.is_none()) {
            let mount = care.mounts.find(&file.place(), &remote);
            file.system = mount.and_then(|m| m.device);
        }
        if !bound.is_empty() {
            let view = View {
                p,
                pid,
                care: &care,
                patience: &self.patience,
                mounts: &care.mounts,
            };
            for file in &mut files {
                file.bound = sockets.bound(file, &view, &|inode| bound.contains(&inode));
            }
        }
        files
    }
}
/// The first mount of the device, or else the one that the path is below.
fn mount_of(mounts: &[bu_mount::Mount], id: Id, path: &Path) -> Option<OsString> {
    let first = mounts.iter().find(|m| m.device == Some(id.device));
    let above = || {
        let above = mounts.iter().filter(|m| path.starts_with(&m.target));
        above.max_by_key(|m| m.target.len())
    };
    Some(first.or_else(above)?.target.clone())
}
/// A name, and its protocol if it is a port. `space` is what -n said, where file is a word too.
fn operand(arg: &[u8], space: Option<Option<Protocol>>) -> (&[u8], Option<Protocol>) {
    if let Some(space) = space {
        return (arg, space);
    }
    // fuser(1) accepts a suffix only when it is unambiguous.
    let Some(i) = arg.iter().position(|&b| b == b'/') else {
        return (arg, None);
    };
    if let Ok(Some(proto)) = namespace(&arg[i + 1..]) {
        if i != 0
            && fs::symlink_metadata(OsStr::from_bytes(arg))
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            return (&arg[..i], Some(proto));
        }
    }
    (arg, None)
}
/// Ask about one process until the answer is one. The end of the input is no.
fn agreed(pid: u32, input: &mut dyn BufRead, err: &mut dyn Write) -> io::Result<bool> {
    loop {
        write!(err, "Kill process {pid} ? (y/N) ")?;
        err.flush()?;
        let mut line = vec![];
        input.read_until(b'\n', &mut line)?;
        match line.trim_ascii_start().first() {
            Some(b'y' | b'Y') => return Ok(true),
            Some(b'n' | b'N') | None => return Ok(false),
            _ => {}
        }
    }
}
/// Everything the command line says, or nothing where an option was all of it.
type Words<'a> = (Options, Vec<(&'a [u8], Option<Protocol>, bool)>);
fn words<'a>(args: &[&'a [u8]]) -> io::Result<Option<Words<'a>>> {
    let mut opts = Options::default();
    let mut operands = vec![];
    let mut space = None;
    // -m counts for the names after it.
    let mut mount = false;
    let mut words = args.iter().copied();
    while let Some(arg) = words.next() {
        let mut name = |arg, mount| {
            let (name, protocol) = operand(arg, space);
            operands.push((name, protocol, mount));
        };
        let letters: &[u8] = match arg {
            b"--" => {
                words.by_ref().for_each(|arg| name(arg, mount));
                break;
            }
            // psmisc 23.7 takes it and changes nothing.
            b"-" => continue,
            b"--all" => b"a",
            b"--help" => b"h",
            b"--inode" => b"I",
            b"--interactive" => b"i",
            b"--ipv4" => b"4",
            b"--ipv6" => b"6",
            b"--ismountpoint" => b"M",
            b"--kill" => b"k",
            b"--list-signals" => b"l",
            b"--mount" => b"m",
            b"--namespace" => b"n",
            b"--silent" => b"s",
            b"--user" => b"u",
            b"--verbose" => b"v",
            b"--version" => b"V",
            long if long.starts_with(b"--") => {
                if let Some(value) = long.strip_prefix(b"--namespace=") {
                    space = Some(namespace(value)?);
                    continue;
                }
                let long = String::from_utf8_lossy(&escaped(long)).into_owned();
                return Err(io::Error::other(format!("invalid option {long}")));
            }
            word => match word.strip_prefix(b"-") {
                Some(letters) => letters,
                None => {
                    name(arg, mount);
                    continue;
                }
            },
        };
        // 4 and 6 are options, even as the first of a number.
        if !matches!(letters.first(), Some(b'4' | b'6')) {
            if let Some(signal) = signal_named(letters) {
                opts.signal = Some(signal);
                continue;
            }
        }
        match opts.letters(letters, &mut mount)? {
            (Next::More, _) => {}
            (Next::Done, _) => return Ok(None),
            (Next::Space, at) => {
                let value = match &letters[at..] {
                    b"" => words
                        .next()
                        .ok_or_else(|| io::Error::other("namespace option requires an argument"))?,
                    value => value,
                };
                space = Some(namespace(value)?);
            }
        }
    }
    if operands.is_empty() {
        return Err(io::Error::other("no process specification given"));
    }
    if opts.all && opts.silent {
        return Err(io::Error::other(
            "all option cannot be used with silent option",
        ));
    }
    if opts.four && opts.six {
        return Err(io::Error::other(
            "you cannot search for only IPv4 and only IPv6 sockets at the same time",
        ));
    }
    if operands
        .iter()
        .any(|(_, space, mount)| *mount && space.is_some())
    {
        return Err(io::Error::other(
            "you can only use files with mountpoint options",
        ));
    }
    Ok(Some((opts, operands)))
}
/// The file that a name stands for, or nothing after a message.
fn file<'a>(
    name: &'a [u8],
    mount: bool,
    opts: &Options,
    systems: &Systems,
    err: &mut dyn Write,
) -> io::Result<Option<Name<'a>>> {
    let given = Path::new(OsStr::from_bytes(name));
    let (mounts, table) = (&systems.mounts, &systems.mounts.0);
    // For -m the table is enough where a server is mounted, which may not answer.
    let whole = std::path::absolute(given).unwrap_or_else(|_| given.to_owned());
    // A relative name starts from the working directory, which another file system can have been
    // mounted over since. Its path is that of the other one then, and nothing here goes by it.
    let covered = systems.covered(given);
    let above = match covered {
        Some(number) => table.iter().find(|m| m.id == Some(number)),
        None => mounts.over(&whole),
    };
    let server = above.filter(|m| mount && remote(m));
    // Whether the name is what the mount is on, and not something below it.
    let top = |m: &bu_mount::Mount| whole == Path::new(&m.target);
    let by_table = |m: &bu_mount::Mount| {
        let target: PathBuf = Path::new(&m.target).into();
        Some(Name {
            label: escaped(whole.as_os_str().as_bytes()),
            target: Target::System(vec![m.device?]),
            // A name below it can be a link to somewhere else, but the working directory is on
            // it wherever that is.
            sure: top(m) || covered.is_some() && given.components().eq([Component::CurDir]),
            program: None,
            mount: Some(target.into()),
            hits: vec![],
        })
    };
    if let Some(found) = server.filter(|m| top(m)).and_then(by_table) {
        return Ok(Some(found));
    }
    let place = Place {
        path: &whole,
        at: given,
        mount: covered,
        device: None,
    };
    let far = above.filter(|m| remote(m));
    // Where a signal can depend on what is mounted there, that and the attributes are of one
    // file, because the path can lead to another one at the next look.
    let seen = match covered {
        Some(_) => Some(systems.patience.ask(placed, far, &place)),
        None if opts.mounted => Some(systems.patience.name(placed, given, mounts)),
        None => None,
    };
    let (meta, seen) = match seen {
        Some(Ok((number, name, meta))) => (Ok(meta), Some((number, name))),
        Some(Err(e)) => (Err(e), None),
        None => (systems.patience.name(fs::metadata, given, mounts), None),
    };
    let silent = server.filter(|m| meta.is_err() && systems.patience.silent(m));
    if let Some(found) = silent.filter(|_| !opts.mounted).and_then(by_table) {
        return Ok(Some(found));
    }
    let shown = match (&meta, &seen) {
        // Nothing asks again for a name that had no answer.
        (Err(_), _) if systems.patience.any() => whole.clone(),
        // The path would lead through what is there now.
        _ if covered.is_some() => whole.clone(),
        (_, Some((_, name))) => name.clone(),
        _ => fs::canonicalize(given).unwrap_or_else(|_| given.to_owned()),
    };
    let label = escaped(shown.as_os_str().as_bytes());
    let on = match &seen {
        // It can be another mount below a covered directory, which has no other name.
        Some((number, name)) => mounts.point(*number, name),
        None if covered.is_some() => above.is_some_and(top),
        None => mounts.top(&shown),
    };
    if let Err(e) = &meta {
        if e.kind() == io::ErrorKind::NotFound {
            err.write_all(b"Specified filename ")?;
            err.write_all(&label)?;
            writeln!(err, " does not exist.")?;
        } else {
            err.write_all(&label)?;
            writeln!(err, ": {}", bu_diag::file_error(e))?;
        }
    }
    if opts.mounted && !on {
        err.write_all(b"Specified filename ")?;
        err.write_all(&label)?;
        writeln!(err, " is not a mountpoint.")?;
        return Ok(None);
    }
    let Ok(meta) = meta else {
        if opts.all {
            err.write_all(&label)?;
            writeln!(err, ":")?;
        }
        return Ok(None);
    };
    let id = Id::of(&meta);
    let one = !mount && meta.is_file() && given.file_name() != Some(OsStr::new("bu"));
    let program = one.then(|| Program::new(given, meta.clone()));
    let block = meta.file_type().is_block_device();
    let (target, mount) = if mount && block {
        // Files can have another device number than their disk, as on btrfs. A mount that has
        // the number needs no look, and whoever serves files by FUSE can name any source.
        let own = Id::device_of(&meta);
        let named = |m: &&bu_mount::Mount| shown == Path::new(&m.source) && !remote(m);
        let of = |m: &&bu_mount::Mount| m.device == Some(own) || named(m);
        let mut devices = vec![own];
        let seen = table.iter().filter(|m| m.device != Some(own) && named(m));
        devices.extend(seen.filter_map(|m| mounts.files_on(m, &systems.patience)));
        let first = table.iter().find(of).map(|m| m.target.clone());
        (Target::System(devices), first)
    } else if mount {
        (Target::System(vec![id.device]), mount_of(table, id, &shown))
    } else {
        let kind = match meta.file_type() {
            kind if kind.is_socket() => Kind::Socket,
            kind if kind.is_dir() => Kind::Directory,
            _ => Kind::Other,
        };
        (Target::File(id, kind), on.then(|| shown.into()))
    };
    Ok(Some(Name {
        label,
        target,
        sure: true,
        program,
        mount,
        hits: vec![],
    }))
}
pub(super) fn run(
    p: &Proc,
    args: &[&[u8]],
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
    mut signal: impl FnMut(i32, i32) -> io::Result<()>,
) -> io::Result<u8> {
    let Some((opts, operands)) = words(args)? else {
        return Ok(0);
    };
    let number = opts.signal.unwrap_or(SIGKILL);
    let mounts = Mounts::read(p, None);
    let mut patience = Patience::default();
    patience.look(p, &mounts);
    let systems = Systems {
        mounts,
        spaces: Spaces::new(p),
        patience,
    };
    let six = (opts.four || opts.six).then_some(opts.six);
    let mut targets = vec![];
    let mut names = None;
    let mut protocols = vec![];
    for (name, proto, mount) in operands {
        let Some(proto) = proto else {
            targets.extend(file(name, mount, &opts, &systems, err)?);
            continue;
        };
        let Some(query) = Query::parse(
            proto,
            name,
            names.get_or_insert_with(|| Names::read(p)),
            six,
            err,
        )?
        else {
            continue;
        };
        let mut label = escaped(name);
        label.push(b'/');
        label.extend(proto.name().as_bytes());
        if !protocols.contains(&proto) {
            protocols.push(proto);
        }
        targets.push(Name {
            label,
            target: Target::Network(query),
            sure: true,
            program: None,
            mount: None,
            hits: vec![],
        });
    }
    if targets.is_empty() {
        return Ok(1);
    }
    let mut sockets = Sockets::default();
    for proto in protocols {
        if !opts.six {
            sockets.load_inet(p, proto)?;
        }
        if !opts.four {
            sockets.load_inet6(p, proto);
        }
    }
    if targets
        .iter()
        .any(|n| matches!(n.target, Target::File(_, Kind::Socket)))
    {
        // Without the table a socket is in use only where a path leads to it.
        let _ = sockets.load_unix(p);
        sockets.load_files(p);
    }
    let uses = |pid: u32, held: &[File], name: &Name| {
        let mut uses = Uses::default();
        for f in held {
            // Whether it is the target, and whether something says so but a name or a guess.
            let (found, sure) = match &name.target {
                Target::Network(query) => {
                    let socket = sockets.lookup(f);
                    (socket.is_some_and(|socket| query.matches(socket)), true)
                }
                Target::System(devices) => {
                    let device = f.id.map(|id| id.device).or(f.system);
                    // Without either, only its name says what it is on, and that can be the name
                    // of what is mounted over it.
                    let told = f.id.is_some() || f.mount.is_some();
                    (device.is_some_and(|device| devices.contains(&device)), told)
                }
                Target::File(target, _) => match f.bound {
                    Some((id, sure)) => (id == *target, sure),
                    None => (f.id == Some(*target), true),
                },
            };
            if found && name.counts(p, pid, f.access) {
                uses.add(f.access, sure && name.sure);
            }
        }
        uses
    };
    // The same of what the kernel told at once, all of which is certain.
    let written = opts.verbose || opts.writers;
    let told = |pid: u32, held: &[Hold], name: &Name| {
        let mut uses = Uses::default();
        for hold in held {
            let socket = || sockets.numbered(hold.id.inode).filter(|_| hold.socket);
            let found = match &name.target {
                Target::Network(query) => socket().is_some_and(|socket| query.matches(socket)),
                Target::System(devices) => devices.contains(&hold.id.device),
                Target::File(target, _) => hold.id == *target,
            };
            if !found || !name.counts(p, pid, hold.access) {
                continue;
            }
            // Nothing else tells how a file is open.
            let access = match hold.fd {
                Some(fd) if written && writes(p, pid, fd) => b'F',
                _ => hold.access,
            };
            uses.add(access, name.sure);
        }
        uses
    };
    let mut wanted = None;
    let mut bound = HashSet::new();
    let mut first = Wanted::default();
    for name in &targets {
        match &name.target {
            Target::File(id, kind) => {
                wanted.get_or_insert_with(HashSet::new).insert(id.device);
                // As many of its bits as the kernel tells of a socket.
                bound.extend((*kind == Kind::Socket).then_some(id.inode as u32));
                first.files.insert(*id);
                first.mapped |= *kind == Kind::Other;
            }
            Target::System(devices) => {
                let wanted = wanted.get_or_insert_with(HashSet::new);
                // Only macOS and FreeBSD have no number of the mount that a file is on.
                wanted.extend(devices.iter().filter(|_| p.native()));
                first.devices.extend(devices);
            }
            Target::Network(query) => first
                .sockets
                .extend(sockets.picked(|socket| query.matches(socket))),
        }
    }
    if !bound.is_empty() {
        let asked = |inode| bound.contains(&inode);
        first.sockets.extend(sockets.named(&asked));
    }
    // macOS and FreeBSD give the sockets with the descriptors, and have no table of them.
    let nobody = first.empty() && !p.native();
    let mut pids = if nobody { vec![] } else { p.pids()? };
    let own = std::process::id();
    pids.retain(|&pid| pid != own && !waits(pid) && pid > 0 && i32::try_from(pid).is_ok());
    let files = |pid: u32| systems.files(p, pid, wanted.as_ref(), (&sockets, &bound));
    // How each process uses the names, for those that use one.
    let mut users = HashMap::new();
    pids.retain(|&pid| {
        let held = first.held(p, pid, &systems.patience, &systems.of(p, pid));
        // A socket and the file that it is bound to are two things.
        let bound = |held: &Vec<Hold>| !bound.is_empty() && held.iter().any(|hold| hold.socket);
        let list: Vec<Uses> = match held.filter(|held| !bound(held)) {
            Some(held) if held.is_empty() => return false,
            Some(held) => targets.iter().map(|name| told(pid, &held, name)).collect(),
            None => {
                let held = files(pid);
                targets.iter().map(|name| uses(pid, &held, name)).collect()
            }
        };
        let any = list.iter().any(|uses| !uses.all.is_empty());
        if any {
            users.insert(pid, list);
        }
        any
    });
    let processes = p.among(pids, |_| true)?;
    for s in &processes {
        let list = users.remove(&s.pid).unwrap_or_default();
        for (name, uses) in targets.iter_mut().zip(list) {
            if !uses.all.is_empty() {
                name.hits.push((s, uses));
            }
        }
    }
    systems.patience.warn("fuser", !opts.silent, err)?;
    let mut failed = false;
    let mut header = false;
    let mut signaled = HashSet::new();
    let mut found = false;
    let mut lost: Option<io::Error> = None;
    // psmisc 23.7 in the pinned image: with stdout closed (EBADF, the suite's
    // bcapture record closed-stdout), or its reader gone under an ignored
    // SIGPIPE (EPIPE), the reference keeps its stderr table and status. Any
    // other failure, a full disk included, is reported after the table and the
    // signals.
    let mut put = |word: &str| {
        if lost.is_some() {
            return;
        }
        if let Err(e) = write!(out, "{word:>6}").and_then(|()| out.flush()) {
            if e.kind() != io::ErrorKind::BrokenPipe
                && e.raw_os_error() != Some(bu_sys::errno::EBADF)
            {
                lost = Some(e)
            }
        }
    };
    for name in &targets {
        let mount = name.mount.as_ref().filter(|_| opts.verbose);
        let used = mount.is_some() || !name.hits.is_empty();
        found |= used;
        if !opts.silent && (used || opts.all) {
            if opts.verbose && !header {
                writeln!(err, "                     USER        PID ACCESS COMMAND")?;
                header = true
            }
            err.write_all(&name.label)?;
            write!(err, ":")?;
            // bcapture --linux, psmisc 23.7: file and socket labels occupy
            // 20 columns. Under -v a wider label ends its line, and the
            // row starts after 20 spaces on the next (pinned image).
            let label = name.label.len() + 1;
            if used && opts.verbose && label > 20 {
                write!(err, "\n{:20}", "")?;
            } else if used {
                write!(err, "{:pad$}", "", pad = 20usize.saturating_sub(label))?;
            }
            let mut first = true;
            // The user column is 8 wide and a space follows it, so the PID on
            // stdout ends under the header's PID.
            let mut user_column = |err: &mut dyn Write, login: &[u8]| {
                if !std::mem::take(&mut first) {
                    write!(err, "{:20}", "")?;
                }
                write!(err, " ")?;
                err.write_all(login)?;
                write!(
                    err,
                    "{:pad$} ",
                    "",
                    pad = 8usize.saturating_sub(login.len())
                )
            };
            let owner = |err: &mut dyn Write, login: &[u8]| {
                if opts.user {
                    write!(err, "(")?;
                    err.write_all(login)?;
                    write!(err, ")")?;
                }
                Ok::<_, io::Error>(())
            };
            if let Some(mount) = mount {
                let login = escaped(&user(p, Some(0)));
                user_column(err, &login)?;
                put("kernel");
                write!(err, " mount ")?;
                owner(err, &login)?;
                err.write_all(&escaped(mount.as_bytes()))?;
                writeln!(err)?;
            }
            for (s, Uses { all: access, .. }) in &name.hits {
                let login = if opts.verbose || opts.user {
                    escaped(&user(p, uid(p, s.pid)))
                } else {
                    vec![]
                };
                if opts.verbose {
                    user_column(err, &login)?;
                }
                put(&s.pid.to_string());
                if opts.verbose {
                    write!(err, " ")?
                }
                for &ch in b"fFrcem" {
                    if ch == b'F' && opts.verbose {
                        continue;
                    }
                    if ch == b'f' && access.contains(&b'F') && opts.verbose {
                        err.write_all(b"F")?
                    } else if access.contains(&ch) {
                        if opts.verbose || !matches!(ch, b'f' | b'F') {
                            err.write_all(&[ch])?
                        }
                    } else if opts.verbose {
                        err.write_all(b".")?
                    }
                }
                if opts.verbose {
                    write!(err, " ")?;
                }
                owner(err, &login)?;
                if opts.verbose {
                    err.write_all(&escaped(&s.comm))?;
                    writeln!(err)?
                }
            }
            if !opts.verbose || !used {
                writeln!(err)?
            }
        }
        if !opts.kill {
            continue;
        }
        for (s, access) in &name.hits {
            let chosen = |access: &[u8]| match opts.writers {
                true => access.contains(&b'F'),
                false => !access.is_empty(),
            };
            if !chosen(&access.all) || signaled.contains(&s.pid) {
                continue;
            }
            if !chosen(&access.sure) {
                write!(err, "fuser: process {} left alone: it may not use ", s.pid)?;
                err.write_all(&name.label)?;
                writeln!(err)?;
                failed = true;
                continue;
            }
            if opts.ask && !agreed(s.pid, input, err)? {
                continue;
            }
            // Look again immediately before kill(2): whether the process still uses the file,
            // open to write if that was asked for, and by its start in proc_pid_stat(5) whether it is still the same process.
            let same = chosen(&uses(s.pid, &files(s.pid), name).sure)
                && s.field(22).is_some()
                && p.stat(s.pid)
                    .is_ok_and(|now| now.pid == s.pid && now.field(22) == s.field(22));
            if !same {
                // It can still use the next name.
                writeln!(err, "fuser: process {} changed during lookup", s.pid)?;
                failed = true;
                continue;
            }
            signaled.insert(s.pid);
            if let Err(e) = signal(s.pid as i32, number) {
                writeln!(err, "fuser: {}: {}", s.pid, bu_diag::file_error(&e))?;
                failed = true
            }
        }
    }
    if let Some(e) = lost {
        writeln!(err, "fuser: write error: {}", bu_diag::file_error(&e))?;
        return Ok(1);
    }
    let idle = opts.kill && signaled.is_empty();
    Ok(u8::from(!found || failed || idle))
}
