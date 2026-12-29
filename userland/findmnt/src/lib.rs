#![forbid(unsafe_code)]
mod columns;
mod options;
mod poll;
mod verify;

use bu_diag::Diagnostics;
use bu_filter::Filter;
use bu_mount::Mount;
use bu_opt::{Arg, Parsed, Spec};
use bu_table::{Column, Format, Table, Tree};
use columns::Show;
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

const OPTIONS: &[Spec] = &[
    Spec::new("tab-file", Some('F'), Arg::Required),
    Spec::new("fstab", Some('s'), Arg::Flag),
    Spec::new("kernel", Some('k'), Arg::Optional),
    Spec::new("mtab", Some('m'), Arg::Flag),
    Spec::new("task", Some('N'), Arg::Required),
    Spec::new("types", Some('t'), Arg::Required),
    Spec::new("options", Some('O'), Arg::Required),
    Spec::new("source", Some('S'), Arg::Required),
    Spec::new("target", Some('T'), Arg::Required),
    Spec::new("mountpoint", Some('M'), Arg::Required),
    Spec::new("id", None, Arg::Required),
    Spec::new("real", None, Arg::Flag),
    Spec::new("pseudo", None, Arg::Flag),
    Spec::new("shadowed", None, Arg::Flag),
    Spec::new("uniq", Some('U'), Arg::Flag),
    Spec::new("invert", Some('i'), Arg::Flag),
    Spec::new("all", Some('A'), Arg::Flag),
    Spec::new("direction", Some('d'), Arg::Required),
    Spec::new("first-only", Some('f'), Arg::Flag),
    Spec::new("submounts", Some('R'), Arg::Flag),
    Spec::new("nocanonicalize", Some('C'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("output-all", None, Arg::Flag),
    Spec::new("df", Some('D'), Arg::Flag),
    Spec::new("dfi", Some('I'), Arg::Flag),
    Spec::new("filter", Some('Q'), Arg::Required),
    Spec::new("poll", Some('p'), Arg::Optional),
    Spec::new("timeout", Some('w'), Arg::Required),
    Spec::new("verify", Some('x'), Arg::Flag),
    Spec::new("verbose", None, Arg::Flag),
    Spec::new("vfs-all", None, Arg::Flag),
    Spec::new("bytes", Some('b'), Arg::Flag),
    Spec::new("canonicalize", Some('c'), Arg::Flag),
    Spec::new("evaluate", Some('e'), Arg::Flag),
    Spec::new("nofsroot", Some('v'), Arg::Flag),
    Spec::new("notruncate", Some('u'), Arg::Flag),
    Spec::new("tree", None, Arg::Flag),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("ascii", Some('a'), Arg::Flag),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("pairs", Some('P'), Arg::Flag),
    Spec::new("raw", Some('r'), Arg::Flag),
    Spec::new("shell", Some('y'), Arg::Flag),
    Spec::new("noheadings", Some('n'), Arg::Flag),
    Spec::new("list-columns", Some('H'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: findmnt [OPTIONS] [SOURCE | TARGET]
       findmnt [OPTIONS] SOURCE TARGET
Display the mount tree or selected records.
Where to look:
  -k, --kernel         Read what the kernel has mounted, as without this
  -m, --mtab           The same, as a list
  -N, --task ID        Read what process ID has mounted
  -s, --fstab          Read /etc/fstab
  -F, --tab-file FILE  Read a mount table or an fstab from FILE
Which ones:
  -t, --types LIST     Include types, or exclude with a leading no
  -O, --options LIST   Those with all these options, or without them after no
  -S, --source NAME    Match the source, a device number, or a tag such as LABEL=
  -T, --target PATH    Find the file system containing PATH
  -M, --mountpoint DIR  Match a mount point exactly
      --id NUMBER      Match the number of the mount
      --real           Leave out the file systems that have no storage
      --pseudo         Show only those
      --shadowed       Show only what another mount covers
  -U, --uniq           Show only the last one of a mount point
  -Q, --filter EXPR    Those for which an expression holds
  -i, --invert         Show those that do not match
  -A, --all            Leave out none with -D
  -d, --direction WORD  Look forward or backward
  -f, --first-only     Stop at the first match
  -R, --submounts      Show all that is mounted below as well
  -C, --nocanonicalize  Compare paths as they are given
What to do with them:
  -p, --poll[=LIST]    Wait, and show each mount, umount, remount, and move
  -w, --timeout MSEC   Stop waiting when nothing changed for so long
  -x, --verify         Look for mistakes in fstab
      --verbose        With --verify, show what is right as well
What to show:
  -o, --output LIST    Choose columns, or add them after a +
      --output-all     Show every column
  -H, --list-columns   List the columns
  -D, --df             Show the columns of df
  -I, --dfi            Show the columns of df -i
  -b, --bytes          Show sizes as bytes
  -c, --canonicalize   Resolve the links in sources
  -e, --evaluate       Show the device for a tag
  -v, --nofsroot       Leave out the directory after a source
      --vfs-all        Show each option of the mount in VFS-OPTIONS
  -u, --notruncate     Do not cut the lines at the width of the terminal
How to show it:
      --tree           Draw a tree
  -l, --list           Omit tree branches
  -a, --ascii          Draw branches in ASCII
  -J, --json           Print JSON
  -P, --pairs          Print NAME=\"value\" pairs
  -r, --raw            Escape field separators
  -y, --shell          Use names that a shell can take for columns
  -n, --noheadings     Omit the heading row
  -h, --help       Show this guide
  -V, --version    Show the version
";
const EXCLUSIVE: &[&[(&str, &str)]] = &[
    &[
        ("json", "--json"),
        ("pairs", "--pairs"),
        ("raw", "--raw"),
        ("verify", "--verify"),
    ],
    &[
        ("pairs", "--pairs"),
        ("list", "--list"),
        ("raw", "--raw"),
        ("verify", "--verify"),
    ],
    &[("pseudo", "--pseudo"), ("real", "--real")],
    &[("mountpoint", "--mountpoint"), ("target", "--target")],
    &[
        ("task", "--task"),
        ("kernel", "-k"),
        ("mtab", "--mtab"),
        ("fstab", "--fstab"),
    ],
    &[("poll", "--mtab --poll"), ("fstab", "--fstab")],
    &[("poll", "--poll"), ("verify", "--verify")],
    &[("poll", "--poll"), ("tree", "--tree")],
    &[("filter", "--filter"), ("poll", "--poll")],
    &[("filter", "--filter"), ("verify", "--verify")],
    &[
        ("nocanonicalize", "--nocanonicalize"),
        ("canonicalize", "--canonicalize"),
    ],
    &[
        ("nocanonicalize", "--nocanonicalize"),
        ("evaluate", "--evaluate"),
    ],
];
/// What the kernel says that this process sees.
const KERNEL: &str = "/proc/self/mountinfo";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("findmnt");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &p.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut out = bu_sys::stdout();
    match run(&p, &mut out) {
        Ok(found) => match out.flush() {
            Ok(()) => ExitCode::from(u8::from(!found)),
            Err(e) => diag.error(bu_diag::file_error(&e), 1),
        },
        Err(Some(message)) => {
            let _ = io::stderr().write_all(&[b"findmnt: ", &message[..], b"\n"].concat());
            ExitCode::from(1)
        }
        Err(None) => ExitCode::from(1),
    }
}

/// The message, or None where there is nothing to say but the status.
type Failure = Option<Vec<u8>>;

fn failure(e: io::Error) -> Failure {
    Some(bu_diag::file_error(&e).into_bytes())
}

/// The command line, by name.
struct Given<'a>(&'a Parsed<'a>);
impl<'a> Given<'a> {
    fn has(&self, name: &str) -> bool {
        self.0.options.iter().any(|o| o.name == name)
    }
    fn value(&self, name: &str) -> Option<&'a OsStr> {
        let mut options = self.0.options.iter().rev();
        options.find(|o| o.name == name)?.value
    }
    /// The width that a table has to fit in, where it goes to a terminal.
    fn width(&self) -> Option<usize> {
        let size = bu_sys::terminal::window_size(io::stdout().as_fd()).ok()?;
        Some(match size.ws_col {
            0 => 80,
            columns => columns.into(),
        })
    }
    /// The columns, of which none is cut with --notruncate.
    fn fitted(&self, mut columns: Vec<Column>) -> Vec<Column> {
        if self.has("notruncate") {
            columns.iter_mut().for_each(|c| c.cut = false);
        }
        columns
    }
    fn number(&self, name: &str, what: &str) -> Result<Option<u64>, Failure> {
        let Some(value) = self.value(name) else {
            return Ok(None);
        };
        let number = value.to_str().and_then(|v| v.parse().ok());
        let bad = [
            b"invalid ",
            what.as_bytes(),
            b" argument: '",
            value.as_bytes(),
            b"'",
        ]
        .concat();
        number.map(Some).ok_or(Some(bad))
    }
}

fn run(p: &Parsed<'_>, out: &mut dyn Write) -> Result<bool, Failure> {
    let given = Given(p);
    for group in EXCLUSIVE {
        if group.iter().filter(|(name, _)| given.has(name)).count() > 1 {
            let names: Vec<_> = group.iter().map(|(_, name)| *name).collect();
            let names = names.join(" ");
            return Err(Some(
                format!("mutually exclusive arguments: {names}").into(),
            ));
        }
    }
    let format = match () {
        () if given.has("json") => Format::Json,
        () if given.has("pairs") => Format::Pairs,
        () if given.has("raw") => Format::Raw,
        () => Format::Table,
    };
    if given.has("list-columns") {
        list_columns(out, format).map_err(failure)?;
        return Ok(true);
    }
    let named = given.has("source") || given.has("target") || given.has("mountpoint");
    if named && !p.operands.is_empty() {
        let what = "options --target and --source can't be used together with command line \
                    element that is not an option";
        return Err(Some(what.into()));
    }
    let mut chosen = chosen(&given)?;
    let backward = match given.value("direction").map(OsStr::as_bytes) {
        None | Some(b"forward") => false,
        Some(b"backward") => true,
        Some(word) => return Err(Some([b"unknown direction '", word, b"'"].concat())),
    };

    if let Some(method) = given.value("kernel").filter(|&m| m != "mountinfo") {
        let method = method.as_bytes();
        return Err(Some([b"unknown --kernel method: ", method].concat()));
    }
    if p.operands.len() > 2 {
        return Err(None);
    }
    let limit = match given.value("timeout") {
        Some(value) if value.as_bytes().starts_with(b"-") => value
            .to_str()
            .and_then(|v| v.parse::<i64>().ok())
            .map(|_| None),
        Some(_) => Some(
            given
                .number("timeout", "timeout")?
                .map(Duration::from_millis),
        ),
        None => Some(None),
    };
    let Some(limit) = limit else {
        let value = given.value("timeout").unwrap_or_default().as_bytes();
        return Err(Some([b"invalid timeout argument: '", value, b"'"].concat()));
    };
    let show = Show {
        bytes: given.has("bytes"),
        padded: format == Format::Table,
        no_root: given.has("nofsroot"),
        canonical: given.has("canonicalize"),
        evaluate: given.has("evaluate"),
        every: given.has("vfs-all"),
        task: match given.number("task", "task ID")? {
            None if given.has("fstab") || given.has("tab-file") => None,
            None => Some(std::process::id().into()),
            id => id,
        },
    };
    for c in &mut chosen {
        let size = matches!(c.name, "SIZE" | "USED" | "AVAIL");
        if show.bytes && size {
            c.kind = bu_table::Kind::Number;
        }
    }
    if given.has("poll") {
        return polled(&given, chosen, &show, format, limit, out);
    }
    let polled = |c: &&Column| columns::POLLED.contains(&c.name);
    if let Some(column) = chosen.iter().find(polled) {
        let name = column.name;
        let what = format!("{name} column is requested, but --poll is not enabled");
        return Err(Some(what.into()));
    }
    let filter = given.value("filter").filter(|text| !text.is_empty());
    let filter = filter.map(|text| filter_of(text, &show)).transpose()?;
    let (mounts, parse_errors) = read(&given)?;
    let first_only = |rows: &mut Vec<usize>| {
        if given.has("first-only") {
            rows.truncate(1);
        }
    };
    if given.has("verify") {
        let mut finder = Finder::new(&given, &mounts)?;
        let whole = !named && p.operands.is_empty() && !finder.narrows();
        let mut rows = finder.select();
        if backward && given.has("first-only") {
            rows.reverse();
        }
        first_only(&mut rows);
        let mut report = verify::Report {
            parse_errors,
            verbose: given.has("verbose"),
            as_written: given.has("nocanonicalize"),
            ..Default::default()
        };
        report.check(&mounts, &rows, whole, out).map_err(failure)?;
        return report.finish(out).map_err(failure);
    }
    if mounts.is_empty() {
        return Ok(false);
    }
    let mut rows = Finder::new(&given, &mounts)?.select();
    let below = given.has("submounts");
    let filtered = |rows: Vec<usize>| -> Result<Vec<usize>, Failure> {
        let Some(filter) = &filter else {
            return Ok(rows);
        };
        let plain = Show {
            padded: false,
            ..show
        };
        let mut kept = Vec::new();
        for row in rows {
            let passes = filter.test(&|name| plain.cell(name, &mounts[row]));
            if passes.map_err(|_| Some(b"failed to apply filter: Invalid argument".to_vec()))? {
                kept.push(row);
            }
        }
        Ok(kept)
    };
    if !below {
        rows = filtered(rows)?;
    }
    if backward {
        rows.reverse();
    }
    first_only(&mut rows);
    if below {
        rows = filtered(with_submounts(&mounts, &rows))?;
    }

    let lookup = named || !p.operands.is_empty();
    let column = chosen.iter().position(|c| c.name == "TARGET");
    let flat = given.has("list") || given.has("mtab") || given.has("df") || given.has("dfi");
    let shaped = matches!(format, Format::Table | Format::Json);
    let tree = (shaped && !flat && (!lookup || below) || given.has("tree"))
        && mounts.iter().any(|m| m.id.is_some());
    let column = column.filter(|_| tree && format != Format::Pairs);
    if rows.is_empty() && (lookup || !tree) {
        return Ok(false);
    }
    if column.is_some() {
        rows.sort_unstable_by_key(|&i| (mounts[i].id.is_none(), mounts[i].id, i));
    }
    let cells = |&row: &usize| -> Vec<Vec<u8>> {
        let mut cells = Vec::with_capacity(chosen.len());
        cells.extend(chosen.iter().map(|c| show.cell(c.name, &mounts[row])));
        cells
    };
    let cells = rows.iter().map(cells).collect();
    let table = Table {
        name: "filesystems",
        columns: given.fitted(chosen),
        width: given.width(),
        shell: given.has("shell"),
        rows: cells,
        tree: column.map(|column| Tree {
            column,
            parents: parents(&mounts, &rows),
            ascii: given.has("ascii") || bu_table::ascii_only(),
            ..Tree::default()
        }),
        ..Table::default()
    };
    table
        .print(out, format, !given.has("noheadings"))
        .map_err(failure)?;
    Ok(true)
}

/// Wait for changes, and show each one that is asked for as it comes.
fn polled(
    given: &Given,
    mut columns: Vec<Column>,
    show: &Show,
    format: Format,
    limit: Option<Duration>,
    out: &mut dyn Write,
) -> Result<bool, Failure> {
    let wanted = poll::actions(given.value("poll"))?;
    if given
        .value("output")
        .is_none_or(|list| list.as_bytes().starts_with(b"+"))
        && !given.has("df")
        && !given.has("dfi")
    {
        columns.splice(0..0, columns::find(b"ACTION"));
    }
    let file = match given.number("task", "task ID")? {
        Some(id) => format!("/proc/{id}/mountinfo").into(),
        None => given
            .value("tab-file")
            .unwrap_or(OsStr::new(KERNEL))
            .to_owned(),
    };
    // The kernel tells of changes since this file was opened. Reading it can report what is
    // wrong with it.
    let table = File::open(file).ok();
    let mut old = read(given)?.0;
    let mut headings = !given.has("noheadings");
    let mut headed = false;
    let last = columns.len() - 1;
    let ends = || limit.map(|limit| Instant::now() + limit);
    let mut end = ends();
    loop {
        let left = end.map(|end| end.saturating_duration_since(Instant::now()));
        poll::wait(table.as_ref(), left).map_err(failure)?;
        let new = read(given)?.0;
        let events = poll::differences(&old, &new);
        if events.is_empty() && end.is_some_and(|end| Instant::now() >= end) {
            return Ok(true);
        }
        if !events.is_empty() {
            end = ends();
        }
        let before: HashSet<_> = Finder::new(given, &old)?.select().into_iter().collect();
        let after: HashSet<_> = Finder::new(given, &new)?.select().into_iter().collect();
        for event in events {
            let fits = match (event.new, event.old) {
                (Some(new), _) => after.contains(&new),
                (None, old) => old.is_some_and(|old| before.contains(&old)),
            };
            if !fits || !wanted.contains(&event.action) {
                continue;
            }
            let was = event.old.map(|i| &old[i]);
            let Some(mount) = event.new.map(|i| &new[i]).or(was) else {
                continue;
            };
            let told = |on: &[&str], text: fn(&Mount) -> &OsStr| {
                let was = was.filter(|_| on.contains(&event.action));
                was.map_or(Vec::new(), |was| text(was).as_bytes().to_vec())
            };
            let cell = |(at, c): (usize, &Column)| match c.name {
                "ACTION" if format == Format::Table && at < last => {
                    format!("{:<10}", event.action).into()
                }
                "ACTION" => event.action.into(),
                "OLD-TARGET" => told(&["move", "umount"], |m| &m.target),
                "OLD-OPTIONS" => told(&["remount", "umount"], |m| &m.options),
                // What the mount point shows now is of the file system below.
                name if event.new.is_none() && columns::measured(name) => Vec::new(),
                name => show.cell(name, mount),
            };
            let table = Table {
                rows: vec![columns.iter().enumerate().map(cell).collect()],
                columns: given.fitted(columns.clone()),
                headed,
                width: given.width(),
                shell: given.has("shell"),
                ..Table::default()
            };
            table.print(out, format, headings).map_err(failure)?;
            out.flush().map_err(failure)?;
            headed |= headings;
            headings = false;
            if given.has("first-only") {
                return Ok(true);
            }
        }
        old = new;
    }
}

/// Read a filter over the columns.
fn filter_of(text: &OsStr, show: &Show) -> Result<Filter, Failure> {
    let unknown = std::cell::Cell::new(false);
    let known = |word: &[u8]| {
        let Some(column) = columns::find(word) else {
            unknown.set(true);
            let word = String::from_utf8_lossy(word);
            return Err(io::Error::other(format!("unknown column: {word}")));
        };
        let kind = match column.name {
            "INO.TOTAL" | "INO.USED" | "INO.AVAIL" => bu_filter::Kind::Number,
            "SIZE" | "USED" | "AVAIL" if show.bytes => bu_filter::Kind::Number,
            _ if column.kind == bu_table::Kind::Number => bu_filter::Kind::Number,
            _ => bu_filter::Kind::Text,
        };
        Ok((column.name.to_owned(), kind))
    };
    bu_filter::parse(text.as_bytes(), &known).map_err(|e| {
        Some(if unknown.get() {
            format!("{e}\nfindmnt: failed to initialize filter").into()
        } else {
            let text = text.to_string_lossy();
            format!("failed to parse \"{text}\": {e}").into()
        })
    })
}

fn chosen(given: &Given) -> Result<Vec<Column>, Failure> {
    const DF: &str = "SOURCE,FSTYPE,SIZE,USED,AVAIL,USE%,TARGET";
    const DFI: &str = "SOURCE,FSTYPE,INO.TOTAL,INO.USED,INO.AVAIL,INO.USE%,TARGET";
    let usual = match () {
        () if given.has("dfi") => DFI,
        () if given.has("df") => DF,
        () => "TARGET,SOURCE,FSTYPE,OPTIONS",
    };
    if given.has("output-all") {
        let all = columns::COLUMNS.iter().map(|(c, _)| *c);
        return Ok(all.filter(|c| !columns::POLLED.contains(&c.name)).collect());
    }
    let list =
        |text: &[u8]| bu_table::list(text, columns::find).map_err(|e| e.map(String::into_bytes));
    let Some(text) = given.value("output") else {
        return list(usual.as_bytes());
    };
    match text.as_bytes().strip_prefix(b"+") {
        Some(more) => Ok([list(usual.as_bytes())?, list(more)?].concat()),
        None => list(text.as_bytes()),
    }
}

fn list_columns(out: &mut dyn Write, format: Format) -> io::Result<()> {
    let rows = columns::COLUMNS.iter().map(|(column, what)| {
        let kind = match column.name {
            "SIZE" | "USED" | "AVAIL" => "<string|number>",
            _ if column.kind == bu_table::Kind::Number => "<integer>",
            _ => "<string>",
        };
        [column.name, kind, what].map(|cell| cell.into()).to_vec()
    });
    let holder = Column {
        right: true,
        ..Column::text("HOLDER")
    };
    Table {
        name: "findmnt-columns",
        columns: vec![holder, Column::text("TYPE"), Column::text("DESCRIPTION")],
        rows: rows.collect(),
        ..Table::default()
    }
    .print(out, format, false)
}

/// The mounts, and the number of lines that do not parse.
fn read(given: &Given) -> Result<(Vec<Mount>, usize), Failure> {
    let cannot = |file: &OsStr, e: io::Error| {
        let reason = bu_diag::file_error(&e);
        Some([b"can't read ", file.as_bytes(), b": ", reason.as_bytes()].concat())
    };
    if let Some(id) = given.number("task", "task ID")? {
        let file = OsString::from(format!("/proc/{id}/mountinfo"));
        let mounts = bu_mount::read(&file, true).map_err(|e| cannot(&file, e))?;
        return Ok((mounts, 0));
    }
    let kernel = given.has("kernel") || given.has("mtab");
    let fstab = given.has("fstab");
    let files = given.0.options.iter().filter(|o| o.name == "tab-file");
    let mut files: Vec<_> = files.filter_map(|o| o.value).collect();
    if files.is_empty() {
        if !fstab && (kernel || !given.has("verify")) {
            return Ok((bu_mount::mounts().map_err(failure)?, 0));
        }
        files.push(OsStr::new("/etc/fstab"));
    }
    let mut mounts = Vec::new();
    let mut bad = 0;
    for file in files {
        // A pipe gives its data once.
        let data = bu_mount::load(file).map_err(|e| cannot(file, e))?;
        let mut ignored = |line: usize| {
            bad += 1;
            let what = format!(": parse error at line {line} -- ignored\n");
            let line = [b"findmnt: ", file.as_bytes(), what.as_bytes()].concat();
            let _ = io::stderr().write_all(&line);
        };
        mounts.extend(
            if !fstab && is_kernel_table(&data) {
                bu_mount::parse(&data, true)
            } else {
                bu_mount::parse_fstab(&data, &mut ignored)
            }
            .map_err(|e| cannot(file, e))?,
        );
    }
    Ok((mounts, bad))
}

/// Whether a table is laid out like /proc/self/mountinfo and not like fstab.
fn is_kernel_table(data: &[u8]) -> bool {
    let line = data
        .split(|&b| b == b'\n')
        .map(<[u8]>::trim_ascii)
        .find(|line| !line.is_empty() && !line.starts_with(b"#"));
    let mut words = line.unwrap_or_default().split(u8::is_ascii_whitespace);
    let digits = |word: Option<&[u8]>| word.is_some_and(|w| w.iter().all(u8::is_ascii_digit));
    digits(words.next()) && digits(words.next())
}

/// A source to compare with, in every form that a table may hold it.
struct Source<'a> {
    name: &'a OsStr,
    device: Option<PathBuf>,
    number: Option<(u64, u64)>,
}

/// A mount point as it was asked for, and with its links resolved.
struct Point {
    name: PathBuf,
    full: Option<PathBuf>,
}

struct Finder<'a> {
    given: &'a Given<'a>,
    mounts: &'a [Mount],
    /// The mount points of a table that a person wrote, with their links resolved. The
    /// kernel's own have none.
    places: Vec<Option<PathBuf>>,
    /// The mount point of -T.
    holder: Option<Point>,
    missing: bool,
    id: Option<u64>,
    shadowed: HashSet<usize>,
    last: HashMap<PathBuf, usize>,
}

impl<'a> Finder<'a> {
    fn new(given: &'a Given<'a>, mounts: &'a [Mount]) -> Result<Self, Failure> {
        let mut finder = Self {
            given,
            mounts,
            places: vec![None; mounts.len()],
            holder: None,
            missing: false,
            id: given.number("id", "id")?,
            shadowed: HashSet::new(),
            last: HashMap::new(),
        };
        let points = ["target", "mountpoint", "uniq"];
        if !given.0.operands.is_empty() || points.iter().any(|name| given.has(name)) {
            for (place, m) in finder.places.iter_mut().zip(mounts) {
                if m.id.is_none() && !given.has("nocanonicalize") {
                    *place = std::fs::canonicalize(&m.target).ok();
                }
            }
        }
        if let Some(path) = given.value("target") {
            let own = finder.point(path);
            // The path itself comes first as it is written, and then what holds it.
            let above = own.full.iter().flat_map(|full| full.ancestors());
            let above = above.take(if given.has("fstab") { 1 } else { usize::MAX });
            let holder = above.map(|path| finder.point(path.as_os_str()));
            let holds = |point: &Point| (0..mounts.len()).any(|i| finder.is_at(point, i));
            finder.holder = if given.has("invert") || holds(&own) {
                // With -i only what is mounted on the path itself is left out.
                Some(own)
            } else {
                holder.into_iter().find(holds)
            };
            finder.missing = finder.holder.is_none();
        }
        if given.has("shadowed") {
            let ids: HashMap<_, _> = (0..mounts.len())
                .filter_map(|i| Some((mounts[i].id?, i)))
                .collect();
            for m in mounts {
                let below = m.parent.and_then(|id| ids.get(&id));
                if let Some(&i) = below.filter(|&&i| mounts[i].target == m.target) {
                    finder.shadowed.insert(i);
                }
            }
        }
        if given.has("uniq") {
            // Each mount point as the table has it and with its links resolved, so that a
            // later mount hides an earlier one that names it in another way.
            for (i, m) in mounts.iter().enumerate() {
                let place = finder.places[i].as_deref();
                finder.last.insert(m.target.clone().into(), i);
                finder.last.extend(place.map(|place| (place.to_owned(), i)));
            }
        }
        Ok(finder)
    }

    fn point(&self, path: &OsStr) -> Point {
        Point {
            name: path.into(),
            full: self.full(path),
        }
    }

    /// Whether mount `i` is on the point.
    fn is_at(&self, point: &Point, i: usize) -> bool {
        let target = Path::new(&self.mounts[i].target);
        let full = point.full.as_deref();
        point.name == target
            || full.is_some_and(|full| full == target || self.places[i].as_deref() == Some(full))
    }

    /// The mounts that the options and the operands ask for.
    fn select(&mut self) -> Vec<usize> {
        let given = self.given;
        match given.0.operands[..] {
            [] => self.rows(given.value("source"), given.value("mountpoint")),
            [either] => {
                let mut rows = self.rows(Some(either), None);
                if rows.is_empty() {
                    rows = self.rows(None, Some(either));
                    // The name itself goes before a link to it. -M takes both alike.
                    let exact = |&i: &usize| Path::new(&self.mounts[i].target) == Path::new(either);
                    if given.has("first-only") && rows.iter().any(exact) {
                        rows.retain(exact);
                    }
                }
                rows
            }
            [source, target, ..] => self.rows(Some(source), Some(target)),
        }
    }

    /// Whether an option leaves mounts out.
    fn narrows(&self) -> bool {
        const NARROW: [&str; 10] = [
            "types", "options", "id", "real", "pseudo", "shadowed", "uniq", "invert", "df", "dfi",
        ];
        NARROW.iter().any(|name| self.given.has(name))
    }

    fn full(&self, path: &OsStr) -> Option<PathBuf> {
        if self.given.has("nocanonicalize") {
            std::path::absolute(path).ok()
        } else {
            std::fs::canonicalize(path).ok()
        }
    }

    fn rows(&mut self, source: Option<&OsStr>, target: Option<&OsStr>) -> Vec<usize> {
        if self.missing {
            return Vec::new();
        }
        let given = self.given;
        let source = source.map(|name| Source {
            name,
            device: match bu_probe::tags::split(name) {
                Some(_) => bu_probe::tags::device(name),
                None if Path::new(name).is_absolute() => self.full(name),
                None => None,
            },
            number: name.to_str().and_then(|name| {
                let (major, minor) = name.split_once(':')?;
                Some((major.parse().ok()?, minor.parse().ok()?))
            }),
        });
        let point = target.map(|path| self.point(path));
        let types = given.value("types");
        let options = given.value("options").map(OsStr::as_bytes);
        let bare = given.has("df") || given.has("dfi");
        let bare = bare && !given.has("all");
        let fits = |i: &usize| {
            let m = &self.mounts[*i];
            // The view of df shows tmpfs, and nothing else that keeps no data.
            let shown = bare && (m.kind == "tmpfs" || m.kind == "devtmpfs");
            let pseudo = is_pseudo(&m.kind);
            types.is_none_or(|types| bu_mount::matches(types, &m.kind))
                && options.is_none_or(|list| bu_mount::options_match(list, m.options.as_bytes()))
                && source.as_ref().is_none_or(|source| source.fits(m))
                && [&point, &self.holder]
                    .into_iter()
                    .flatten()
                    .all(|point| self.is_at(point, *i))
                && self.id.is_none_or(|id| m.id == Some(id))
                && (!given.has("real") || !pseudo || shown)
                && (!given.has("pseudo") || pseudo)
                && (!bare || !pseudo || shown)
                && (!given.has("shadowed") || self.shadowed.contains(i))
        };
        let invert = given.has("invert");
        (0..self.mounts.len())
            .filter(|i| fits(i) != invert)
            .filter(|&i| {
                // The kernel's table can be another namespace's, or a saved one, so its names
                // are not looked up here: two of them are always two places.
                let name = Path::new(&self.mounts[i].target);
                let mut same = [Some(name), self.places[i].as_deref()].into_iter().flatten();
                same.all(|name| self.last.get(name).is_none_or(|&last| last <= i))
            })
            .collect()
    }
}

impl Source<'_> {
    fn fits(&self, m: &Mount) -> bool {
        if m.source == self.name || self.number.is_some_and(|n| m.device == Some(n)) {
            return true;
        }
        let Some(device) = &self.device else {
            return false;
        };
        let name = Path::new(&m.source);
        name == device
            || bu_probe::tags::device(&m.source).is_some_and(|d| d == *device)
            || (name.starts_with("/dev") && name.canonicalize().is_ok_and(|d| d == *device))
    }
}

