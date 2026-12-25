//! lsfd(1): list the files that processes hold open, or have mapped, and what
//! is known of each.
//!
//! The columns, the layout, and the messages are util-linux 2.41.5's, observed
//! as a black box. The files come from proc(5).
#![forbid(unsafe_code)]
mod cells;
mod collect;
mod columns;
mod kernel;
mod sockets;
mod waits;

use bu_filter::Filter;
use bu_opt::{Arg::*, Parsed, Spec};
use bu_proc::Proc;
use bu_table::{Column, Format, Table};
use cells::View;
use collect::{Entry, Files, Wanted};
use columns::{Known, COLUMNS};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    ffi::OsString,
    io::{self, IsTerminal, Write},
    num::IntErrorKind,
    os::fd::AsFd,
    process::ExitCode,
};

const NAME: &str = "lsfd";
const DEFAULT: &str = "COMMAND,PID,USER,ASSOC,XMODE,TYPE,SOURCE,MNTID,INODE,NAME";
const THREADS: &str = "COMMAND,PID,TID,USER,ASSOC,XMODE,TYPE,SOURCE,MNTID,INODE,NAME";

const OPTIONS: &[Spec] = &[
    Spec::new("threads", Some('l'), Flag),
    Spec::new("json", Some('J'), Flag),
    Spec::new("noheadings", Some('n'), Flag),
    Spec::new("output", Some('o'), Required),
    Spec::new("raw", Some('r'), Flag),
    Spec::new("notruncate", Some('u'), Flag),
    Spec::new("pid", Some('p'), Required),
    Spec::new("inet", Some('i'), Optional),
    Spec::new("filter", Some('Q'), Required),
    Spec::new("debug-filter", None, Flag),
    Spec::new("counter", Some('C'), Required),
    Spec::new("dump-counters", None, Flag),
    Spec::new("hyperlink", None, Optional),
    Spec::new("summary", None, Optional),
    Spec::new("list-columns", Some('H'), Flag),
    Spec::new("help", Some('h'), Flag),
    Spec::new("version", Some('V'), Flag),
];

const HELP: &str = "
Usage:
 lsfd [options]

List the files that processes have open or mapped.

Options:
 -l, --threads           list the files of each thread
 -p, --pid PIDS          only these processes, with commas or blanks between
 -i[4|6], --inet[=4|6]   only IPv4 or IPv6 sockets, or both
 -Q, --filter EXPR       only the files that match an expression
     --debug-filter      print the expression as JSON, and stop
 -o, --output LIST       choose the columns, or add some with +LIST
 -J, --json              print JSON
 -r, --raw               print the values without alignment
 -n, --noheadings        leave out the headings
 -u, --notruncate        never cut a column short
     --hyperlink[=WHEN]  link paths in a terminal: always, never, or auto

     --summary[=WHEN]    print counters: only, append, or never
 -C, --counter NAME:EXPR count the files that match an expression
     --dump-counters     print the counters of the summary

 -H, --list-columns      list the columns
 -h, --help              show this help
 -V, --version           show the version

See lsfd(1).
";

/// The counters of a summary where none is given.
const COUNTERS: [(&str, &str); 16] = [
    ("processes", "ASSOC == 'cwd'"),
    ("root owned processes", "(ASSOC == 'cwd') && (UID == 0)"),
    ("kernel threads", "(ASSOC == 'cwd') && KTHREAD"),
    ("open files", "FD >= 0"),
    ("RO open files", "(FD >= 0) and (MODE == 'r--')"),
    ("WO open files", "(FD >= 0) and (MODE == '-w-')"),
    ("shared mappings", "ASSOC == 'shm'"),
    ("RO shared mappings", "(ASSOC == 'shm') and (MODE == 'r--')"),
    ("WO shared mappings", "(ASSOC == 'shm') and (MODE == '-w-')"),
    ("regular files", "(FD >= 0) && (STTYPE == 'REG')"),
    ("directories", "(FD >= 0) && (STTYPE == 'DIR')"),
    ("sockets", "(FD >= 0) && (STTYPE == 'SOCK')"),
    ("fifos/pipes", "(FD >= 0) && (STTYPE == 'FIFO')"),
    ("character devices", "(FD >= 0) && (STTYPE == 'CHR')"),
    ("block devices", "(FD >= 0) && (STTYPE == 'BLK')"),
    ("unknown types", "(FD >= 0) && (STTYPE == 'UNKN')"),
];

/// The protocols of internet sockets, by TYPE.
const INET4: [&str; 6] = ["TCP", "UDP", "UDP-Lite", "RAW", "PING", "SCTP"];
const INET6: [&str; 5] = ["TCPv6", "UDPv6", "UDPLITEv6", "RAWv6", "PINGv6"];

