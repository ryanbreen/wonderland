#![forbid(unsafe_code)]
mod grid;
mod style;
mod table;

use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, IsTerminal, Write},
    os::fd::AsFd,
    process::ExitCode,
};
use table::{Field, Kind, Table};

const HELP: &str = r#"Usage: column [OPTION]... [FILE]...
Arrange lines in columns, or line up their fields as a table.

  -c, --output-width N             Fit N characters, or 'unlimited'
  -x, --fillrows                   Fill rows before columns
  -S, --use-spaces N               Put N spaces between columns, not tabs
  -L, --keep-empty-lines           Do not leave out empty lines

  -t, --table                      Make a table
  -s, --separator CHARS            Each of CHARS ends a field, not spaces and tabs
  -o, --output-separator TEXT      Print TEXT between columns
  -l, --table-columns-limit N      The rest of a line is in field N
  -N, --table-columns NAMES        Name the columns, with commas between
  -C, --table-column PROPERTIES    Describe the next column: name=TEXT, right, trunc, wrap,
                                   noextreme, hidden, json=TYPE
  -d, --table-noheadings           Do not print the names
  -e, --table-header-repeat        Print the names on each page of a terminal
  -m, --table-maxout               Fill the whole width
  -O, --table-order COLUMNS        Put these columns first
  -H, --table-hide COLUMNS         Do not print these columns
  -R, --table-right COLUMNS        Align these columns to the right
  -T, --table-truncate COLUMNS     Cut these columns if the table is too wide
  -W, --table-wrap COLUMNS         Print these columns on more lines if the table is too wide
  -E, --table-noextreme COLUMNS    Let the longest cells of these columns run over
  -r, --tree COLUMN                Draw a tree in this column
  -i, --tree-id COLUMN             The column with the ID of each row
  -p, --tree-parent COLUMN         The column with the ID of what the row is under
  -J, --json                       Print JSON
  -n, --table-name NAME            Name the table in JSON

  -h, --help                       Print this help
  -V, --version                    Print version

COLUMNS holds names and numbers, with commas between.
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("table", Some('t'), Arg::Flag),
    Spec::new("input-separator", None, Arg::Required),
    Spec::new("separator", Some('s'), Arg::Required),
    Spec::new("output-separator", Some('o'), Arg::Required),
    Spec::new("table-columns", Some('N'), Arg::Required),
    Spec::new("table-column", Some('C'), Arg::Required),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("table-name", Some('n'), Arg::Required),
    Spec::new("table-right", Some('R'), Arg::Required),
    Spec::new("table-truncate", Some('T'), Arg::Required),
    Spec::new("table-wrap", Some('W'), Arg::Required),
    Spec::new("table-noextreme", Some('E'), Arg::Required),
    Spec::new("table-maxout", Some('m'), Arg::Flag),
    Spec::new("output-width", Some('c'), Arg::Required),
    Spec::new("fillrows", Some('x'), Arg::Flag),
    Spec::new("table-noheadings", Some('d'), Arg::Flag),
    Spec::new("keep-empty-lines", Some('L'), Arg::Flag),
    Spec::new("table-empty-lines", None, Arg::Flag),
    Spec::new("table-header-repeat", Some('e'), Arg::Flag),
    Spec::new("table-hide", Some('H'), Arg::Required),
    Spec::new("table-order", Some('O'), Arg::Required),
    Spec::new("table-columns-limit", Some('l'), Arg::Required),
    Spec::new("tree", Some('r'), Arg::Required),
    Spec::new("tree-id", Some('i'), Arg::Required),
    Spec::new("tree-parent", Some('p'), Arg::Required),
    Spec::new("use-spaces", Some('S'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// What separates the fields of a table without -s.
const BLANKS: [char; 2] = [' ', '\t'];

/// A count, or what follows the message that refuses it.
fn number(s: &str) -> Result<usize, &'static str> {
    let text = s.trim_ascii_start();
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("");
    }
    text.parse().map_err(|_| ": Numerical result out of range")
}

