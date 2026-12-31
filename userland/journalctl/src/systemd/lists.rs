//! What journalctl lists other than messages: starts of the system, runs of a unit, fields, and
//! what the files say of themselves.
use super::{fail, filter, Do, Error, Options};
use crate::{safe, Lines};
use bu_sdjournal::{
    file::{Header, COMPATIBLE, INCOMPATIBLE, SEALED},
    hex, verify as check, Form, Id, Journal,
};
use std::io::{self, IsTerminal};

/// A start of the system or a run of a unit, and when its first and last messages came.
pub type Span = (Id, u64, u64);

/// JSON of rows whose values are written already.
fn json(o: &Options, rows: &[Vec<(&str, String)>]) -> String {
    let pretty = o.form == Form::JsonPretty;
    let rows = rows.iter().map(|row| {
        let fields = row.iter().map(|(name, value)| match pretty {
            true => format!("\t\t\"{name}\" : {value}"),
            false => format!("\"{name}\":{value}"),
        });
        let fields: Vec<_> = fields.collect();
        match pretty {
            true => format!("\t{{\n{}\n\t}}", fields.join(",\n")),
            false => format!("{{{}}}", fields.join(",")),
        }
    });
    let rows: Vec<_> = rows.collect();
    match pretty && !rows.is_empty() {
        true => format!("[\n{}\n]", rows.join(",\n")),
        false => format!("[{}]", rows.join(",")),
    }
}

/// A table with a heading, whose columns are as wide as they have to be. The first one is of
/// numbers if `right`.
fn table(o: &Options, heading: &[&str], rows: &[Vec<String>], right: bool) -> io::Result<()> {
    let mut all: Vec<Vec<String>> = Vec::new();
    if !o.quiet {
        all.push(heading.iter().map(|&name| name.to_owned()).collect());
    }
    all.extend(rows.iter().cloned());
    let wide: Vec<_> = (0..heading.len())
        .map(|column| {
            all.iter()
                .map(|row| bu_table::width(row[column].as_bytes()))
                .max()
        })
        .map(|wide| wide.unwrap_or(0))
        .collect();
    let colors = bu_page::colors() && !o.quiet;
    o.page(|out| {
        for (index, row) in all.iter().enumerate() {
            let mut line = String::new();
            for (column, cell) in row.iter().enumerate() {
                let space = " ".repeat(wide[column] - bu_table::width(cell.as_bytes()));
                let gap = if column > 0 { " " } else { "" };
                line += gap;
                line += &match right && column == 0 {
                    true => space + cell,
                    false => cell.clone() + &space,
                };
            }
            match index == 0 && colors {
                true => writeln!(out, "\x1b[4m{line}\x1b[0m")?,
                false => writeln!(out, "{}", line.trim_end())?,
            }
        }
        Ok(())
    })
}

/// The numbers count from the last one, or from the first one with `-n +N`.
fn spans(o: &Options, all: Vec<Span>, id: [&str; 2]) -> Result<(), Error> {
    let count = all.len();
    let first = matches!(o.lines, Some(Lines::First(_)));
    let mut rows: Vec<(i64, Span)> = all
        .into_iter()
        .enumerate()
        .map(|(at, span)| (at as i64 + 1 - if first { 0 } else { count as i64 }, span))
        .collect();
    match o.lines {
        Some(Lines::Last(most)) => drop(rows.drain(..count.saturating_sub(most))),
        Some(Lines::First(most)) => rows.truncate(most),
        _ => {}
    }
    if o.reverse {
        rows.reverse();
    }
    if o.json() {
        let rows = rows.iter().map(|(index, (id_, first, last))| {
            vec![
                ("index", index.to_string()),
                (id[1], format!("\"{}\"", hex(id_))),
                ("first_entry", first.to_string()),
                ("last_entry", last.to_string()),
            ]
        });
        let text = json(o, &rows.collect::<Vec<_>>());
        o.page(|out| writeln!(out, "{text}"))?;
        return Ok(());
    }
    let zone = crate::zone(o.utc);
    let stamp = |at: u64| bu_service::stamp(at / 1000, &zone);
    let rows: Vec<_> = rows
        .iter()
        .map(|(index, (id, first, last))| {
            vec![index.to_string(), hex(id), stamp(*first), stamp(*last)]
        })
        .collect();
    table(o, &["IDX", id[0], "FIRST ENTRY", "LAST ENTRY"], &rows, true)?;
    Ok(())
}

