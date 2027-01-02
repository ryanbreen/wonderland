//! lsipc(1): list the System V and POSIX IPC objects of the system, and the
//! limits on them.
//!
//! The columns, the layout, and the messages are util-linux 2.41.5's, observed
//! as a black box.
#![forbid(unsafe_code)]
mod objects;

use bu_opt::{Arg::*, Spec};
use bu_table::{Column, Format, Table};
use objects::{Object, Times, View};
use std::{
    ffi::OsString,
    io::{self, Write},
    num::{IntErrorKind, ParseIntError},
    os::fd::AsFd,
    path::Path,
    process::ExitCode,
};

const NAME: &str = "lsipc";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Memory = 1,
    Queues = 2,
    Sets = 4,
    PosixMemory = 8,
    PosixQueues = 16,
    PosixSemaphores = 32,
}
use Kind::*;

impl Kind {
    /// Its option, the name of its list in JSON, and its default columns.
    const ALL: [(Self, &'static str, &'static str, &'static str); 6] = [
        (Memory, "shmems", "sharedmemory", "KEY,ID,PERMS,OWNER,SIZE,NATTCH,STATUS,CTIME,CPID,LPID,COMMAND"),
        (Queues, "queues", "messages", "KEY,ID,PERMS,OWNER,USEDBYTES,MSGS,LSPID,LRPID"),
        (Sets, "semaphores", "semaphores", "KEY,ID,PERMS,OWNER,NSEMS"),
        (PosixMemory, "posix-shmems", "posix-sharedmemory", "NAME,PERMS,OWNER,SIZE,MTIME"),
        (PosixQueues, "posix-mqueues", "posix-messages", "NAME,PERMS,OWNER,MTIME,USEDBYTES,MSGS"),
        (PosixSemaphores, "posix-semaphores", "posix-semaphores", "NAME,PERMS,OWNER,MTIME,SVAL"),
    ];

    fn posix(self) -> bool {
        matches!(self, PosixMemory | PosixQueues | PosixSemaphores)
    }

    fn words(self) -> (&'static str, &'static str) {
        Self::ALL.iter().find(|row| row.0 == self).map_or(("", ""), |row| (row.2, row.3))
    }
}

const POSIX: u8 = PosixMemory as u8 | PosixQueues as u8 | PosixSemaphores as u8;
const LIMITS: u8 = 64;
const ANY: u8 = u8::MAX;
const LIMIT_COLUMNS: &str = "RESOURCE,DESCRIPTION,LIMIT,USED,USE%";

struct Known {
    column: Column,
    /// How the view of a single object names it.
    label: &'static str,
    /// The kinds that have it, as bits.
    kinds: u8,
    about: &'static str,
}

const fn left(name: &'static str, label: &'static str, kinds: u8, about: &'static str) -> Known {
    Known { column: Column::text(name), label, kinds, about }
}

const fn right(name: &'static str, label: &'static str, kinds: u8, about: &'static str) -> Known {
    Known { column: Column { right: true, ..Column::text(name) }, label, kinds, about }
}

/// Every column, in the order of the view of a single object.
const COLUMNS: &[Known] = &[
    left("KEY", "Key", ANY, "key of a System V object"),
    left("ID", "ID", ANY, "identifier of a System V object"),
    right("OWNER", "Owner", ANY, "name of the owner, or the UID"),
    right("PERMS", "Permissions", ANY, "permissions"),
    right("CUID", "Creator UID", ANY, "UID of the creator"),
    left("CUSER", "Creator user", ANY, "name of the creator"),
    right("CGID", "Creator GID", ANY, "GID of the creator"),
    left("CGROUP", "Creator group", ANY, "group of the creator"),
    right("UID", "UID", ANY, "UID of the owner"),
    left("USER", "User name", ANY, "name of the owner"),
    right("GID", "GID", ANY, "GID of the owner"),
    left("GROUP", "Group name", ANY, "group of the owner"),
    left("NAME", "Name", POSIX, "name of a POSIX object"),
    right("CTIME", "Last change", ANY, "time of the last change to a System V object"),
    right("MTIME", "Last action", POSIX, "time of the last action on a POSIX object"),
    right("SIZE", "Segment size", Memory as u8 | PosixMemory as u8, "size of the segment"),
    right("NATTCH", "Attached processes", Memory as u8, "number of attachments"),
    left("STATUS", "Status", Memory as u8, "dest once removed, and locked in memory"),
    right("ATTACH", "Attach time", Memory as u8, "time of the last attachment"),
    right("DETACH", "Detach time", Memory as u8, "time of the last detachment"),
    Known {
        column: Column { cut: true, ..Column::text("COMMAND") },
        label: "Creator command",
        kinds: Memory as u8,
        about: "command line of the creator, while it runs",
    },
    right("CPID", "Creator PID", Memory as u8, "PID of the creator"),
    right("LPID", "Last user PID", Memory as u8, "PID of the last to attach or detach"),
    right("USEDBYTES", "Bytes used", Queues as u8 | PosixQueues as u8, "bytes in the queue"),
    left("MSGS", "Messages", Queues as u8 | PosixQueues as u8, "messages in the queue"),
    right("SEND", "Msg sent", Queues as u8, "time of the last message sent"),
    right("RECV", "Msg received", Queues as u8, "time of the last message received"),
    right("LSPID", "Msg sender", Queues as u8, "PID of the last sender"),
    right("LRPID", "Msg receiver", Queues as u8, "PID of the last receiver"),
    right("NSEMS", "Semaphores", Sets as u8, "number of semaphores in the set"),
    right("OTIME", "Last operation", Sets as u8, "time of the last operation"),
    right("SVAL", "Value", PosixSemaphores as u8, "value of the semaphore"),
    left("RESOURCE", "Resource", LIMITS, "name of a limit"),
    left("DESCRIPTION", "Description", LIMITS, "what the limit is on"),
    right("LIMIT", "Limit", LIMITS, "the limit"),
    right("USED", "Used", LIMITS, "how much is in use"),
    right("USE%", "Use", LIMITS, "how much is in use, in percent"),
];

const OPTIONS: &[Spec] = &[
    Spec::new("posix-mqueues", Some('Q'), Flag),
    Spec::new("posix-semaphores", Some('S'), Flag),
    Spec::new("posix-shmems", Some('M'), Flag),
    Spec::new("shmems", Some('m'), Flag),
    Spec::new("queues", Some('q'), Flag),
    Spec::new("semaphores", Some('s'), Flag),
    Spec::new("global", Some('g'), Flag),
    Spec::new("id", Some('i'), Required),
    Spec::new("name", Some('N'), Required),
    Spec::new("noheadings", None, Flag),
    Spec::new("notruncate", None, Flag),
    Spec::new("time-format", None, Required),
    Spec::new("bytes", Some('b'), Flag),
    Spec::new("creator", Some('c'), Flag),
    Spec::new("export", Some('e'), Flag),
    Spec::new("json", Some('J'), Flag),
    Spec::new("newline", Some('n'), Flag),
    Spec::new("list", Some('l'), Flag),
    Spec::new("output", Some('o'), Required),
    Spec::new("numeric-perms", Some('P'), Flag),
    Spec::new("raw", Some('r'), Flag),
    Spec::new("time", Some('t'), Flag),
    Spec::new("shell", Some('y'), Flag),
    Spec::new("help", Some('h'), Flag),
    Spec::new("version", Some('V'), Flag),
];

/// The options of which only one may be given, in the order of the message.
const EXCLUSIVE: [&[&str]; 4] = [
    &["posix-shmems", "posix-mqueues", "posix-semaphores", "shmems", "queues", "semaphores"],
    &["name", "global", "id"],
    &["creator", "output", "time"],
    &["json", "export", "list", "newline", "raw"],
];

const HELP: &str = "
Usage:
 lsipc [options]

List the IPC objects of one kind, or the limits on all kinds and their use.

Kinds:
 -m, --shmems            System V shared memory segments
 -M, --posix-shmems      POSIX shared memory objects
 -q, --queues            System V message queues
 -Q, --posix-mqueues     POSIX message queues
 -s, --semaphores        System V semaphore sets
 -S, --posix-semaphores  POSIX named semaphores
 -g, --global            the limits, which is the default; with a kind,
                           only its own

Options:
 -i, --id ID             show one System V object, in full
 -N, --name NAME         show one POSIX object, in full
 -b, --bytes             print sizes in bytes
 -c, --creator           add the IDs of the creator and the owner
 -t, --time              add the times
 -o, --output LIST       choose the columns, or add some with +LIST
 -P, --numeric-perms     print permissions as a number
     --time-format TYPE  print times as short, full, or iso
 -l, --list              print a table, also for one object
 -J, --json              print JSON
 -e, --export            print NAME=\"value\" pairs, one object on a line
 -n, --newline           print NAME=\"value\" pairs, one on a line
 -r, --raw               print the values without alignment
 -y, --shell             name the columns as shell variables
     --noheadings        leave out the headings
     --notruncate        never cut a column short
 -h, --help              show this help
 -V, --version           show the version

Columns:
";

/// What ends the command: a message, or None where the reference is silent.
type Failure = Option<String>;

#[derive(Default)]
struct Options<'a> {
    kind: Option<Kind>,
    global: bool,
    id: Option<i32>,
    name: Option<&'a [u8]>,
    creator: bool,
    time: bool,
    output: Option<&'a [u8]>,
    /// The option that names the form of the output.
    form: &'static str,
    times: Option<Times>,
    bytes: bool,
    numeric: bool,
    shell: bool,
    no_headings: bool,
    whole: bool,
}

