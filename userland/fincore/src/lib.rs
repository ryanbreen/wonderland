//! fincore(1) of util-linux 2.41.5, from its manual page and its output.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use bu_table::{Column, Format, Kind, Table};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    process::ExitCode,
};

const HELP: &str = "Usage: fincore [OPTION]... FILE...
Report how much of each file is in memory.
  -J, --json                Write JSON.
  -b, --bytes               Write exact sizes, in bytes.
  -n, --noheadings          Leave out the column names.
  -o, --output LIST         Show these columns, or with a leading + add them to the usual ones.
      --output-all          Show every column.
  -r, --raw                 Separate the values with one space.
  -h, --help                Show this summary.
  -V, --version             Print the release.
Columns:
  PAGES, RES                      What is in memory, in pages and as a size
  SIZE, FILE                      The size of the file, and its name
  DIRTY_PAGES, DIRTY              What is changed and not yet written
  WRITEBACK_PAGES, WRITEBACK      What is being written
  EVICTED_PAGES, EVICTED          What was in memory and is no longer
  RECENTLY_EVICTED_PAGES, RECENTLY_EVICTED
                                  What was evicted so recently that memory is short for it
";

const OPTIONS: &[Spec] = &[
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("bytes", Some('b'), Arg::Flag),
    Spec::new("noheadings", Some('n'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("output-all", None, Arg::Flag),
    Spec::new("raw", Some('r'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

const fn size(name: &'static str) -> Column {
    Column { right: true, least: 5, ..Column::text(name) }
}

/// In the order of --output-all.
const COLUMNS: [Column; 12] = [
    Column::number("PAGES", 1),
    size("SIZE"),
    Column { least: 4, ..Column::text("FILE") },
    size("RES"),
    Column::number("DIRTY_PAGES", 1),
    size("DIRTY"),
    Column::number("WRITEBACK_PAGES", 1),
    size("WRITEBACK"),
    Column::number("EVICTED_PAGES", 1),
    size("EVICTED"),
    Column::number("RECENTLY_EVICTED_PAGES", 1),
    size("RECENTLY_EVICTED"),
];
const USUAL: &[u8] = b"RES,PAGES,SIZE,FILE";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("fincore");
    bu_sys::quiet_sigpipe();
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
    if parsed.operands.is_empty() {
        return diag.usage("no file specified", 1);
    }
    let columns = match columns(&parsed) {
        Ok(columns) => columns,
        Err(Some(message)) => return diag.error(message, 1),
        Err(None) => return ExitCode::FAILURE,
    };
    match report(&parsed, columns) {
        Ok(status) => ExitCode::from(status),
        Err(e) => diag.error(e, 1),
    }
}

fn columns(parsed: &Parsed) -> Result<Vec<Column>, Option<String>> {
    let find = |word: &[u8]| COLUMNS.into_iter().find(|column| column.name.as_bytes().eq_ignore_ascii_case(word));
    let all = parsed.options.iter().any(|option| option.name == "output-all");
    let mut usual = if all { COLUMNS.to_vec() } else { bu_table::list(USUAL, find)? };
    let list = parsed.options.iter().rev().find(|option| option.name == "output").and_then(|option| option.value);
    let Some(list) = list.map(OsStrExt::as_bytes) else { return Ok(usual) };
    Ok(match list.strip_prefix(b"+") {
        Some(more) => {
            usual.extend(bu_table::list(more, find)?);
            usual
        }
        None => bu_table::list(list, find)?,
    })
}

fn report(parsed: &Parsed, mut columns: Vec<Column>) -> io::Result<u8> {
    let has = |name| parsed.options.iter().any(|option| option.name == name);
    let bytes = has("bytes");
    let amount = |n: u64| if bytes { n.to_string() } else { bu_table::size(n) }.into_bytes();
    let mut rows = Vec::new();
    let mut status = 0;
    let complain = |what: &str, name: &[u8], error: &io::Error| {
        let mut out = bu_sys::messages().lock();
        let reason = bu_diag::file_error(error);
        let name = bu_table::escape(name, b"");
        let line = [format!("fincore: {what}: ").as_bytes(), &name, format!(": {reason}\n").as_bytes()].concat();
        // Nobody reads the messages when this fails.
        let _ = out.write_all(&line);
    };
    for name in &parsed.operands {
        let name = name.as_bytes();
        // A named pipe without a writer would keep the open waiting.
        let mut options = File::options();
        options.read(true).custom_flags(bu_sys::OpenFlags::NONBLOCK as i32);
        let opened = options.open(std::ffi::OsStr::from_bytes(name)).and_then(|file| Ok((file.metadata()?, file)));
        let (known, file) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                complain("failed to open", name, &e);
                status = 1;
                continue;
            }
        };
        // Only a regular file has pages of its own. The rest are passed over.
        if !known.is_file() {
            continue;
        }
        let page = bu_sys::page_size()?;
        let (pages, more) = match bu_sys::cached_pages(&file) {
            Ok(found) => (found.resident, Some(found)),
            Err(e) => {
                // Other systems, and Linux before 6.5, have only mincore(2).
                if !matches!(e.kind(), io::ErrorKind::Unsupported) {
                    complain("failed to do cachestat", name, &e);
                }
                match bu_sys::resident_pages(&file, known.len(), page) {
                    Ok(pages) => (pages, None),
                    Err(e) => {
                        complain("failed to do mincore", name, &e);
                        status = 1;
                        continue;
                    }
                }
            }
        };
        let cell = |column: &Column| {
            let of = |pick: fn(&bu_sys::CachedPages) -> u64| more.as_ref().map(pick);
            let count = match column.name.trim_end_matches("_PAGES") {
                "FILE" => return name.to_vec(),
                "SIZE" => return amount(known.len()),
                "RES" | "PAGES" => Some(pages),
                "DIRTY" => of(|m| m.dirty),
                "WRITEBACK" => of(|m| m.writeback),
                "EVICTED" => of(|m| m.evicted),
                _ => of(|m| m.recently_evicted),
            };
            match count {
                None => Vec::new(),
                Some(n) if column.kind == Kind::Number => n.to_string().into_bytes(),
                Some(n) => amount(n * page),
            }
        };
        rows.push(columns.iter().map(cell).collect());
    }
    if bytes {
        // JSON shows a size in bytes as a number.
        columns.iter_mut().filter(|column| column.right).for_each(|column| column.kind = Kind::Number);
    }
    let format = match () {
        _ if has("json") => Format::Json,
        _ if has("raw") => Format::Raw,
        _ => Format::Table,
    };
    let table = Table { name: "fincore", columns, rows, flat: true, ..Table::default() };
    table.print(&mut bu_sys::stdout(), format, !has("noheadings"))?;
    Ok(status)
}