pub fn boots(o: &Options, journal: &mut Journal) -> Result<u8, Error> {
    let boots = filter::boots(journal);
    if boots.is_empty() || matches!(o.lines, Some(Lines::Last(0) | Lines::First(0))) {
        fail::<()>("No boot found.")?;
    }
    spans(o, boots, ["BOOT ID", "boot_id"])?;
    Ok(0)
}

pub fn runs(o: &Options, journal: &mut Journal) -> Result<u8, Error> {
    let runs = filter::runs(o, journal, "--list-invocations")?;
    spans(o, runs, ["INVOCATION ID", "invocation_id"])?;
    Ok(0)
}

pub fn namespaces(o: &Options) -> Result<u8, Error> {
    let names = o.places().namespaces();
    if o.json() {
        let quoted = |name: &String| bu_json::Json::from(name.as_str()).to_string();
        let rows: Vec<_> = names
            .iter()
            .map(|name| vec![("namespace", quoted(name))])
            .collect();
        o.page(|out| writeln!(out, "{}", json(o, &rows)))?;
        return Ok(0);
    }
    if names.is_empty() {
        if !o.quiet {
            bu_sys::eprintln!("No namespaces found.");
        }
        return Ok(0);
    }
    let rows: Vec<_> = names.iter().map(|name| vec![safe(name)]).collect();
    table(o, &["NAMESPACE"], &rows, false)?;
    Ok(0)
}

pub fn fields(o: &Options, journal: &mut Journal) -> Result<u8, Error> {
    let names = journal.names();
    o.page(|out| {
        names
            .iter()
            .try_for_each(|name| writeln!(out, "{}", String::from_utf8_lossy(name)))
    })?;
    Ok(0)
}

pub fn values(o: &Options, journal: &mut Journal) -> Result<u8, Error> {
    let good = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
    if o.field.is_empty() || !o.field.bytes().all(good) {
        fail::<()>("Failed to query unique data objects: Invalid argument")?;
    }
    let values = journal.values(o.field.as_bytes());
    let most = match o.lines {
        Some(Lines::Last(most) | Lines::First(most)) => most,
        _ => usize::MAX,
    };
    let terminal = io::stdout().is_terminal();
    o.page(|out| {
        for value in values.iter().take(most) {
            out.write_all(&bu_journal::visible(value, terminal))?;
            out.write_all(b"\n")?;
        }
        Ok(())
    })?;
    Ok(0)
}

pub fn usage(journal: &mut Journal) -> u8 {
    let size = bu_table::size(journal.files().map(|file| file.usage()).sum());
    bu_sys::println!("Archived and active journals take up {size} in the file system.");
    0
}

pub fn verify(journal: &mut Journal) -> u8 {
    let mut status = 0;
    for file in journal.files() {
        let path = super::shown(&file.path);
        match check(file) {
            Ok(None) if file.header.compatible & SEALED != 0 => {
                bu_sys::eprintln!(
                    "Journal file {path} is whole, but it is sealed, and seals are not checked here."
                );
                bu_sys::eprintln!("FAIL: {path} (Required key not available)");
                status = 1;
            }
            Ok(None) => bu_sys::eprintln!("PASS: {path}"),
            Ok(Some((at, text))) => {
                let all = file.header.size.saturating_add(file.header.arena).max(1);
                let part = at.min(all) as f64 / all as f64 * 100.;
                bu_sys::eprintln!("{at:x}: {text}");
                bu_sys::eprintln!(
                    "File corruption detected at {path}:{at} (of {all} bytes, {part:.0}%)."
                );
                bu_sys::eprintln!("FAIL: {path} (Bad message)");
                status = 1;
            }
            Err(e) => {
                bu_sys::eprintln!("FAIL: {path} ({})", super::reason(&e));
                status = 1;
            }
        }
    }
    status
}