/// What the options ask for.
enum Asked<'a> {
    Help,
    Version,
    List(Options<'a>),
}

fn parse(args: &[OsString]) -> Result<Asked<'_>, Failure> {
    let parsed = bu_opt::parse_native(OPTIONS, args, false, |_| false)
        .map_err(|reason| format!("{}\nTry '{NAME} --help' for more information.", reason.to_string_lossy()))?;
    let mut given = Options::default();
    let mut seen: [Option<&str>; EXCLUSIVE.len()] = Default::default();
    for option in &parsed.options {
        for (group, seen) in EXCLUSIVE.iter().zip(&mut seen).filter(|(group, _)| group.contains(&option.name)) {
            if seen.replace(option.name).is_some_and(|other| other != option.name) {
                let names: Vec<_> = group.iter().map(|name| format!("--{name}")).collect();
                return Err(Some(format!("mutually exclusive arguments: {}", names.join(" "))));
            }
        }
        let value = option.value.map(|value| value.as_encoded_bytes()).unwrap_or_default();
        let text = String::from_utf8_lossy(value);
        match option.name {
            "help" => return Ok(Asked::Help),
            "version" => return Ok(Asked::Version),
            "global" => given.global = true,
            "id" => {
                let id: i32 = text.parse().map_err(|e: ParseIntError| {
                    let range = matches!(e.kind(), IntErrorKind::PosOverflow | IntErrorKind::NegOverflow);
                    let reason = if range { ": Numerical result out of range" } else { "" };
                    format!("failed to parse IPC identifier: '{text}'{reason}")
                })?;
                given.id = Some(id).filter(|id| *id >= 0);
            }
            "name" => given.name = Some(value),
            "creator" => given.creator = true,
            "time" => given.time = true,
            "output" => given.output = Some(value),
            "time-format" => {
                given.times = Some(match value {
                    b"short" => Times::Short,
                    b"full" => Times::Full,
                    b"iso" => Times::Iso,
                    _ => return Err(Some(format!("unknown time format: {text}"))),
                })
            }
            "bytes" => given.bytes = true,
            "numeric-perms" => given.numeric = true,
            "shell" => given.shell = true,
            "noheadings" => given.no_headings = true,
            "notruncate" => given.whole = true,
            form => match Kind::ALL.iter().find(|row| row.1 == form) {
                Some(row) => given.kind = Some(row.0),
                None => given.form = form,
            },
        }
    }
    let single = given.id.is_some() || given.name.is_some();
    match given.kind {
        None if given.creator || given.time || single => {
            return Err(Some("--global is mutually exclusive with --creator, --id, --name and --time".into()));
        }
        Some(kind) if kind.posix() && given.id.is_some() => {
            return Err(Some("--id is for System V IPC, and --name for POSIX IPC".into()));
        }
        Some(kind) if !kind.posix() && given.name.is_some() => {
            return Err(Some("--name is for POSIX IPC, and --id for System V IPC".into()));
        }
        _ => {}
    }
    Ok(Asked::List(given))
}

