//! lslocks(8) of util-linux 2.41.5, from its manual page and its output. The locks are those of
//! proc_locks(5), and proc_pid_fdinfo(5) tells who has a locked file open.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use bu_proc::Proc;
use bu_table::{Column, Format, Kind, Table};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::MetadataExt,
        },
    },
    process::ExitCode,
};

const fn right(name: &'static str, least: usize) -> Column {
    Column { right: true, least, ..Column::text(name) }
}
const fn wide(name: &'static str, least: usize) -> Column {
    Column { least, ..Column::text(name) }
}
/// Each column, and its type and meaning for --list-columns.
const COLUMNS: [(Column, &str, &str); 13] = [
    (wide("COMMAND", 15), "<string>", "command of the process holding the lock"),
    (Column::number("PID", 5), "<integer>", "PID of the process holding the lock"),
    (right("TYPE", 5), "<string>", "kind of lock"),
    (right("SIZE", 4), "<string|number>", "size of the lock, use <number> if --bytes is given"),
    (Column::number("INODE", 5), "<integer>", "inode number"),
    (wide("MAJ:MIN", 6), "<string>", "major:minor device number"),
    (wide("MODE", 5), "<string>", "lock access mode"),
    (Column::flag("M"), "<boolean>", "mandatory state of the lock: 0 (none), 1 (set)"),
    (Column::number("START", 10), "<integer>", "relative byte offset of the lock"),
    (Column::number("END", 10), "<integer>", "ending offset of the lock"),
    (Column { cut: true, ..Column::text("PATH") }, "<string>", "path of the locked file"),
    (Column::number("BLOCKER", 1), "<integer>", "PID of the process blocking the lock"),
    (Column { kind: Kind::Lines, ..Column::text("HOLDERS") }, "<string>", "holders of the lock"),
];
const USUAL: &[u8] = b"COMMAND,PID,TYPE,SIZE,MODE,M,START,END,PATH";

#[derive(Clone)]
struct Lock {
    id: String,
    waiting: bool,
    kind: String,
    mandatory: bool,
    mode: String,
    pid: i64,
    device: (u64, u64),
    inode: u64,
    start: u64,
    end: u64,
}
impl Lock {
    /// A line of proc_locks(5). A lock without a file has none of its numbers, and is left out.
    fn parse(line: &[u8]) -> Option<Self> {
        let mut fields = std::str::from_utf8(line).ok()?.split_ascii_whitespace().peekable();
        let id = fields.next()?.strip_suffix(':')?.into();
        let waiting = fields.next_if_eq(&"->").is_some();
        let kind = fields.next()?.into();
        let mandatory = fields.next()? == "MANDATORY";
        let mode = fields.next()?.into();
        let pid = fields.next()?.parse().ok()?;
        let mut key = fields.next()?.split(':');
        let mut hex = || u64::from_str_radix(key.next()?, 16).ok();
        let device = (hex()?, hex()?);
        let inode = key.next()?.parse().ok()?;
        let start = fields.next()?.parse().ok()?;
        let end = match fields.next()? {
            "EOF" => 0,
            n => n.parse().ok()?,
        };
        Some(Self { id, waiting, kind, mandatory, mode, pid, device, inode, start, end })
    }

    /// Whether this is the same lock, which proc_pid_fdinfo(5) numbers in another way.
    fn is(&self, other: &Self) -> bool {
        let of = |lock: &Self| (lock.pid, lock.device, lock.inode, lock.start, lock.end);
        of(self) == of(other) && self.kind == other.kind && self.mode == other.mode
    }
}

/// A process that has a locked file open.
struct Holder {
    pid: u32,
    fd: String,
    lock: Lock,
}

/// An open file of a process.
struct Open {
    device: (u64, u64),
    inode: u64,
    path: Vec<u8>,
    size: u64,
}