/// The types that keep nothing on a device or a server.
fn is_pseudo(kind: &OsStr) -> bool {
    const KINDS: &str = "anon_inodefs autofs bdev binder binfmt_misc bpf cgroup cgroup2 configfs cpuset \
        debugfs devfs devpts devtmpfs dlmfs dmabuf drm efivarfs fuse fuse.archivemount fuse.dumpfs fuse.encfs \
        fuse.gvfs-fuse-daemon fuse.gvfsd-fuse fuse.lxcfs fuse.portal fuse.rofiles-fuse \
        fuse.vmware-vmblock fuse.xwmfs fusectl hugetlbfs ipathfs mqueue nfsd none nsfs overlay \
        pidfs pipefs proc pstore ramfs resctrl rootfs rpc_pipefs securityfs selinuxfs smackfs sockfs \
        spufs sysfs tmpfs tracefs vboxsf virtiofs";
    KINDS.split_ascii_whitespace().any(|name| kind == name)
}

/// The rows, and everything mounted below them, in the order of the table.
fn with_submounts(mounts: &[Mount], rows: &[usize]) -> Vec<usize> {
    let mut children = HashMap::<u64, Vec<usize>>::new();
    for (i, m) in mounts.iter().enumerate() {
        if let Some(parent) = m.parent {
            children.entry(parent).or_default().push(i);
        }
    }
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for &row in rows {
        let mut stack = vec![row];
        while let Some(i) = stack.pop() {
            if !seen.insert(i) {
                continue;
            }
            found.push(i);
            if let Some(list) = mounts[i].id.and_then(|id| children.get(&id)) {
                stack.extend(list.iter().rev());
            }
        }
    }
    found
}