/// A column from the properties of -C. One that is not known is passed over, as the
/// original does.
fn field(properties: &str) -> Field {
    let mut field = Field::default();
    for property in properties.split(',') {
        match property.split_once('=') {
            Some(("name", name)) => field.name = name.into(),
            Some(("json", kind)) => {
                field.kind = match kind {
                    "number" | "float" => Kind::Number,
                    "boolean" => Kind::Flag,
                    "array-string" | "array-number" => Kind::List,
                    _ => Kind::Text,
                }
            }
            Some(_) => {}
            None => match property {
                "right" => field.right = true,
                "trunc" => field.cut = true,
                "wrap" => field.wrap = true,
                "noextreme" => field.spill = true,
                "hidden" => field.hidden = true,
                _ => {}
            },
        }
    }
    field
}

/// The fields of a line, which are at most `limit`.
fn fields<'a>(line: &'a str, separators: Option<&str>, limit: usize) -> Vec<&'a str> {
    if let Some(chars) = separators {
        return line.splitn(limit, |c| chars.contains(c)).collect();
    }
    let mut rest = line.trim_start_matches(BLANKS);
    let mut fields = Vec::new();
    while !rest.is_empty() && fields.len() + 1 < limit {
        let Some((value, tail)) = rest.split_once(BLANKS) else {
            break;
        };
        fields.push(value);
        rest = tail.trim_start_matches(BLANKS)
    }
    if !rest.is_empty() {
        fields.push(rest)
    }
    fields
}

fn undefined(name: &str) -> io::Error {
    io::Error::other(format!("undefined column name '{name}'"))
}

/// A column by its name, or by its number, which counts from 1, or from the last one back
/// when negative.
fn find(name: &str, all: &[Field]) -> io::Result<usize> {
    let digits = |s: &str| {
        let ok = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| s.parse::<usize>().ok())?
    };
    let found = if let Some(back) = name.strip_prefix('-').and_then(digits) {
        all.len().checked_sub(back)
    } else if let Some(n) = digits(name) {
        n.checked_sub(1)
    } else {
        all.iter()
            .position(|field| field.name == name && !name.is_empty())
    };
    found
        .filter(|&i| i < all.len())
        .ok_or_else(|| undefined(name))
}

/// The columns that a list names. Unless it is an order, it can have ranges, a dash for the
/// columns without a name, and 0 alone for every column.
fn list(text: &str, all: &[Field], order: bool) -> io::Result<Vec<usize>> {
    let count = all.len();
    if text == "0" && !order {
        return Ok((0..count).collect());
    }
    let mut columns = Vec::new();
    for name in text.split(',').filter(|s| !s.is_empty()) {
        let range = name.split_once('-').and_then(|(from, to)| {
            let number = |s: &str| {
                s.bytes()
                    .all(|b| b.is_ascii_digit())
                    .then(|| s.parse().ok())?
            };
            Some((number(from)?, number(to)?))
        });
        let found: Vec<usize> = match range.filter(|_| !order) {
            _ if name == "-" && !order => (0..count).filter(|&i| all[i].name.is_empty()).collect(),
            Some((from, to)) => (usize::saturating_sub(from, 1)..count.min(to)).collect(),
            // The original passes over a number from the back that is too large.
            None if name.starts_with('-') && !order => find(name, all).into_iter().collect(),
            None => vec![find(name, all)?],
        };
        for i in found {
            if !columns.contains(&i) {
                columns.push(i)
            }
        }
    }
    Ok(columns)
}