struct System<'a> {
    proc: &'a Proc,
    holders: Option<Vec<Holder>>,
    files: BTreeMap<u32, Vec<Open>>,
    mounts: Option<Vec<bu_mount::Mount>>,
}
impl System<'_> {
    /// Every process that may be read, with the locks of the files that it has open.
    fn holders(&mut self, lock: &Lock) -> impl Iterator<Item = &Holder> {
        let proc = self.proc;
        let holders = self.holders.get_or_insert_with(|| {
            let mut found = Vec::new();
            for pid in proc.pids().unwrap_or_default() {
                let mut numbers = names(proc, pid, "fdinfo");
                numbers.sort_by_key(|name| name.parse::<u32>().unwrap_or(u32::MAX));
                for fd in numbers {
                    let text = fs::read(proc.process(pid).join("fdinfo").join(&fd)).unwrap_or_default();
                    let locks = text.split(|&b| b == b'\n').filter_map(|line| Lock::parse(line.strip_prefix(b"lock:")?));
                    found.extend(locks.map(|lock| Holder { pid, fd: fd.clone(), lock }));
                }
            }
            found
        });
        let lock = lock.clone();
        holders.iter().filter(move |holder| !lock.waiting && holder.lock.is(&lock))
    }

    /// A process for each open file that has this lock. Two of them can have the same lock for
    /// reading, and processes that fork share one.
    fn owners(&mut self, lock: &Lock) -> Vec<u32> {
        let mut files: Vec<(u32, u32)> = Vec::new();
        for holder in self.holders(lock) {
            let file = (holder.pid, holder.fd.parse().unwrap_or(u32::MAX));
            // Who may read the locks of a process may compare its files too.
            if !files.iter().any(|&known| bu_sys::namespace::same_open_file(known, file).unwrap_or(false)) {
                files.push(file);
            }
        }
        files.into_iter().map(|(pid, _)| pid).collect()
    }

    /// The file that is locked, as the process has it open.
    fn file(&mut self, lock: &Lock) -> Option<&Open> {
        let pid = u32::try_from(lock.pid).ok()?;
        let proc = self.proc;
        let files = self.files.entry(pid).or_insert_with(|| {
            let folder = proc.process(pid).join("fd");
            let open = |name: String| {
                let fd = folder.join(name);
                let path = fs::read_link(&fd).ok()?;
                let known = fs::metadata(&fd).or_else(|_| fs::metadata(&path)).ok()?;
                let device = bu_mount::device(known.dev());
                Some(Open { device, inode: known.ino(), path: path.into_os_string().into_vec(), size: known.len() })
            };
            names(proc, pid, "fd").into_iter().filter_map(open).collect()
        });
        files.iter().find(|open| (open.device, open.inode) == (lock.device, lock.inode))
    }

    /// Where the file system of a file that nobody may see is mounted, which three dots follow.
    fn mount(&mut self, lock: &Lock) -> Vec<u8> {
        let folder = self.proc.procfs();
        let mounts = self.mounts.get_or_insert_with(|| {
            let read = |name: &str, info| bu_mount::read(folder.join(name).as_os_str(), info);
            read("self/mountinfo", true).or_else(|_| read("mounts", false)).unwrap_or_default()
        });
        let on = |mount: &&bu_mount::Mount| {
            let device = mount.device.or_else(|| Some(bu_mount::device(fs::metadata(&mount.target).ok()?.dev())));
            device == Some(lock.device)
        };
        let target = mounts.iter().rev().find(on).map(|mount| mount.target.as_bytes());
        // Of one that is mounted nowhere here, there is nothing to say.
        target.map_or_else(Vec::new, |target| [target, b"..."].concat())
    }

    fn command(&self, pid: i64) -> Vec<u8> {
        let read = |pid| fs::read(self.proc.process(pid).join("comm")).ok();
        match u32::try_from(pid).map(read) {
            Ok(Some(name)) => name.strip_suffix(b"\n").unwrap_or(&name).to_vec(),
            Ok(None) => b"(unknown)".to_vec(),
            // The kernel names nobody for a lock of an open file description.
            Err(_) => b"(undefined)".to_vec(),
        }
    }
}

fn names(proc: &Proc, pid: u32, folder: &str) -> Vec<String> {
    let entries = fs::read_dir(proc.process(pid).join(folder)).into_iter().flatten().flatten();
    entries.filter_map(|entry| entry.file_name().into_string().ok()).collect()
}

#[derive(Default)]
struct Options {
    pid: i32,
    format: Format,
    bytes: bool,
    accessible: bool,
}

