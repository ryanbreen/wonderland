#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    io::{self, Write},
    process::ExitCode,
};
const HELP: &str = r#"Usage: column [OPTION]... [FILE]...
Arrange input down columns or build a table.
  -c, --output-width=N  Set grid width    -x, --fillrows  Fill across
  -S, --use-spaces=N  Put at least N spaces between grid cells
  -t, --table  Align fields    -s, --separator=CHARS  Split at each character
  -o, --output-separator=TEXT  Separate fields in output
  -N, --table-columns=LIST  Name fields    -d, --table-noheadings  Hide titles
  -J, --json  Emit a JSON table    -n, --table-name=NAME  Set its key
  -R, --table-right=LIST  Align right    -H, --table-hide=LIST  Omit columns
  -O, --table-order=LIST  Put these columns first
  -l, --table-columns-limit=N  Keep the remaining text in field N
  -L, --keep-empty-lines  Retain empty rows    -h  Help    -V  Release
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("table", Some('t'), Arg::Flag),
    Spec::new("input-separator", Some('s'), Arg::Required),
    Spec::new("separator", None, Arg::Required),
    Spec::new("output-separator", Some('o'), Arg::Required),
    Spec::new("table-columns", Some('N'), Arg::Required),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("table-name", Some('n'), Arg::Required),
    Spec::new("table-right", Some('R'), Arg::Required),
    Spec::new("output-width", Some('c'), Arg::Required),
    Spec::new("fillrows", Some('x'), Arg::Flag),
    Spec::new("table-noheadings", Some('d'), Arg::Flag),
    Spec::new("keep-empty-lines", Some('L'), Arg::Flag),
    Spec::new("table-empty-lines", Some('e'), Arg::Flag),
    Spec::new("table-hide", Some('H'), Arg::Required),
    Spec::new("table-order", Some('O'), Arg::Required),
    Spec::new("table-columns-limit", Some('l'), Arg::Required),
    Spec::new("use-spaces", Some('S'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

use bu_case::json::Json;
use std::io::BufRead;
/// What separates the fields of a table without -s.
const BLANKS: [char; 2] = [' ', '\t'];
fn cells(s: &str) -> usize {
    s.chars()
        .map(|c| bu_locale::wcwidth(c).max(0) as usize)
        .sum()
}
fn grid(
    out: &mut impl Write,
    lines: &[String],
    width: usize,
    across: bool,
    step: Option<usize>,
) -> io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let max = lines.iter().map(|s| cells(s)).max().unwrap_or(0);
    // Tab stops need their gap after the last cell of a row too.
    let (stride, room) = match step {
        Some(gap) => (max.saturating_add(gap), width.saturating_add(gap)),
        None => ((max / 8 + 1) * 8, width),
    };
    let cols = (room / stride.max(1)).clamp(1, lines.len());
    let rows = lines.len().div_ceil(cols);
    for row in 0..rows {
        for col in 0..cols {
            let index = if across {
                row * cols + col
            } else {
                col * rows + row
            };
            let Some(s) = lines.get(index) else { break };
            write!(out, "{s}")?;
            if col + 1 < cols && index + (if across { 1 } else { rows }) < lines.len() {
                let pad = stride - cells(s);
                if step.is_some() {
                    bu_io::pad(out, b' ', pad)?
                } else {
                    for _ in 0..pad.div_ceil(8) {
                        write!(out, "\t")?
                    }
                }
            }
        }
        writeln!(out)?
    }
    Ok(())
}
/// A count, or what follows the message that refuses it.
fn number(s: &str) -> Result<usize, &'static str> {
    let text = s.trim_ascii_start();
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("");
    }
    text.parse().map_err(|_| ": Numerical result out of range")
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("column");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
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
    let mut files = parsed.operands;
    if files.is_empty() {
        files.push(std::ffi::OsStr::new("-"))
    }

    let mut width = std::env::var_os("COLUMNS")
        .and_then(|s| s.to_str()?.parse::<usize>().ok())
        .or_else(|| {
            use std::os::fd::AsFd;
            bu_sys::terminal_columns(io::stdout().as_fd())
                .filter(|n| *n > 0)
                .map(usize::from)
        })
        .unwrap_or(80);
    let (mut table, mut across, mut json, mut headings, mut keep) =
        (false, false, false, true, false);
    let (mut sep, mut glue, mut name) = (None, b"  ".as_slice(), "table");
    let mut names = Vec::new();
    let (mut titled, mut needs_table) = (false, false);
    let (mut right, mut hidden, mut order) = ("", "", "");
    let (mut step, mut limit) = (None, usize::MAX);
    for o in parsed.options {
        let s = o.value.and_then(|v| v.to_str()).unwrap_or("");
        needs_table |= matches!(o.name, "table-columns" | "table-name");
        match o.name {
            "table" => table = true,
            "fillrows" => across = true,
            "json" => json = true,
            "table-noheadings" => headings = false,
            "table-empty-lines" => (),
            "keep-empty-lines" => keep = true,
            "input-separator" | "separator" => {
                let Some(chars) = o.value.unwrap().to_str() else {
                    return diag.error("failed to parse input separator: Invalid or incomplete multibyte or wide character",1);
                };
                sep = Some(chars);
            }
            "output-separator" => glue = o.value.unwrap().as_encoded_bytes(),
            "table-columns" => {
                titled = true;
                let given = s.split(',').filter(|s| !s.is_empty());
                names = given.map(str::to_owned).collect();
            }
            "table-name" => name = s,
            "table-right" => right = s,
            "table-hide" => hidden = s,
            "table-order" => order = s,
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
            _ => {}
        }
    }
    let shaped = needs_table || !right.is_empty() || !hidden.is_empty() || !order.is_empty();
    if !table && !json && shaped {
        return diag.error("option --table required for all --table-*", 1);
    }
    if json && !titled {
        return diag.error(
            "option --table-columns or --table-column required for --json",
            1,
        );
    }
    let mut lines = Vec::new();
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for file in files {
            let input = match bu_io::input(file) {
                Ok(f) => f,
                Err(e) => {
                    let mut stderr = io::stderr().lock();
                    stderr.write_all(b"column: ")?;
                    stderr.write_all(file.as_encoded_bytes())?;
                    writeln!(stderr, ": {}", bu_diag::file_error(&e))?;
                    failed = true;
                    continue;
                }
            };
            for raw in input.split(b'\n') {
                use std::fmt::Write as _;
                let raw = raw.map_err(|e| {
                    io::Error::other(format!("read failed: {}", bu_diag::file_error(&e)))
                })?;
                let mut line = String::with_capacity(raw.len());
                for chunk in raw.utf8_chunks() {
                    line.push_str(chunk.valid());
                    for byte in chunk.invalid() {
                        write!(line, "\\x{byte:02x}").unwrap();
                    }
                }
                if !line.trim().is_empty() {
                    lines.push(line)
                } else if keep {
                    lines.push(String::new())
                }
            }
        }

        if lines.is_empty() {
            return Ok(());
        }
        if !table && !json {
            return grid(out, &lines, width, across, step);
        }
        let rows: Vec<Vec<&str>> = lines
            .iter()
            .map(|line| {
                if let Some(chars) = sep {
                    line.splitn(limit, |c| chars.contains(c)).collect()
                } else {
                    let mut rest = line.trim_start_matches(BLANKS);
                    let mut cols = Vec::new();
                    while !rest.is_empty() && cols.len() + 1 < limit {
                        let Some((value, tail)) = rest.split_once(BLANKS) else {
                            break;
                        };
                        cols.push(value);
                        rest = tail.trim_start_matches(BLANKS)
                    }
                    if !rest.is_empty() {
                        cols.push(rest)
                    }
                    cols
                }
            })
            .collect();
        if json {
            if let Some(i) = rows.iter().position(|row| row.len() > names.len()) {
                return Err(io::Error::other(format!(
                    "line {}: for JSON the name of the column {} is required",
                    i + 2,
                    names.len() + 1
                )));
            }
        }
        let count = rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(names.len());
        names.resize(count, String::new());
        // An order takes no ranges, and no dash for the columns without a name.
        let resolve = |s: &str, order: bool| -> io::Result<Vec<usize>> {
            let mut cols = Vec::new();
            for field in s.split(',').filter(|s| !s.is_empty()) {
                let undefined = || io::Error::other(format!("undefined column name '{field}'"));
                // A number counts from 1, or from the last column when negative.
                let number = |s: &str| {
                    s.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
                    s.parse::<usize>().ok()
                };
                let range = field
                    .split_once('-')
                    .and_then(|(from, to)| Some((number(from)?, number(to)?)));
                let found = if field == "-" && !order {
                    (0..count).filter(|&i| names[i].is_empty()).collect()
                } else if let Some(back) = field.strip_prefix('-').and_then(number) {
                    count
                        .checked_sub(back)
                        .into_iter()
                        .filter(|&i| i < count)
                        .collect()
                } else if let Some((from, to)) = range.filter(|_| !order) {
                    (from.saturating_sub(1)..to.min(count)).collect()
                } else {
                    let i = match number(field) {
                        Some(n) => n.checked_sub(1).filter(|&i| i < count),
                        None => names.iter().position(|s| s == field),
                    };
                    vec![i.ok_or_else(undefined)?]
                };
                for i in found {
                    if !cols.contains(&i) {
                        cols.push(i)
                    }
                }
            }
            Ok(cols)
        };
        // A list that is 0 alone stands for every column.
        let every = |s: &str| {
            if s == "0" {
                Ok((0..count).collect())
            } else {
                resolve(s, false)
            }
        };
        let align = every(right)?;
        let hide = every(hidden)?;
        let mut cols = resolve(order, true)?;
        for i in 0..count {
            if !cols.contains(&i) {
                cols.push(i)
            }
        }
        cols.retain(|i| !hide.contains(i));
        if json {
            writeln!(out, "{{\n   {}: [", Json::from(name))?;
            for (ri, row) in rows.iter().enumerate() {
                if ri > 0 {
                    write!(out, ",")?
                } else {
                    write!(out, "      ")?
                }
                writeln!(out, "{{")?;
                for (j, &i) in cols.iter().enumerate() {
                    let key = Json::String(names[i].to_lowercase());
                    let value = row
                        .get(i)
                        .filter(|s| !s.is_empty())
                        .map_or(Json::Null, |s| Json::from(*s));
                    writeln!(
                        out,
                        "         {key}: {value}{}",
                        if j + 1 == cols.len() { "" } else { "," }
                    )?
                }
                write!(out, "      }}")?
            }
            return writeln!(out, "\n   ]\n}}");
        }
        let titles: Vec<_> = names.iter().map(String::as_str).collect();
        let mut widths = vec![0; count];
        let header = (headings && titled).then_some(&titles);
        for row in header.into_iter().chain(&rows) {
            for (i, value) in row.iter().enumerate() {
                widths[i] = widths[i].max(cells(value))
            }
        }
        for row in header.into_iter().chain(&rows) {
            let visible = cols.len();
            for (j, &i) in cols[..visible].iter().enumerate() {
                if j != 0 {
                    out.write_all(glue)?
                }
                let s = row.get(i).copied().unwrap_or("");
                let pad = widths[i] - cells(s);
                if j + 1 == visible && s.is_empty() {
                    break;
                }
                if align.contains(&i) {
                    bu_io::pad(out, b' ', pad)?;
                    write!(out, "{s}")?
                } else if j + 1 == visible {
                    write!(out, "{s}")?
                } else {
                    write!(out, "{s}")?;
                    bu_io::pad(out, b' ', pad)?
                }
            }
            writeln!(out)?
        }
        Ok(())
    });
    diag.finish(result, u8::from(failed))
}