/// What ends the command: a message, or None where the reference is silent.
type Failure = Option<String>;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Summary {
    #[default]
    Never,
    Only,
    Append,
}

#[derive(Default)]
struct Options<'a> {
    threads: bool,
    headings: bool,
    format: Format,
    whole: bool,
    pids: Vec<u32>,
    /// List only sockets of IPv4, or of IPv6.
    internet: Option<(bool, bool)>,
    output: Option<&'a [u8]>,
    filters: Vec<&'a [u8]>,
    counters: Vec<(&'a [u8], &'a [u8])>,
    summary: Summary,
    links: bool,
}

/// `text` as `-p` gives it: numbers with commas or blanks between them.
fn pids(text: &[u8], list: &mut Vec<u32>) -> Result<(), Failure> {
    let apart = |b: &u8| b.is_ascii_whitespace() || *b == b',';
    let mut rest = text.trim_ascii_start();
    while !rest.is_empty() {
        let digits = usize::from(matches!(rest[0], b'+' | b'-'));
        let end = digits + rest[digits..].iter().take_while(|b| b.is_ascii_digit()).count();
        let shown = String::from_utf8_lossy(rest);
        if end == digits || rest.get(end).is_some_and(|b| !apart(b)) {
            let bad = String::from_utf8_lossy(&rest[if end == digits { 0 } else { end }..]);
            return Err(Some(format!("garbage at the end of pid specification: {bad}")));
        }
        let word = String::from_utf8_lossy(&rest[..end]);
        match word.parse::<i64>() {
            Ok(..0) => return Err(Some(format!("out of range value for pid specification: {shown}"))),
            // No process has a number that is too large.
            Ok(pid) => list.push(pid.try_into().unwrap_or(u32::MAX)),
            Err(e) => {
                let range = matches!(e.kind(), IntErrorKind::PosOverflow | IntErrorKind::NegOverflow);
                let reason = if range { ": Numerical result out of range" } else { "" };
                return Err(Some(format!("unexpected value for pid specification: {shown}{reason}")));
            }
        }
        rest = &rest[end..];
        rest = &rest[rest.iter().take_while(|b| apart(b)).count()..];
    }
    Ok(())
}

/// `NAME:EXPR` of `-C`.
fn counter(text: &[u8]) -> Result<(&[u8], &[u8]), Failure> {
    let shown = String::from_utf8_lossy(text);
    let at = text.iter().position(|&b| b == b':').filter(|&at| at > 0);
    let at = at.ok_or_else(|| format!("no name for counter: -C/--counter {shown}"))?;
    let (name, expression) = (&text[..at], &text[at + 1..]);
    if name.contains(&b'{') {
        let name = String::from_utf8_lossy(name);
        return Err(Some(format!("don't use `{{' in the name of a counter: {name}")));
    }
    if expression.is_empty() {
        return Err(Some(format!("empty counter expression given: -C/--counter {shown}")));
    }
    Ok((name, expression))
}

impl<'a> Options<'a> {
    fn parse(parsed: &Parsed<'a>) -> Result<Self, Failure> {
        let mut given = Self { headings: true, ..Self::default() };
        let mut linked = None;
        for option in &parsed.options {
            let value = option.value.map(|value| value.as_encoded_bytes());
            let text = value.unwrap_or_default();
            let shown = String::from_utf8_lossy(text);
            match option.name {
                "threads" => given.threads = true,
                "json" => given.format = Format::Json,
                "raw" if given.format != Format::Json => given.format = Format::Raw,
                "noheadings" => given.headings = false,
                "notruncate" => given.whole = true,
                "output" => given.output = value,
                "pid" => pids(text, &mut given.pids)?,
                "filter" => given.filters.push(text),
                "counter" => given.counters.push(counter(text)?),
                "inet" => {
                    let (four, six) = given.internet.unwrap_or((true, true));
                    let value = value.map(|value| value.strip_prefix(b"=").unwrap_or(value));
                    let shown = String::from_utf8_lossy(value.unwrap_or_default());
                    // No socket passes both -i4 and -i6.
                    given.internet = Some(match value {
                        None => (four, six),
                        Some(b"4") => (four, false),
                        Some(b"6") => (false, six),
                        Some(_) => return Err(Some(format!("unknown -i/--inet argument: {shown}"))),
                    })
                }
                "summary" => {
                    given.summary = match value {
                        None | Some(b"only") => Summary::Only,
                        Some(b"append") => Summary::Append,
                        Some(b"never") => Summary::Never,
                        Some(_) => return Err(Some("unsupported --summary argument".into())),
                    }
                }
                "hyperlink" => {
                    linked = match value {
                        None | Some(b"auto") => None,
                        Some(b"always") => Some(true),
                        Some(b"never") => Some(false),
                        Some(_) => return Err(Some(format!("invalid hyperlink argument: '{shown}'"))),
                    }
                }
                _ => {}
            }
        }
        // Without the option there are no links at all.
        let asked = parsed.options.iter().any(|option| option.name == "hyperlink");
        given.links = asked && linked.unwrap_or_else(|| io::stdout().is_terminal());
        given.pids.sort_unstable();
        given.pids.dedup();
        Ok(given)
    }