fn rows(data: &[u8], proc: &Proc, options: &Options, columns: &[Column]) -> Vec<bu_table::Row> {
    let mut system = System { proc, holders: None, files: BTreeMap::new(), mounts: None };
    let mut locks: Vec<Lock> = data.split(|&b| b == b'\n').filter_map(Lock::parse).collect();
    let recorded = locks.clone();
    let mut settled = vec![false; locks.len()];
    for at in 0..locks.len() {
        let lock = &recorded[at];
        // Whoever took the lock has ended, or is not named. Another process has the file now.
        let there = u32::try_from(lock.pid).is_ok_and(|pid| proc.process(pid).exists());
        if there || settled[at] || lock.waiting {
            continue;
        }
        // Locks that look alike belong to one open file each.
        let mut owners = system.owners(lock).into_iter();
        for other in at..locks.len() {
            if !recorded[other].waiting && recorded[other].is(lock) {
                settled[other] = true;
                locks[other].pid = owners.next().map_or(lock.pid, i64::from);
            }
        }
    }
    let has = |name| columns.iter().any(|column| column.name == name);
    let mut rows = Vec::new();
    // The original shows the newest first.
    for (lock, recorded) in locks.iter().zip(&recorded).rev() {
        if options.pid != 0 && i64::from(options.pid) != lock.pid {
            continue;
        }
        let file = if options.accessible || has("PATH") || has("SIZE") { system.file(lock) } else { None };
        let file = file.map(|open| (open.path.clone(), open.size));
        if options.accessible && file.is_none() {
            continue;
        }
        let blocker = locks.iter().find(|other| lock.waiting && !other.waiting && other.id == lock.id);
        let mut cell = |column: &Column| match column.name {
            "COMMAND" => system.command(lock.pid),
            "PID" => lock.pid.to_string().into(),
            "TYPE" => lock.kind.clone().into(),
            "SIZE" => match &file {
                None | Some((_, 0)) => Vec::new(),
                Some((_, size)) if options.bytes => size.to_string().into(),
                Some((_, size)) => bu_table::size(*size).into(),
            },
            "INODE" => lock.inode.to_string().into(),
            "MAJ:MIN" if options.format == Format::Table => format!("{:>3}:{:<3}", lock.device.0, lock.device.1).into(),
            "MAJ:MIN" => format!("{}:{}", lock.device.0, lock.device.1).into(),
            "MODE" => format!("{}{}", lock.mode, if lock.waiting { "*" } else { "" }).into(),
            "M" => u8::from(lock.mandatory).to_string().into(),
            "START" => lock.start.to_string().into(),
            "END" => lock.end.to_string().into(),
            "BLOCKER" => blocker.map(|lock| lock.pid.to_string().into()).unwrap_or_default(),
            "HOLDERS" => {
                let known: Vec<_> = system.holders(recorded).map(|holder| (holder.pid, holder.fd.clone())).collect();
                let line = |(pid, fd): (u32, String)| {
                    let mut name = system.command(i64::from(pid));
                    // A newline would start another holder.
                    name.iter_mut().filter(|byte| **byte == b'\n').for_each(|byte| *byte = b'?');
                    [pid.to_string().as_bytes(), b",", &name, b",", fd.as_bytes()].concat()
                };
                known.into_iter().map(line).collect::<Vec<_>>().join(&b'\n')
            }
            _ => match &file {
                Some((path, _)) => path.clone(),
                None => system.mount(lock),
            },
        };
        rows.push(columns.iter().map(&mut cell).collect());
    }
    rows
}

type Failure = Option<String>;

fn list(parsed: &Parsed) -> Result<Vec<Column>, Failure> {
    let find = |word: &[u8]| {
        let known = |known: &&(Column, &str, &str)| known.0.name.as_bytes().eq_ignore_ascii_case(word);
        COLUMNS.iter().find(known).map(|known| known.0)
    };
    let all = parsed.options.iter().any(|option| option.name == "output-all");
    let mut usual = if all { COLUMNS.map(|known| known.0).to_vec() } else { bu_table::list(USUAL, find)? };
    let list = parsed.options.iter().rev().find(|option| option.name == "output").and_then(|option| option.value);
    let Some(list) = list.map(OsStrExt::as_bytes) else { return Ok(usual) };
    let Some(more) = list.strip_prefix(b"+") else { return bu_table::list(list, find) };
    usual.extend(bu_table::list(more, find)?);
    Ok(usual)
}