/// The lines of a file, with each byte that is not text as \xHH. In the C locale only ASCII
/// is text.
fn read(input: impl BufRead, keep: bool, lines: &mut Vec<String>) -> io::Result<()> {
    use std::fmt::Write as _;
    let ascii = bu_table::ascii_only();
    for raw in input.split(b'\n') {
        let raw =
            raw.map_err(|e| io::Error::other(format!("read failed: {}", bu_diag::file_error(&e))))?;
        let mut line = String::with_capacity(raw.len());
        let escape = |line: &mut String, bytes: &[u8]| {
            for byte in bytes {
                write!(line, "\\x{byte:02x}").unwrap();
            }
        };
        for chunk in raw.utf8_chunks() {
            if ascii && !chunk.valid().is_ascii() {
                for c in chunk.valid().chars() {
                    if c.is_ascii() {
                        line.push(c);
                    } else {
                        escape(&mut line, c.encode_utf8(&mut [0; 4]).as_bytes());
                    }
                }
            } else {
                line.push_str(chunk.valid());
            }
            escape(&mut line, chunk.invalid());
        }
        if !line.trim().is_empty() {
            lines.push(line)
        } else if keep {
            lines.push(String::new())
        }
    }
    Ok(())
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("column");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }

    let stdout = io::stdout();
    let size = bu_sys::terminal::window_size(stdout.as_fd()).ok();
    // 0 is no limit.
    let mut width = std::env::var_os("COLUMNS")
        .and_then(|s| s.to_str()?.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .or(size.map(|size| size.ws_col.into()).filter(|&n| n > 0))
        .unwrap_or(80);
    let (mut table, mut across, mut json, mut headings, mut keep) =
        (false, false, false, true, false);
    let (mut fill, mut repeat) = (false, false);
    let (mut sep, mut glue, mut name) = (None, b"  ".as_slice(), "table");
    // The columns of -N and of -C.
    let (mut named, mut described) = (None, Vec::new());
    let mut needs_table = false;
    // The lists by the names of their options.
    let mut lists: Vec<(&str, &str)> = Vec::new();
    let (mut step, mut limit) = (None, usize::MAX);
    for o in parsed.options {
        let s = o.value.and_then(|v| v.to_str()).unwrap_or("");
        match o.name {
            "table" => table = true,
            "fillrows" => across = true,
            "json" => json = true,
            "table-noheadings" => headings = false,
            "table-empty-lines" | "keep-empty-lines" => keep = true,
            "table-header-repeat" => repeat = true,
            "table-maxout" => fill = true,
            "input-separator" | "separator" => {
                let text = |s: &&str| s.is_ascii() || !bu_table::ascii_only();
                let Some(chars) = o.value.unwrap().to_str().filter(text) else {
                    return diag.error("failed to parse input separator: Invalid or incomplete multibyte or wide character",1);
                };
                sep = Some(chars);
            }
            "output-separator" => glue = o.value.unwrap().as_encoded_bytes(),
            "table-columns" => {
                needs_table = true;
                let given = s.split(',').filter(|s| !s.is_empty());
                let named_field = |name: &str| Field {
                    name: name.into(),
                    ..Field::default()
                };
                named = Some(given.map(named_field).collect::<Vec<_>>());
            }
            "table-column" => {
                needs_table = true;
                described.push(field(s));
            }
            "table-name" => (needs_table, name) = (true, s),
            "output-width" if s == "unlimited" => width = 0,
            "output-width" | "use-spaces" | "table-columns-limit" => {
                let what = match o.name {
                    "output-width" => "columns",
                    "use-spaces" => "spaces",
                    _ => "columns limit",
                };
                let n = match number(s) {
                    Ok(n) => n,
                    Err(reason) => {
                        return diag.error(format!("invalid {what} argument: '{s}'{reason}"), 1)
                    }
                };
                if n == 0 && o.name == "table-columns-limit" {
                    return diag.error("columns limit must be greater than zero", 1);
                }
                match o.name {
                    "output-width" => width = n,
                    "use-spaces" => step = Some(n),
                    _ => limit = n,
                }
            }
            list => {
                lists.retain(|(name, _)| *name != list);
                needs_table |= list.starts_with("table-");
                lists.push((list, s));
            }
        }
    }
    let get = |option| {
        lists
            .iter()
            .find(|(name, _)| *name == option)
            .map(|(_, value)| *value)
    };
    let tree = get("tree");
    let fills = across.then_some("--fillrows");
    for (_, form) in [(json, "--json"), (table, "--table")]
        .into_iter()
        .filter(|form| form.0)
    {
        if let Some(fills) = fills {
            return diag.error(format!("mutually exclusive arguments: {form} {fills}"), 1);
        }
    }
    table |= json || tree.is_some();
    if named.is_some() && !described.is_empty() {
        let options = "mutually exclusive arguments: --table-column --table-columns";
        return diag.error(options, 1);
    }
    if tree.is_some() && (get("tree-id").is_none() || get("tree-parent").is_none()) {
        let reason = "options --tree-id and --tree-parent are required for tree formatting";
        return diag.error(reason, 1);
    }
    if !table && needs_table {
        return diag.error("option --table required for all --table-*", 1);
    }
    let titled = named.is_some() || !described.is_empty();
    if json && !titled {
        return diag.error(
            "option --table-columns or --table-column required for --json",
            1,
        );
    }
    let mut all = named.unwrap_or(described);
    let mut lines = Vec::new();
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        if parsed.operands.is_empty() {
            read(io::stdin().lock(), keep, &mut lines)?;
        }
        for file in parsed.operands {
            match File::open(file) {
                Ok(f) => read(BufReader::new(f), keep, &mut lines)?,
                Err(e) => {
                    let mut stderr = bu_sys::messages().lock();
                    stderr.write_all(b"column: ")?;
                    stderr.write_all(file.as_encoded_bytes())?;
                    writeln!(stderr, ": {}", bu_diag::file_error(&e))?;
                    failed = true;
                }
            }
        }
        if lines.is_empty() {
            return Ok(());
        }
        if !table {
            return grid::grid(out, &lines, width, across, step);
        }
        let rows = lines.iter().map(|line| fields(line, sep, limit));
        let rows: Vec<Vec<&str>> = rows.collect();
        if json {
            if let Some(i) = rows.iter().position(|row| row.len() > all.len()) {
                return Err(io::Error::other(format!(
                    "line {}: for JSON the name of the column {} is required",
                    i + 2,
                    all.len() + 1
                )));
            }
        }
        let count = rows.iter().map(Vec::len).max().unwrap_or(0);
        all.resize(count.max(all.len()), Field::default());
        if all.is_empty() {
            // Every line is empty.
            failed = true;
            return Ok(());
        }
        let column = |option| get(option).map(|name| find(name, &all)).transpose();
        let tree = match (column("tree")?, column("tree-id")?, column("tree-parent")?) {
            (Some(at), Some(id), Some(parent)) => Some(table::tree(&rows, at, id, parent)),
            _ => None,
        };
        let named = |option, order| list(get(option).unwrap_or(""), &all, order);
        let mut shown = named("table-order", true)?;
        let mark = [
            named("table-right", false)?,
            named("table-hide", false)?,
            named("table-truncate", false)?,
            named("table-wrap", false)?,
            named("table-noextreme", false)?,
        ];
        for (i, field) in all.iter_mut().enumerate() {
            let [right, hidden, cut, wrap, spill] = mark.each_ref().map(|list| list.contains(&i));
            field.right |= right;
            field.hidden |= hidden;
            field.cut |= cut;
            field.wrap |= wrap;
            field.spill |= spill;
        }
        for i in 0..all.len() {
            if !shown.contains(&i) {
                shown.push(i)
            }
        }
        shown.retain(|&i| !all[i].hidden);
        let spills = all.iter().any(|field| field.spill);
        let last = all.iter_mut().rfind(|field| !field.hidden);
        if let Some(last) = last.filter(|_| !spills) {
            last.spill = true;
        }
        let rows_shown = size.map_or(0, |size| size.ws_row.into());
        let repeat = repeat && rows_shown > 0 && io::stdout().is_terminal();
        let table = Table {
            fields: all,
            rows,
            shown,
            glue,
            headings: headings && titled,
            room: (width > 0).then_some(width),
            fill: fill && width > 0,
            page: repeat.then_some(rows_shown),
            tree,
        };
        if json {
            table.json(out, name)
        } else {
            table.print(out)
        }
    });
    diag.finish(result, u8::from(failed))
}