    fn columns(&self) -> Result<Vec<&'static Known>, Failure> {
        let usual = if self.threads { THREADS } else { DEFAULT }.as_bytes();
        let list = |text| bu_table::list(text, columns::find);
        let Some(output) = self.output else { return list(usual) };
        if output.split(|&b| b == b',' || b == b'+').any(|word| word.eq_ignore_ascii_case(BPF_NAME)) {
            return Err(Some(NO_BPF_NAME.into()));
        }
        Ok(match output.strip_prefix(b"+") {
            Some(more) => [list(usual)?, list(more)?].concat(),
            None => list(output)?,
        })
    }
}

/// The one column of the reference that is not there. Only bpf(2) tells it.
const BPF_NAME: &[u8] = b"BPF.NAME";
const NO_BPF_NAME: &str = "the BPF.NAME column is not supported";

/// Read an expression, and add the columns it uses to `used`.
fn filter(text: &[u8], used: &RefCell<BTreeSet<&'static str>>) -> Result<Filter, Failure> {
    if text.trim_ascii().is_empty() {
        return Ok(Filter::all());
    }
    const UNKNOWN: &str = "unknown column: ";
    let column = |word: &[u8]| {
        if word.eq_ignore_ascii_case(BPF_NAME) {
            return Err(io::Error::other(NO_BPF_NAME));
        }
        let known = columns::find(word)
            .ok_or_else(|| io::Error::other(format!("{UNKNOWN}{}", String::from_utf8_lossy(word))))?;
        used.borrow_mut().insert(known.column.name);
        Ok((known.column.name.to_owned(), known.kind()))
    };
    bu_filter::parse(text, &column).map_err(|e| {
        let reason = bu_diag::file_error(&e);
        Some(if reason.starts_with(UNKNOWN) || reason == NO_BPF_NAME {
            reason
        } else {
            format!("failed to parse \"{}\": {reason}", String::from_utf8_lossy(text))
        })
    })
}

fn system(e: io::Error) -> Failure {
    Some(bu_diag::file_error(&e))
}
fn written(e: io::Error) -> Failure {
    Some(bu_diag::write_error(&e))
}

/// A link to a path on this host, with what a URL cannot hold in percent.
fn link(host: &[u8], path: &[u8]) -> String {
    let encode = |bytes: &[u8]| -> String {
        let plain = |b: &u8| b.is_ascii_alphanumeric() || b"/-._~".contains(b);
        bytes.iter().map(|b| if plain(b) { char::from(*b).to_string() } else { format!("%{b:02X}") }).collect()
    };
    format!("file://{}{}", encode(host), encode(path))
}