impl Options<'_> {
    fn columns(&self) -> Result<Vec<&'static Known>, Failure> {
        let find = |word: &[u8]| COLUMNS.iter().find(|known| known.column.name.as_bytes().eq_ignore_ascii_case(word));
        let list = |text: &[u8]| bu_table::list(text, find);
        let mut names = self.kind.map_or("", |kind| kind.words().1).to_owned();
        if self.kind.is_none() || self.global {
            names += if names.is_empty() { "" } else { "," };
            names += LIMIT_COLUMNS;
        }
        if self.time {
            match self.kind {
                Some(Memory) if self.global => names += ",ATTACH,DETACH",
                Some(Memory) => names = names.replace("COMMAND", "ATTACH,DETACH,COMMAND"),
                Some(Queues) => names += ",SEND,RECV,CTIME",
                Some(Sets) => names += ",OTIME,CTIME",
                _ => {}
            }
        }
        if self.creator {
            names += if self.kind.is_some_and(Kind::posix) { ",CUID,CGID" } else { ",CUID,CGID,UID,GID" };
        }
        let Some(output) = self.output else { return list(names.as_bytes()) };
        let more = output.strip_prefix(b"+");
        let chosen = list(more.unwrap_or(output))?;
        let kinds = self.kind.map_or(LIMITS, |kind| kind as u8 | if self.global { LIMITS } else { 0 });
        if let Some(n) = chosen.iter().position(|known| known.kinds & kinds == 0) {
            let rest: Vec<_> = more.unwrap_or(output).split(|&b| b == b',').skip(n).collect();
            let rest = rest.join(&b',');
            let rest = String::from_utf8_lossy(&rest);
            return Err(Some(format!("column {rest} does not apply to the specified IPC")));
        }
        let mut columns = if more.is_some() { list(names.as_bytes())? } else { Vec::new() };
        columns.extend(chosen);
        Ok(columns)
    }
}