fn flags(set: u32, names: &[(u32, &str)]) -> String {
    let found = names.iter().filter(|(flag, _)| set & flag != 0);
    let mut found: Vec<_> = found.map(|(_, name)| *name).collect();
    if names.iter().fold(set, |rest, (flag, _)| rest & !flag) != 0 {
        found.push("???");
    }
    found.join(" ")
}

/// How much of a hash table is used, in percent.
fn fill(objects: u64, size: u64) -> f64 {
    objects as f64 / (size / 16).max(1) as f64 * 100.
}

/// Whether journald would begin another file: the format says that a table that is three
/// quarters full is one reason, and long chains in it are another.
fn full(header: &Header) -> bool {
    let table = |objects: Option<u64>, size| objects.is_some_and(|n| fill(n, size) > 75.);
    let deep = |depth: Option<u64>| depth.is_some_and(|depth| depth > 100);
    table(header.data, header.data_table_size)
        || table(header.fields, header.field_table_size)
        || deep(header.data_depth)
        || deep(header.field_depth)
}

pub fn header(o: &Options, journal: &mut Journal) -> Result<u8, Error> {
    let zone = crate::zone(o.utc);
    let time = |at: u64| match at {
        0 => " ---  (0)".into(),
        at => format!("{} ({at:x})", bu_service::stamp(at / 1000, &zone)),
    };
    let mut parts = Vec::new();
    for file in journal.files() {
        let header = &file.header;
        let state = match header.state {
            0 => "OFFLINE",
            1 => "ONLINE",
            2 => "ARCHIVED",
            _ => "UNKNOWN",
        };
        let mut lines = vec![
            ("File path", super::shown(&file.path)),
            ("File ID", hex(&header.file)),
            ("Machine ID", hex(&header.machine)),
            ("Boot ID", hex(&header.tail_boot)),
            ("Sequential number ID", hex(&header.sequence)),
            ("State", state.into()),
            ("Compatible flags", flags(header.compatible, &COMPATIBLE)),
            (
                "Incompatible flags",
                flags(header.incompatible, &INCOMPATIBLE),
            ),
            ("Header size", header.size.to_string()),
            ("Arena size", header.arena.to_string()),
            (
                "Data hash table size",
                (header.data_table_size / 16).to_string(),
            ),
            (
                "Field hash table size",
                (header.field_table_size / 16).to_string(),
            ),
            (
                "Rotate suggested",
                if full(header) { "yes" } else { "no" }.into(),
            ),
            (
                "Head sequential number",
                format!("{0} ({0:x})", header.head_number),
            ),
            (
                "Tail sequential number",
                format!("{0} ({0:x})", header.tail_number),
            ),
            ("Head realtime timestamp", time(header.head_real)),
            ("Tail realtime timestamp", time(header.tail_real)),
            (
                "Tail monotonic timestamp",
                format!(
                    "{} ({:x})",
                    bu_service::length(header.tail_mono, 1000),
                    header.tail_mono
                ),
            ),
            ("Objects", header.objects.to_string()),
            ("Entry objects", header.entries.to_string()),
        ];
        if let Some(count) = header.data {
            lines.push(("Data objects", count.to_string()));
            let fill = fill(count, header.data_table_size);
            lines.push(("Data hash table fill", format!("{fill:.1}%")));
        }
        if let Some(count) = header.fields {
            lines.push(("Field objects", count.to_string()));
            let fill = fill(count, header.field_table_size);
            lines.push(("Field hash table fill", format!("{fill:.1}%")));
        }
        for (name, count) in [
            ("Tag objects", header.tags),
            ("Entry array objects", header.arrays),
            ("Deepest field hash chain", header.field_depth),
            ("Deepest data hash chain", header.data_depth),
        ] {
            lines.extend(count.map(|count| (name, count.to_string())));
        }
        let size = bu_table::size(file.usage());
        lines.push(("Disk usage", size));
        let lines = lines
            .iter()
            .map(|(name, value)| format!("{name}: {value}\n"));
        parts.push(lines.collect::<String>());
    }
    debug_assert!(o.what == Do::Header);
    o.page(|out| out.write_all(parts.join("\n").as_bytes()))?;
    Ok(0)
}