fn list(given: &Options<'_>, proc: &Proc, out: &mut dyn Write) -> Result<(), Failure> {
    let columns = given.columns()?;
    let used = RefCell::new(columns.iter().map(|known| known.column.name).collect::<BTreeSet<_>>());
    let mut wanted = Filter::all();
    for text in &given.filters {
        wanted = wanted.and(filter(text, &used)?);
    }
    let mut counters = Vec::new();
    if given.summary != Summary::Never {
        let usual = COUNTERS.map(|(name, text)| (name.as_bytes(), text.as_bytes()));
        let chosen = if given.counters.is_empty() { &usual[..] } else { &given.counters };
        for (name, text) in chosen {
            counters.push((*name, filter(text, &used)?, 0u64));
        }
    }
    let used = used.into_inner();
    let uses = |names: &[&str]| used.iter().any(|name| names.contains(name));
    let of_sockets = |name: &str| {
        let families = ["SOCK.", "INET", "TCP.", "UDP", "RAW.", "PING.", "UNIX.", "NETLINK.", "PACKET.", "VSOCK."];
        families.iter().any(|family| name.starts_with(family))
    };
    let sockets =
        given.internet.is_some() || uses(&["NAME", "TYPE", "ENDPOINTS"]) || used.iter().any(|name| of_sockets(name));
    let read = Wanted { threads: given.threads, watched: uses(&["XMODE"]), sockets };
    let files = Files::collect(proc, &given.pids, &read).map_err(system)?;
    let users = proc.names(false);
    let view = View { files: &files, users: &users };
    let mut table = Table {
        name: NAME,
        columns: columns.iter().map(|known| known.column).collect(),
        flat: true,
        ..Table::default()
    };
    let host = if given.links { proc.read("sys/kernel/hostname").unwrap_or_default() } else { Vec::new() };
    let linked = |entry: &Entry| {
        let here = matches!(&entry.status, Ok(status) if status.links > 0 && matches!(status.kind(), "REG" | "DIR"));
        entry.name.as_deref().filter(|name| here && name.starts_with(b"/")).map(|name| link(host.trim_ascii(), name))
    };
    for (at, entry) in files.entries.iter().enumerate() {
        let get = |name: &str| view.cell(entry, at, name);
        if let Some((four, six)) = given.internet {
            let kind = get("TYPE");
            let is = |list: &[&str]| list.iter().any(|name| name.as_bytes() == kind);
            if !(four && is(&INET4) || six && is(&INET6)) {
                continue;
            }
        }
        if !wanted.test(&get).map_err(system)? {
            continue;
        }
        for (_, filter, count) in &mut counters {
            *count += u64::from(filter.test(&get).map_err(system)?);
        }
        if given.summary == Summary::Only {
            continue;
        }
        if let Some(link) = linked(entry).filter(|_| given.links) {
            for (column, known) in columns.iter().enumerate() {
                if matches!(known.column.name, "NAME" | "KNAME") {
                    table.links.insert((table.rows.len(), column), link.clone());
                }
            }
        }
        table.rows.push(columns.iter().map(|known| get(known.column.name)).collect());
    }
    if given.summary != Summary::Only {
        let width = bu_sys::terminal::window_size(io::stdout().as_fd()).ok().map(|size| match size.ws_col {
            0 => 80,
            columns => columns.into(),
        });
        table.width = width.filter(|_| !given.whole);
        table.print(out, given.format, given.headings).map_err(written)?;
    }
    if given.summary != Summary::Never {
        let summary = Table {
            name: "lsfd-summary",
            columns: vec![Column::number("VALUE", 0), Column::text("COUNTER")],
            rows: counters.iter().map(|(name, _, count)| vec![count.to_string().into(), name.to_vec()]).collect(),
            ..Table::default()
        };
        summary.print(out, given.format, given.headings).map_err(written)?;
    }
    Ok(())
}

/// `-H`: the columns with their types.
fn describe(format: Format, out: &mut dyn Write) -> io::Result<()> {
    let row = |known: &Known| [known.column.name, known.type_name(), known.about].map(Into::into).to_vec();
    let table = Table {
        name: "lsfd-columns",
        columns: vec![
            Column { right: true, ..Column::text("HOLDER") },
            Column::text("TYPE"),
            Column::text("DESCRIPTION"),
        ],
        rows: COLUMNS.iter().map(row).collect(),
        ..Table::default()
    };
    table.print(out, format, false)
}

fn run(args: &[OsString], proc: &Proc, out: &mut dyn Write) -> Result<(), Failure> {
    let again = format!("Try '{NAME} --help' for more information.");
    let parsed = bu_opt::parse_native(OPTIONS, args, false, |_| false)
        .map_err(|reason| format!("{}\n{again}", reason.to_string_lossy()))?;
    let asked = |name: &str| parsed.options.iter().any(|option| option.name == name);
    if asked("help") {
        return out.write_all(HELP.as_bytes()).map_err(written);
    }
    if asked("version") {
        return writeln!(out, "{}", bu_diag::version_line(NAME, env!("CARGO_PKG_VERSION"))).map_err(written);
    }
    let given = Options::parse(&parsed)?;
    if !parsed.operands.is_empty() {
        bu_sys::eprintln!("{again}");
        return Err(None);
    }
    if asked("list-columns") {
        return describe(given.format, out).map_err(written);
    }
    if asked("dump-counters") {
        let custom = !given.counters.is_empty();
        let mut text = format!("{} counter specs:\n", if custom { "custom" } else { "default" }).into_bytes();
        let usual = COUNTERS.map(|(name, text)| (name.as_bytes(), text.as_bytes()));
        for (name, expression) in if custom { &given.counters } else { &usual[..] } {
            text.extend([b"\t", *name, b":", *expression, b"\n"].concat());
        }
        return out.write_all(&text).map_err(written);
    }
    if asked("debug-filter") && !given.filters.is_empty() {
        let mut whole = Filter::all();
        for text in &given.filters {
            whole = whole.and(filter(text, &RefCell::default())?);
        }
        return out.write_all(whole.dump().as_bytes()).map_err(written);
    }
    list(&given, proc, out)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    // What the caller left open is not a use of the file by lsfd.
    let _ = bu_sys::accounts::session::close_from(3);
    let args: Vec<_> = argv.skip(1).collect();
    let mut out = io::BufWriter::with_capacity(1 << 16, bu_sys::Stdout);
    let result = run(&args, &Proc::new("/"), &mut out);
    match result.and(out.flush().map_err(written)) {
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
