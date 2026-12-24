//! lsof(8). What is asked for selects processes, files, or both: any one of the lists is
//! enough, unless -a requires them all. Exclusions take priority.
#![forbid(unsafe_code)]
mod names;
mod network;
mod options;
mod output;
use bu_holds::{
    files,
    net::{Protocol, Socket, Sockets},
    uid, user, File, Id,
};
use bu_proc::{Proc, Stat};
use options::{Options, Repeat, Request};
use output::{Holder, Item, Table};
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const USAGE: &str = "\
Usage: lsof [OPTION]... [FILE]...
Which files (any one is enough, or all of them with -a; ^ leaves an item out):
  -p PID,...  -u USER,...  -g [PGID,...]  -c COMMAND or /PATTERN/[bix]
  -d FD,...   -i [4|6][TCP|UDP][@HOST][:PORT,...]  -sTCP:STATE,...  -U  -N
  +d DIR or +D DIR (-x [fl] crosses file systems and links)  +L COUNT  -K [i]
  -f or +f before FILE: a plain file, or a file system
What to show:
  -t  -F [FIELD...]  -l  -n  -P  -R  +L  -o [DIGITS]  -s  -T [qs]  +c WIDTH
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
/// The devices of NFS mounts, from proc_pid_mountinfo(5).
fn nfs_devices(p: &Proc) -> HashSet<(u64, u64)> {
    let data = fs::read(p.procfs().join("self/mountinfo")).unwrap_or_default();
    let mut devices = HashSet::new();
    for line in String::from_utf8_lossy(&data).lines() {
        let Some((mount, system)) = line.split_once(" - ") else {
            continue;
        };
        if matches!(system.split(' ').next(), Some("nfs" | "nfs4")) {
            let device = mount.split(' ').nth(2).and_then(|v| v.split_once(':'));
            devices.extend(device.and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))));
        }
    }
    devices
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
    nfs: bool,
    pids: HashSet<u32>,
    users: HashSet<u32>,
    groups: HashSet<u32>,
    commands: HashSet<usize>,
}
struct Lister<'a> {
    p: &'a Proc,
    sockets: Sockets,
    nfs: HashSet<(u64, u64)>,
    found: Found,
}
impl Lister<'_> {
    /// Whether the process is wanted for itself, or None if none of its files may show.
    fn process(&mut self, o: &Options, s: &Stat, id: Option<u32>, tasks: bool) -> Option<bool> {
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
            return lists
                .iter()
                .all(|(given, hit)| !given || *hit)
                .then_some(true);
        }
        Some(lists.iter().any(|(given, hit)| *given && *hit))
    }
    /// The files of a process, or of one of its threads, that belong in the listing.
    fn items(&mut self, o: &mut Options, id: u32, wanted: bool) -> Vec<Item> {
        let mut items = Vec::new();
        for mut file in files(self.p, id) {
            // A mapped pathname can now refer to a replacement file.
            if file.fd == "mem" {
                let meta = fs::metadata(&file.path).ok();
                let same = meta.filter(|m| Some(Id::of(m)) == file.id);
                file.size = same.as_ref().map(fs::Metadata::len);
                file.links = same.as_ref().map(MetadataExt::nlink);
            }
            let socket = self.sockets.lookup(&file);
            let fd = match file.fd.strip_suffix(['r', 'w', 'u']) {
                Some(fd) if fd.starts_with(|c: char| c.is_ascii_digit()) => fd,
                _ => &file.fd,
            };
            let named = o.descriptors.given() && o.descriptors.names(fd);
            if o.descriptors.exclude && named || socket.is_some_and(|s| !o.states.admits(s)) {
                continue;
            }
            let internet: Vec<usize> = match socket {
                Some(Socket::Inet(s)) => (0..o.internet.len())
                    .filter(|&i| o.internet[i].matches(s))
                    .collect(),
                _ => Vec::new(),
            };
            let bound = match socket {
                Some(Socket::Unix { path, .. }) => Some(&path[..]),
                Some(_) => Some(&b""[..]),
                None => None,
            };
            let hits = o.files.hits(&file, bound);
            let device = file.id.map(|id| id.device);
            let fewer = |most| file.kind != "sock" && file.links.is_some_and(|n| n < most);
            let lists = [
                (!o.internet.is_empty(), !internet.is_empty()),
                (o.unix, matches!(socket, Some(Socket::Unix { .. }))),
                (o.nfs, device.is_some_and(|d| self.nfs.contains(&d))),
                (o.fewer_links.is_some(), o.fewer_links.is_some_and(fewer)),
                (o.files.given(), !hits.is_empty()),
                (o.descriptors.given() && !o.descriptors.exclude, named),
            ];
            let include = if o.and {
                lists.iter().all(|(given, hit)| !given || *hit)
            } else {
                wanted || lists.iter().any(|(given, hit)| *given && *hit)
            };
            if !include {
                continue;
            }
            for index in internet {
                o.internet[index].found = true;
            }
            o.files.found(hits);
            self.found.nfs |= device.is_some_and(|d| self.nfs.contains(&d));
            let row = socket
                .zip(file.inode)
                .map(|(socket, inode)| o.display.row(socket, inode));
            let fallback = match row {
                None => unknown(self.p, id, &file, o.skip_internet),
                Some(_) => None,
            };
            items.push(Item {
                socket: row,
                fallback,
                file,
            });
        }
        items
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
    if !o.terse || o.unix || o.files.given() {
        let _ = sockets.load_unix(p);
        sockets.load_others(p, !o.skip_internet);
    }
    let nfs = if o.nfs {
        nfs_devices(p)
    } else {
        HashSet::new()
    };
    let mut lister = Lister {
        p,
        sockets,
        nfs,
        found: std::mem::take(found),
    };
    let (some_process, some_file) = (o.some_process(), o.some_file());
    let everything = !some_process && !some_file;
    let mut table = Vec::new();
    let mut any = false;
    for s in p.select(|_| true)? {
        let user_id = uid(p, s.pid);
        let tasks = match o.tasks {
            Some(false) => Vec::new(),
            None if !everything => Vec::new(),
            _ => threads(p, s.pid),
        };
        let Some(hit) = lister.process(o, &s, user_id, !tasks.is_empty()) else {
            continue;
        };
        let wanted = hit || everything;
        if !wanted && !some_file {
            continue;
        }
        let login = user(p, user_id);
        let whole = std::iter::once(None).chain(tasks.into_iter().map(Some));
        for task in whole {
            let id = task.as_ref().map_or(s.pid, |(tid, _)| *tid);
            let mut items = lister.items(o, id, wanted);
            if o.terse {
                // Files that may not be read say nothing about the process.
                items.retain(|item| item.file.kind != "unknown");
            }
            if items.is_empty() {
                continue;
            }
            any = true;
            if o.terse {
                writeln!(out, "{}", s.pid)?;
                break;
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
            match &o.fields {
                Some(letters) => output::fields(out, o, letters, &holder, &items)?,
                None => table.push((holder, items)),
            }
        }
    }
    let mut rows = Table::new(o);
    for (holder, items) in &table {
        for item in items {
            rows.add(holder, item);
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
    let mut found = Found::default();
    let mut any = list(p, &mut o, out, &mut found)?;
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
    if let Err(e) = bu_sys::default_sigpipe() {
        eprintln!("lsof: {}", bu_diag::file_error(&e));
        return std::process::ExitCode::FAILURE;
    }
    let args = argv.skip(1).collect::<Vec<_>>();
    let args = args.iter().map(|a| a.as_bytes()).collect::<Vec<_>>();
    let mut err = io::stderr().lock();
    let mut out = io::BufWriter::new(io::stdout().lock());
    let result = run(&Proc::new("/"), &args, &mut out, &mut err).and_then(|status| {
        out.flush()?;
        Ok(status)
    });
    match result {
        Ok(status) => status.into(),
        Err(e) => {
            let _ = out.flush();
            let _ = writeln!(err, "lsof: {}", bu_diag::file_error(&e));
            1.into()
        }
    }
}
#[cfg(test)]
mod tests;