/// For each row the one it hangs from: the nearest mount above that is shown.
fn parents(mounts: &[Mount], rows: &[usize]) -> Vec<Option<usize>> {
    let ids = rows.iter().enumerate();
    let ids: HashMap<_, _> = ids
        .filter_map(|(at, &row)| Some((mounts[row].id?, at)))
        .collect();
    let above: HashMap<_, _> = mounts
        .iter()
        .filter_map(|m| Some((m.id?, m.parent?)))
        .collect();
    let parent = |&row: &usize| {
        let mut id = mounts[row].parent?;
        // Bound the walk on cyclic mountinfo input.
        for _ in 0..mounts.len() {
            if let Some(&at) = ids.get(&id) {
                return Some(at);
            }
            id = *above.get(&id)?;
        }
        None
    };
    rows.iter().map(parent).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cycle_of_parents_ends() {
        let text = b"1 2 0:1 / /a rw - x x rw\n2 1 0:2 / /b rw - x x rw\n";
        let mounts = bu_mount::parse(text, true).unwrap();
        assert_eq!(with_submounts(&mounts, &[0]), [0, 1]);
        assert_eq!(parents(&mounts, &[0]), [Some(0)]);
    }

    /// A saved table of the kernel can be from a machine that has no link where this one does.
    #[test]
    fn names_in_a_table_of_the_kernel_are_not_looked_up() {
        let dir = std::env::temp_dir().join(format!("findmnt-saved-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("dir")).unwrap();
        let dir = dir.canonicalize().unwrap();
        let _ = std::os::unix::fs::symlink("dir", dir.join("link"));
        let table = dir.join("table");
        let shown = dir.display();
        let find = |text: String, args: &[&str]| {
            std::fs::write(&table, text).unwrap();
            let mut all: Vec<OsString> = vec!["-F".into(), (&table).into()];
            all.extend(args.iter().map(OsString::from));
            let mut out = Vec::new();
            run(&bu_opt::getopt_native(OPTIONS, &all).unwrap(), &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let uniq = ["-U", "-ln", "-o", "TARGET"];
        let line = |id: u8, name: &str| format!("{id} 1 0:{id} / {shown}/{name} rw - tmpfs t rw\n");
        let saved = line(2, "link") + &line(3, "dir");
        assert_eq!(find(saved.clone(), &uniq), format!("{shown}/link\n{shown}/dir\n"));
        let twice = line(2, "dir") + &line(3, "link") + &line(4, "dir");
        assert_eq!(find(twice, &uniq), format!("{shown}/link\n{shown}/dir\n"));
        // Neither the same place twice nor a name with a link in it.
        assert_eq!(find(saved, &["-x"]), "Success, no errors or warnings detected\n");
        // A table that a person writes is for this system, and names one place in two ways.
        let line = |name: &str| format!("none {shown}/{name} tmpfs defaults 0 0\n");
        assert_eq!(find(line("link") + &line("dir"), &uniq), format!("{shown}/dir\n"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Inode counts are numbers beside one another, as beside a number.
    #[test]
    fn filters_compare_inode_counts_as_numbers() {
        let cell = |name: &str| match name {
            "INO.USED" => b"900".to_vec(),
            "INO.AVAIL" => b"1000".to_vec(),
            _ => b"9%".to_vec(),
        };
        for (text, holds) in [
            ("INO.USED > INO.AVAIL", false),
            ("INO.USED < INO.AVAIL", true),
            ("INO.USED > 1000", false),
            ("INO.USED =~ \"^9\" && INO.USE% > \"5\"", true),
        ] {
            let filter = filter_of(OsStr::new(text), &Show::default()).unwrap();
            assert_eq!(filter.test(&cell).unwrap(), holds, "{text}");
        }
    }

    #[test]
    fn verify_checks_what_it_is_pointed_at() {
        let dir = std::env::temp_dir().join(format!("findmnt-verify-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("dir")).unwrap();
        let dir = dir.canonicalize().unwrap();
        std::fs::write(dir.join("file"), "").unwrap();
        let shown = dir.display();
        let table = dir.join("table");
        let verify = |text: String, more: &[&str]| {
            std::fs::write(&table, text).unwrap();
            let mut args: Vec<OsString> = vec!["--verify".into(), "-F".into(), (&table).into()];
            args.extend(more.iter().map(OsString::from));
            let parsed = bu_opt::getopt_native(OPTIONS, &args).unwrap();
            let mut out = Vec::new();
            let good = run(&parsed, &mut out).unwrap();
            (good, String::from_utf8(out).unwrap())
        };
        // The last entry is the one with the mistake.
        let two = format!("none {shown}/dir tmpfs\nnone {shown}/no\\033e tmpfs\n");
        let missing = "[E] unreachable on boot required target: No such file or directory";
        assert!(verify(two.clone(), &["-f"]).0);
        assert_eq!(
            verify(two, &["-f", "-d", "backward"]),
            (false, format!("{shown}/no\\x1be\n   {missing}\n"))
        );
        for (source, target, options, mistake) in [
            (
                "file",
                "dir",
                "bind",
                "target is a directory, and the source is not",
            ),
            (
                "file",
                "dir",
                "rbind",
                "target is a directory, and the source is not",
            ),
            (
                "file",
                "dir",
                "move",
                "target is a directory, and the source is not",
            ),
            ("dir", "file", "bind", "target is not a directory"),
            ("file", "file", "bind", ""),
            ("dir", "dir", "bind", ""),
            ("missing", "dir", "bind", ""),
        ] {
            let line = format!("{shown}/{source} {shown}/{target} none {options} 0 0\n");
            let (good, out) = verify(line, &[]);
            let found = out.contains(&format!("[E] {mistake}\n"));
            assert_eq!(
                (good, found),
                (mistake.is_empty(), !good),
                "{source} {target} {out}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn help_lists_every_option() {
        assert_eq!(bu_opt::unlisted(OPTIONS, HELP), Vec::<String>::new());
    }
}