/// The value an object has in a column, or nothing.
fn cell(object: &Object, column: &str) -> Vec<u8> {
    object.iter().find(|(name, _)| *name == column).map(|(_, value)| value.clone()).unwrap_or_default()
}

/// Show one object with each value on a line, and the semaphores of a set.
fn single(out: &mut dyn Write, columns: &[&Known], object: &Object, elements: Option<Table>) -> io::Result<()> {
    let pad = |text: Vec<u8>| {
        let room = 36usize.saturating_sub(bu_table::width(&text));
        [text, vec![b' '; room]].concat()
    };
    for known in columns {
        let value = cell(object, known.column.name);
        if value.is_empty() && known.column.name != "STATUS" {
            continue;
        }
        let label = format!("{}:", known.label).into_bytes();
        out.write_all(&[pad(label), pad(bu_table::escape(&value, b"")), b"\n".to_vec()].concat())?;
    }
    if let Some(elements) = elements {
        out.write_all(b"Elements:\n\n")?;
        elements.print(out, Format::Table, true)?;
    }
    Ok(())
}

fn list(given: &Options<'_>, root: &Path, out: &mut dyn Write) -> Result<(), Failure> {
    let mut columns = given.columns()?;
    let one = given.id.is_some() || given.name.is_some();
    let full = one && given.form.is_empty();
    let mut view = View::new(root);
    view.times = given.times.unwrap_or(if full { Times::Full } else { Times::Short });
    view.bytes = given.bytes;
    view.numeric = given.numeric;
    let system = |e: io::Error| {
        Some(match cfg!(target_os = "macos") && e.kind() == io::ErrorKind::Unsupported {
            true => "not supported on macOS".into(),
            false => bu_diag::file_error(&e),
        })
    };
    let (name, mut objects) = match given.kind {
        Some(kind) if !given.global => (kind.words().0, view.objects(kind).map_err(system)?),
        kind => ("ipclimits", Some(view.limits(kind).map_err(system)?)),
    };
    if let (true, Some(found)) = (one, &mut objects) {
        let (column, wanted) = match given.name {
            Some(name) => ("NAME", name.to_vec()),
            None => ("ID", given.id.unwrap_or_default().to_string().into_bytes()),
        };
        let shown = String::from_utf8_lossy(&wanted);
        if given.kind == Some(PosixQueues) && !wanted.starts_with(b"/") {
            bu_sys::eprintln!("{NAME}: mqueue name must start with '/': {shown}");
            found.clear();
        } else {
            found.retain(|object| cell(object, column) == wanted);
            if found.is_empty() {
                match given.kind {
                    Some(PosixMemory) => bu_sys::eprintln!("{NAME}: shm {shown} not found"),
                    Some(PosixQueues | PosixSemaphores) => bu_sys::eprintln!("{NAME}: mqueue {shown} not found"),
                    _ => bu_sys::eprintln!("{NAME}: id {shown} not found"),
                }
            }
        }
    }
    let objects = objects.unwrap_or_default();
    let written = |e: io::Error| Some(bu_diag::write_error(&e));
    if full {
        let Some(object) = objects.first() else { return Ok(()) };
        let elements = match (given.kind, given.id) {
            (Some(Sets), Some(id)) => {
                let count = String::from_utf8_lossy(&cell(object, "NSEMS")).parse().unwrap_or(0);
                let failed = |e| format!("semctl(GETVAL) failed: {}", bu_diag::file_error(&e));
                Some(view.elements(id, count).map_err(failed)?)
            }
            _ => None,
        };
        if given.output.is_none() && !given.creator && !given.time {
            let kind = given.kind.map_or(0, |kind| kind as u8);
            columns = COLUMNS.iter().filter(|known| known.kinds & kind != 0).collect();
        }
        return single(out, &columns, object, elements).map_err(written);
    }
    let rows: Vec<Vec<_>> =
        objects.iter().map(|object| columns.iter().map(|known| cell(object, known.column.name)).collect()).collect();
    let columns: Vec<Column> = columns.iter().map(|known| known.column).collect();
    if given.form == "newline" {
        for (column, cell) in rows.into_iter().flat_map(|row| columns.iter().zip(row)) {
            let table =
                Table { columns: vec![*column], rows: vec![vec![cell]], shell: given.shell, ..Table::default() };
            table.print(out, Format::Pairs, false).map_err(written)?;
        }
        return Ok(());
    }
    let format = match given.form {
        "json" => Format::Json,
        "export" => Format::Pairs,
        "raw" => Format::Raw,
        _ => Format::Table,
    };
    let width = bu_sys::terminal::window_size(io::stdout().as_fd()).ok().map(|size| match size.ws_col {
        0 => 80,
        columns => columns.into(),
    });
    let width = width.filter(|_| !given.whole);
    let table = Table { name, columns, rows, width, shell: given.shell, ..Table::default() };
    table.print(out, format, !given.no_headings).map_err(written)
}

/// Run lsipc with `args`, its arguments after its name, on the system whose
/// files are under `root`.
fn run(args: &[OsString], root: &Path, out: &mut dyn Write) -> Result<(), Failure> {
    let text = match parse(args)? {
        Asked::List(given) => return list(&given, root, out),
        Asked::Version => bu_diag::version_line(NAME, env!("CARGO_PKG_VERSION")) + "\n",
        Asked::Help => {
            let lines = COLUMNS.iter().map(|known| format!(" {:>11}  {}\n", known.column.name, known.about));
            HELP.to_owned() + &lines.collect::<String>() + "\nSee lsipc(1).\n"
        }
    };
    out.write_all(text.as_bytes()).map_err(|e| Some(bu_diag::write_error(&e)))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    match run(&args, Path::new("/"), &mut bu_sys::Stdout) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            if let Some(message) = message {
                bu_sys::eprintln!("{NAME}: {message}");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
