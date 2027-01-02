//! lsof(8). What is asked for selects processes, files, or both: any one of the lists is
//! enough, unless -a requires them all. Exclusions take priority.
#![forbid(unsafe_code)]
mod ends;
mod names;
mod network;
mod options;
mod output;
mod spared;
use bu_holds::{
    files_with,
    mounts::{Both, Mounts, Spaces},
    net::{Protocol, Socket, Sockets, View},
    patience::waits,
    quick::Wanted,
    uid, user, Care, File, Id, Place,
};
use bu_mount::Mount;
use bu_proc::{Proc, Stat};
use ends::{End, Ends};
use options::{Options, Repeat, Request};
use output::{Holder, Item, Table};
use std::{
    collections::{HashMap, HashSet},
    fs::Metadata,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const USAGE: &str = "\
Usage: lsof [OPTION]... [FILE]...
Which files (any one is enough, or all of them with -a; ^ leaves an item out):
  -p PID,...  -u USER,...  -g [PGID,...]  -c COMMAND or /PATTERN/[bix]
  -d FD,...   -i [4|6][TCP|UDP][@HOST][:PORT,...]  -sTCP:STATE,...  -U  -N
  +d DIR or +D DIR (-x [fl] crosses file systems and links)  +L COUNT  -K [i]
  -f or +f before FILE: a plain file, or a file system
  -b asks no server about a file, and -e or +e DIR nothing about the files on DIR
  -S [SECONDS] is how long to wait for a server, and -O waits without end
What to show:
  -E  +E  the other ends of pipes and sockets, or their files too
  -t  -F [FIELD...]  -l  -n  -P  -R  +L  -o [DIGITS]  -s  -H  -T [qs]  +c WIDTH
  +fg or +fG  the flags of open(2)      +m  the mounted file systems alone
  -r or +r [SECONDS][cCOUNT][mFORMAT]  -Q  -V  -w  -X  -h  -v
";

/// The names of the threads after the first of a process.
fn threads(p: &Proc, pid: u32) -> Vec<(u32, Vec<u8>)> {
    let tasks = p.tasks(pid).unwrap_or_default();
    let others = tasks.into_iter().filter(|&tid| tid != pid);
    others
        .filter_map(|tid| Some((tid, p.task_stat(pid, tid).ok()?.comm)))
        .collect()
}
/// What a descriptor of no table is, from the name of its protocol.
fn unknown(p: &Proc, id: u32, file: &File, skipped: bool) -> Option<Vec<u8>> {
    let raw = file.path.as_os_str().as_encoded_bytes();
    if p.native() || file.kind != "sock" || !raw.starts_with(b"socket:[") {
        return None;
    }
    if skipped {
        return Some(b"can't identify protocol (-X specified)".to_vec());
    }
    let fd = file.fd.trim_end_matches(['r', 'w', 'u']);
    let link = p.process(id).join("fd").join(fd);
    Some(protocol(&link).unwrap_or_else(|| b"can't identify protocol".to_vec()))
}
/// The name of a socket's protocol, which Linux keeps in an extended attribute.
#[cfg(not(target_os = "breenix"))]
fn protocol(link: &Path) -> Option<Vec<u8>> {
    let mut name = [0; 64];
    let read = bu_sys::xattr::path::get(link, false, b"system.sockprotoname", &mut name);
    if !matches!(read, Ok(n) if n > 0) {
        return None;
    }
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    Some([b"protocol: ", &name[..end]].concat())
}
/// bu-sys has no extended attributes for Breenix, so the protocol stays unnamed.
#[cfg(target_os = "breenix")]
fn protocol(_link: &Path) -> Option<Vec<u8>> {
    None
}

/// What a listing has found so far of the things it was asked for.
#[derive(Default)]
struct Found {
    tasks: bool,
    nfs: bool,
    pids: HashSet<u32>,
    users: HashSet<u32>,
    groups: HashSet<u32>,
    commands: HashSet<usize>,
}
/// Which files of a process belong in the listing.
#[derive(Clone, Copy, PartialEq)]
enum Reach {
    /// The process was asked for, so every file, or with -a what the file lists name.
    All,
    /// The files that a list names.
    Asked,
    /// None but the other ends of a file from elsewhere, for +E.
    Ends,
}
/// What -b, -e, and -S say of the files of one process.
struct Careful<'a> {
    spared: &'a spared::Spared,
    mounts: &'a Both<'a>,
}
impl Care for Careful<'_> {
    fn number(&self, place: &Place) -> Option<u64> {
        // -e and +e say enough about the name itself.
        let named = self.spared.by(place.path).is_some();
        (!named).then(|| self.spared.patience.number(place, self.mounts))?
    }
    fn spare(&self, place: &Place) -> bool {
        let silent = |mount: &Mount| self.spared.silent(mount);
        self.spared.by(place.path).is_some()
            || self.mounts.find(place, &silent).is_some()
            || self.spared.careful && self.mounts.foreign(place)
            || self.spared.patience.lost(place)
    }
    fn stat(&self, place: &Place) -> Option<Metadata> {
        self.spared.patience.file(place, self.mounts)
    }
}
struct Lister<'a> {
    p: &'a Proc,
    spaces: Spaces,
    sockets: Sockets,
    nfs: HashSet<(u64, u64)>,
    queues: HashSet<(u64, u64)>,
    found: Found,
    logins: HashMap<Option<u32>, Vec<u8>>,
    /// The mapped files by their names, which many processes share.
    mapped: HashMap<PathBuf, Option<Metadata>>,
    locks: HashMap<output::Lock, char>,
}
impl Lister<'_> {
    fn login(&mut self, id: Option<u32>) -> Vec<u8> {
        let login = self.logins.entry(id).or_insert_with(|| user(self.p, id));
        login.clone()
    }
    /// How far the files of a process may show, or None if none of them may.
    fn process(&mut self, o: &Options, s: &Stat, id: Option<u32>, tasks: bool) -> Option<Reach> {
        let group = s.field(5).and_then(|n| u32::try_from(n).ok());
        let user_in = |list: &[u32]| id.is_some_and(|id| list.contains(&id));
        let group_in = |list: &[u32]| group.is_some_and(|id| list.contains(&id));
        if o.pids.excluded.contains(&s.pid)
            || user_in(&o.users.excluded)
            || group_in(&o.groups.excluded)
            || o.other_commands.iter().any(|c| c.matches(&s.comm))
        {
            return None;
        }
        // For each kind of list: whether it was given, and whether the process is on it.
        let mut commands = false;
        for (index, command) in o.commands.iter().enumerate() {
            if command.matches(&s.comm) {
                commands = true;
                self.found.commands.insert(index);
            }
        }
        let lists = [
            (!o.pids.wanted.is_empty(), o.pids.wanted.contains(&s.pid)),
            (!o.users.wanted.is_empty(), user_in(&o.users.wanted)),
            (!o.groups.wanted.is_empty(), group_in(&o.groups.wanted)),
            (!o.commands.is_empty(), commands),
            (o.tasks == Some(true), tasks),
        ];
        self.found.pids.insert(s.pid);
        self.found.users.extend(id);
        self.found.groups.extend(group);
        if o.and {
            let all = lists.iter().all(|(given, hit)| !given || *hit);
            self.found.tasks |= all && tasks;
            return Some(if all { Reach::All } else { Reach::Ends });
        }
        self.found.tasks |= tasks;
        let any = lists.iter().any(|(given, hit)| *given && *hit);
        Some(if any { Reach::All } else { Reach::Asked })
    }
    /// The files of a process or a thread, with what is not to be asked about left alone.
    fn files(&self, o: &Options, id: u32) -> Vec<File> {
        let spared = &o.files.spared;
        let needed = spared.any() || o.ends.is_some();
        let mounts = Both::of(self.p, id, &spared.mounts, &self.spaces, needed);
        let silent = |mount: &Mount| spared.silent(mount);
        let care = Careful {
            spared,
            mounts: &mounts,
        };
        let view = View {
            p: self.p,
            pid: id,
            care: &care,
            patience: &spared.patience,
            mounts: &mounts,
        };
        let mut list = files_with(self.p, id, &care);
        for file in &mut list {
            if o.files.given() {
                let wanted = |inode| o.files.wants(inode);
                file.bound = self.sockets.bound(file, &view, &wanted);
            }
            file.system = match file.kind {
                "CHR" if needed => mounts.terminals(file),
                _ if file.spared => {
                    let mount = mounts.find(&file.place(), &silent);
                    mount.and_then(|m| m.device)
                }
                _ => None,
            };
            let device = file.id.map(|id| id.device);
            if file.kind == "REG" && device.is_some_and(|d| self.queues.contains(&d)) {
                file.kind = "PSXMQ";
            }
        }
        list
    }
    /// What a process has to use to be in the listing, if only some of the file lists decide and
    /// a first look at it can tell.
    fn first(&self, o: &Options) -> Option<Wanted> {
        let others = o.nfs || o.fewer_links.is_some() || o.descriptors.given();
        let every = o.some_process() || !o.some_file() || o.tasks.is_some() || o.ends.is_some();
        if others || every || o.files.spared.any() || self.p.native() {
            return None;
        }
        let mut wanted = o.files.wanted();
        let picked = |socket: &Socket| match socket {
            Socket::Inet(s) => o.internet.iter().any(|filter| filter.matches(s)),
            Socket::Unix { .. } => o.unix,
            _ => false,
        };
        wanted.sockets.extend(self.sockets.picked(picked));
        if o.files.given() {
            let asked = |inode| o.files.wants(inode);
            wanted.sockets.extend(self.sockets.named(&asked));
        }
        Some(wanted)
    }
    fn end(&self, file: &File) -> Option<End> {
        End::of(file, self.sockets.lookup(file), self.p.native())
    }
    /// The files of a process, or of one of its threads, that belong in the listing.
    fn items(
        &mut self,
        o: &mut Options,
        pid: u32,
        id: u32,
        files: Vec<File>,
        reach: Reach,
    ) -> Vec<Item> {
        let mut items = Vec::new();
        for mut file in files {
            // A mapped pathname can now refer to a replacement file.
            if file.fd == "mem" && !file.spared {
                if !self.mapped.contains_key(&file.path) {
                    let meta = o.files.spared.stat(&file.path).ok();
                    self.mapped.insert(file.path.clone(), meta);
                }
                let meta = self.mapped.get(&file.path).and_then(Option::as_ref);
                let same = meta.filter(|m| Some(Id::of(m)) == file.id);
                file.size = same.map(Metadata::len);
                file.links = same.map(MetadataExt::nlink);
            }
            let socket = self.sockets.lookup(&file);
            let fd = match file.fd.strip_suffix(['r', 'w', 'u']) {
                Some(fd) if fd.starts_with(|c: char| c.is_ascii_digit()) => fd,
                _ => &file.fd,
            };
            if socket.is_some_and(|s| !o.states.admits(s)) {
                continue;
            }
            let internet: Vec<usize> = match socket {
                Some(Socket::Inet(s)) => (0..o.internet.len())
                    .filter(|&i| o.internet[i].matches(s))
                    .collect(),
                _ => Vec::new(),
            };
            let hits = o.files.hits(&file, &self.sockets);
            let device = file.id.map(|id| id.device).or(file.system);
            let fewer = |most| file.kind != "sock" && file.links.is_some_and(|n| n < most);
            let lists = [
                (!o.internet.is_empty(), !internet.is_empty()),
                (o.unix, matches!(socket, Some(Socket::Unix { .. }))),
                (o.nfs, device.is_some_and(|d| self.nfs.contains(&d))),
                (o.fewer_links.is_some(), o.fewer_links.is_some_and(fewer)),
                (o.files.given(), !hits.is_empty()),
                (o.descriptors.given(), o.descriptors.select(fd)),
            ];
            let include = match reach {
                Reach::Ends => false,
                _ if o.and => lists.iter().all(|(given, hit)| !given || *hit),
                Reach::All => true,
                Reach::Asked => lists.iter().any(|(given, hit)| *given && *hit),
            };
            let end = o.ends.and_then(|_| self.end(&file));
            if !include {
                if o.ends == Some(true) && end.is_some() {
                    items.push(self.item(o, (pid, id), file, end, true));
                }
                continue;
            }
            for index in internet {
                o.internet[index].found = true;
            }
            if let Some(name) = o
                .files
                .shown(&hits)
                .filter(|_| socket.is_none() && !file.spared)
            {
                file.path = name.to_owned();
            }
            o.files.found(hits);
            self.found.nfs |= device.is_some_and(|d| self.nfs.contains(&d));
            items.push(self.item(o, (pid, id), file, end, false));
        }
        items
    }
    /// A file of the thread `id` of a process.
    fn item(
        &self,
        o: &Options,
        (pid, id): (u32, u32),
        mut file: File,
        end: Option<End>,
        extra: bool,
    ) -> Item {
        let row = self
            .sockets
            .lookup(&file)
            .zip(file.inode)
            .map(|(socket, inode)| o.display.row(socket, inode));
        let fallback = match row {
            None => unknown(self.p, id, &file, o.skip_internet),
            Some(_) => None,
        };
        let suffix = match file.spared {
            true => o.files.spared.mark(&mut file),
            false => Vec::new(),
        };
        // A lock is the whole process's, whichever thread took it.
        let held = file.id.map(|file| (pid, file.device, file.inode));
        Item {
            held: held.and_then(|held| self.locks.get(&held)).copied(),
            socket: row,
            fallback,
            file,
            end,
            extra,
            suffix,
        }
    }
}
/// One listing. Returns whether it had anything to show.
fn list(p: &Proc, o: &mut Options, out: &mut dyn Write, found: &mut Found) -> io::Result<bool> {
    let mut sockets = Sockets::default();
    if !o.skip_internet {
        // An ordinary listing can still show the raw descriptor link if
        // its table is unavailable. An explicit selection needs that table.
        for proto in [Protocol::Tcp, Protocol::Udp] {
            if let Err(e) = sockets.load_inet(p, proto) {
                if o.internet.iter().any(|filter| filter.accepts(proto)) {
                    return Err(e);
                }
            }
            sockets.load_inet6(p, proto);
        }
    }
    let others = !o.terse && !o.internet_only();
    if others || o.unix || o.files.given() || o.ends.is_some() {
        let _ = sockets.load_unix(p);
        sockets.load_others(p, !o.skip_internet);
        if o.files.given() {
            sockets.load_files(p);
        }
    }
    let mounts = Mounts::read(p, None);
    let mut lister = Lister {
        p,
        spaces: Spaces::new(p),
        sockets,
        nfs: mounts.devices(&["nfs", "nfs4"]),
        queues: mounts.devices(&["mqueue"]),
        found: std::mem::take(found),
        logins: HashMap::new(),
        mapped: HashMap::new(),
        locks: output::locks(&p.read("locks").unwrap_or_default()),
    };
    o.files.spared.patience.look(p, &mounts);
    o.files.spared.mounts = mounts;
    let (some_process, some_file) = (o.some_process(), o.some_file());
    let everything = !some_process && !some_file;
    let mut table = Vec::new();
    let mut ends = o.ends.map(|_| Ends::new(p.procfs() == Path::new("/proc")));
    let mut pids = p.pids()?;
    if o.only_numbered() && ends.is_none() {
        pids.retain(|pid| o.pids.wanted.contains(pid));
    }
    if let Some(first) = lister.first(o) {
        let spared = &o.files.spared;
        pids.retain(|&pid| {
            let mounts = Both::of(p, pid, &spared.mounts, &lister.spaces, false);
            let held = || first.held(p, pid, &spared.patience, &mounts);
            !first.empty() && held().is_none_or(|held| !held.is_empty())
        });
    }
    for s in p.among(pids, |s| !waits(s.pid))? {
        let user_id = uid(p, s.pid);
        let tasks = match o.tasks {
            Some(false) => Vec::new(),
            None if !everything => Vec::new(),
            // proc_pid_stat(5) has the number of threads.
            _ if s.field(20) == Some(1) => Vec::new(),
            _ => threads(p, s.pid),
        };
        let mut reach = lister.process(o, &s, user_id, !tasks.is_empty());
        if reach == Some(Reach::Asked) && everything {
            reach = Some(Reach::All);
        }
        if let (Some(Reach::Asked), false) = (reach, some_file) {
            reach = Some(Reach::Ends);
        }
        // Any process can hold the other end of a file.
        if ends.is_none() && matches!(reach, None | Some(Reach::Ends)) {
            continue;
        }
        let mut own = Some(lister.files(o, s.pid));
        if let Some(ends) = &mut ends {
            for file in own.iter().flatten() {
                if let Some(end) = lister.end(file) {
                    ends.add(end, s.pid, &s.comm, file);
                }
            }
        }
        let Some(reach) = reach else {
            continue;
        };
        let login = lister.login(user_id);
        let whole = std::iter::once(None).chain(tasks.into_iter().map(Some));
        for task in whole {
            let id = task.as_ref().map_or(s.pid, |(tid, _)| *tid);
            let files = own.take().unwrap_or_else(|| lister.files(o, id));
            let mut items = lister.items(o, s.pid, id, files, reach);
            if o.terse {
                // Files that may not be read say nothing about the process.
                items.retain(|item| item.file.kind != "unknown");
            }
            if items.is_empty() {
                continue;
            }
            let holder = Holder {
                pid: s.pid,
                task,
                parent: s.ppid,
                group: s.field(5).unwrap_or_default(),
                command: s.comm.clone(),
                user: user_id,
                login: login.clone(),
            };
            table.push((holder, items));
            if o.terse && ends.is_none() {
                break;
            }
        }
    }
    if let Some(ends) = &ends {
        let wanted = ends.wanted(table.iter().flat_map(|(_, items)| items));
        for (holder, items) in &mut table {
            items.retain(|item| {
                !item.extra || item.end.as_ref().is_some_and(|end| wanted.contains(end))
            });
            for item in items {
                let text = ends.text(holder.pid, item, o.command_width);
                item.suffix.extend(text);
            }
        }
        table.retain(|(_, items)| !items.is_empty());
    }
    let any = !table.is_empty();
    if o.terse {
        table.dedup_by_key(|(holder, _)| holder.pid);
    }
    let mut rows = Table::new(o);
    for (holder, items) in &table {
        match &o.fields {
            _ if o.terse => writeln!(out, "{}", holder.pid)?,
            Some(letters) => output::fields(out, o, letters, holder, items)?,
            None => rows.add(holder, items),
        }
    }
    rows.print(out)?;
    *found = lister.found;
    Ok(any)
}
/// What was asked for and is nowhere.
fn missing(p: &Proc, o: &Options, found: &Found) -> Vec<String> {
    let mut list = Vec::new();
    for (index, command) in o.commands.iter().enumerate() {
        if !found.commands.contains(&index) {
            list.push(format!("command not located: {}", command.text()));
        }
    }
    list.extend(o.files.missing());
    for filter in o.internet.iter().filter(|f| !f.found) {
        let text = String::from_utf8_lossy(&bu_holds::escaped(&filter.text)).into_owned();
        list.push(match text.is_empty() {
            true => "no Internet files located".into(),
            false => format!("Internet address not located: {text}"),
        });
    }
    if o.nfs && !found.nfs {
        list.push("no NFS files located".into());
    }
    let ids = [
        ("process ID", &o.pids.wanted, &found.pids),
        ("process group ID", &o.groups.wanted, &found.groups),
    ];
    for (what, wanted, seen) in ids {
        let absent = wanted.iter().filter(|id| !seen.contains(id));
        list.extend(absent.map(|id| format!("{what} not located: {id}")));
    }
    for id in o.users.wanted.iter().filter(|id| !found.users.contains(id)) {
        let login = user(p, Some(*id));
        let login = String::from_utf8_lossy(&bu_holds::escaped(&login)).into_owned();
        list.push(format!("login name (UID {id}) not located: {login}"));
    }
    if o.tasks == Some(true) && !found.tasks {
        list.push("no tasks located".into());
    }
    list
}
fn marker(repeat: &Repeat, fields: bool) -> String {
    let start = if fields { "m" } else { "" };
    let Some(format) = &repeat.marker else {
        return if fields { "m".into() } else { "=======".into() };
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let zone = bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
        .unwrap_or_else(|_| bu_time::Zone::utc());
    let text = bu_time::Timestamp::new(now.unwrap_or_default().as_secs() as i64, 0)
        .and_then(|time| zone.format(time, format))
        .unwrap_or_default();
    format!("{start}{text}")
}
fn run(p: &Proc, args: &[&[u8]], out: &mut dyn Write, err: &mut dyn Write) -> io::Result<u8> {
    let mut o = match options::parse(p, args, err)? {
        Request::List(options) => options,
        Request::Nothing => return Ok(1),
        Request::Help => {
            bu_diag::stdout(|out| out.write_all(USAGE.as_bytes()))?;
            return Ok(0);
        }
        Request::Version => {
            let version = bu_diag::version_line("lsof", env!("CARGO_PKG_VERSION"));
            bu_diag::stdout(|out| writeln!(out, "{version}"))?;
            return Ok(0);
        }
        Request::Mounts => {
            for mount in Mounts::read(p, None).0 {
                if let Some(device) = mount.device {
                    out.write_all(&output::printable(mount.target.as_bytes(), true))?;
                    writeln!(out, " 0x{:x}", output::packed(device))?;
                }
            }
            return Ok(0);
        }
        Request::Fields => {
            bu_diag::stdout(|out| {
                for (letter, text) in output::FIELDS {
                    writeln!(out, " {letter}  {text}")?;
                }
                writeln!(
                    out,
                    " 0  end each field with a null, and each set with a newline"
                )
            })?;
            return Ok(0);
        }
    };
    // Where no name is shown, none is asked for.
    let named = |letters: &Vec<u8>| letters.contains(&b'n');
    o.display.numeric_hosts |= o.terse || !o.fields.as_ref().is_none_or(named);
    let mut found = Found::default();
    let mut any = list(p, &mut o, out, &mut found)?;
    let warnings = o.warnings && !o.terse;
    o.files.spared.patience.warn("lsof", warnings, err)?;
    if let Some(repeat) = o.repeat.take() {
        let mut done = 1;
        while any || !repeat.until_none {
            writeln!(out, "{}", marker(&repeat, o.fields.is_some()))?;
            out.flush()?;
            if repeat.count.is_some_and(|count| done >= count) {
                break;
            }
            std::thread::sleep(Duration::from_secs(repeat.seconds));
            any = list(p, &mut o, out, &mut found)?;
            o.files.spared.patience.warn("lsof", warnings, err)?;
            done += 1;
        }
    }
    let missing = missing(p, &o, &found);
    if o.verbose {
        for text in &missing {
            writeln!(out, "lsof: {text}")?;
        }
    }
    Ok(u8::from(!missing.is_empty() && !o.quiet))
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    bu_sys::quiet_sigpipe();
    // What the caller left open is not a use of the file by lsof.
    let _ = bu_sys::accounts::session::close_from(3);
    let args = argv.skip(1).collect::<Vec<_>>();
    let args = args.iter().map(|a| a.as_bytes()).collect::<Vec<_>>();
    let p = Proc::new("/");
    let mut err = bu_sys::messages().lock();
    let mut out = io::BufWriter::new(bu_sys::stdout());
    let done = run(&p, &args, &mut out, &mut err).and_then(|status| {
        out.flush()?;
        Ok(status)
    });
    bu_holds::patience::finish(done.unwrap_or_else(|e| {
        let _ = out.flush();
        let _ = writeln!(err, "lsof: {}", bu_diag::file_error(&e));
        1
    }))
}
#[cfg(test)]
mod tests;