fn describe(format: Format) -> io::Result<()> {
    let columns = vec![right("HOLDER", 0), Column::text("TYPE"), Column::text("DESCRIPTION")];
    let row = |(column, kind, meaning): &(Column, &str, &str)| [column.name, kind, meaning].map(Vec::from).to_vec();
    let rows = COLUMNS.iter().map(row).collect();
    let table = Table { name: "lslocks-columns", columns, rows, ..Table::default() };
    table.print(&mut bu_sys::stdout(), format, false)
}

fn run(parsed: &Parsed) -> Result<(), Failure> {
    let failed = |e: io::Error| Some(bu_diag::file_error(&e).to_string());
    let has = |name| parsed.options.iter().any(|option| option.name == name);
    let format = match () {
        _ if has("json") => Format::Json,
        _ if has("raw") => Format::Raw,
        _ => Format::Table,
    };
    let mut options = Options { format, bytes: has("bytes"), accessible: has("noinaccessible"), ..Options::default() };
    if let Some(value) = parsed.options.iter().rev().find(|option| option.name == "pid").and_then(|option| option.value) {
        options.pid = bu_intarg::int32(value).map_err(|bad| bu_intarg::message("invalid PID argument", value, bad))?;
    }
    if has("list-columns") {
        return describe(format).map_err(failed);
    }
    let mut columns = list(parsed)?;
    let proc = Proc::new("/");
    let data = fs::read(proc.procfs().join("locks"));
    let data = data.map_err(|e| match cfg!(target_os = "macos") {
        true => "not supported on macOS".into(),
        false => format!("cannot open /proc/locks: {}", bu_diag::file_error(&e)),
    })?;
    // As the original, which writes no JSON either when there are no locks at all.
    if data.is_empty() {
        return Ok(());
    }
    let rows = rows(&data, &proc, &options, &columns);
    for column in &mut columns {
        match column.name {
            // JSON shows a size in bytes as a number.
            "SIZE" if options.bytes => column.kind = Kind::Number,
            "PATH" if has("notruncate") => column.cut = false,
            _ => {}
        }
    }
    let size = bu_sys::terminal::window_size(io::stdout().as_fd());
    let width = size.ok().map(|size| if size.ws_col == 0 { 80 } else { size.ws_col.into() });
    let table = Table { name: "locks", columns, rows, width, flat: true, ..Table::default() };
    let mut out = bu_sys::stdout();
    table.print(&mut out, format, !has("noheadings")).and_then(|()| out.flush()).map_err(failed)
}

const HELP: &str = "Usage: lslocks [OPTION]...
List the locks that processes have on files.
  -b, --bytes           Show sizes in bytes
  -i, --noinaccessible  Leave out locks on files that you may not see
  -J, --json            Write JSON
  -n, --noheadings      Leave out the column names
  -o, --output LIST     Show these columns, or with a leading + add them to the usual ones
      --output-all      Show every column
  -p, --pid PID         Show only the locks of this process
  -r, --raw             Separate the values with one space
  -u, --notruncate      Do not cut a path that is too long for the terminal
  -H, --list-columns    List the columns, with their types
  -h, --help            Show this summary
  -V, --version         Show the release
Columns: COMMAND, PID, TYPE, SIZE, INODE, MAJ:MIN, MODE, M, START, END, PATH, BLOCKER, and HOLDERS
";
const OPTIONS: &[Spec] = &[
    Spec::new("bytes", Some('b'), Arg::Flag),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("pid", Some('p'), Arg::Required),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("output-all", None, Arg::Flag),
    Spec::new("notruncate", Some('u'), Arg::Flag),
    Spec::new("noheadings", Some('n'), Arg::Flag),
    Spec::new("raw", Some('r'), Arg::Flag),
    Spec::new("noinaccessible", Some('i'), Arg::Flag),
    Spec::new("list-columns", Some('H'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics("lslocks");
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, end) = bu_opt::getopt_partial(OPTIONS, &args);
    match parsed.options.iter().find(|o| matches!(o.name, "help" | "version")).map(|o| o.name) {
        Some("help") => return diag.help(HELP, 0),
        Some(_) => return diag.version(env!("CARGO_PKG_VERSION"), 0),
        None => {}
    }
    if let Err(e) = end {
        return diag.usage_os(&e, 1);
    }
    match run(&parsed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Some(message)) => diag.error(message, 1),
        Err(None) => ExitCode::FAILURE,
    }
}
#[cfg(test)]
mod tests;
