//! The table of a disk, for a user, for a program, and as JSON.
use crate::{
    disk::{Disk, Label},
    kind,
    place::Free,
    room::shown,
    unit::{Shape, Unit},
};
use bu_part::{Part, Scheme};
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    Table,
    /// Fields with colons between them.
    Machine,
    Json,
}

/// The file systems of the partitions, by their first sector.
pub type Systems = Vec<(usize, Option<&'static str>)>;

struct Row {
    /// Nothing for free sectors.
    number: Option<usize>,
    span: Free,
    /// Primary, extended, or logical.
    part: &'static str,
    system: Option<&'static str>,
    name: String,
    flags: Vec<&'static str>,
    /// The type in the table, and the UUID of the partition.
    kind: String,
    uuid: String,
}

fn free_row(span: Free) -> Row {
    Row {
        number: None,
        span,
        part: "free",
        system: None,
        name: String::new(),
        flags: Vec::new(),
        kind: String::new(),
        uuid: String::new(),
    }
}


fn rows(disk: &Disk, label: &Label, systems: &Systems, free: bool) -> Vec<Row> {
    let table = match label {
        Label::Table(table) => table,
        Label::Unknown => return Vec::new(),
        Label::Loop(system) => {
            let whole = free_row([0, disk.shape.sectors - 1]);
            return vec![Row { number: Some(1), part: "primary", system: *system, ..whole }];
        }
    };
    let row = |(i, p): (usize, &bu_part::Partition)| Row {
        number: Some(i),
        span: [p.start as u64, p.last() as u64],
        part: match table.part(i - 1) {
            Part::Logical => "logical",
            Part::Extended => "extended",
            Part::Primary => "primary",
        },
        system: systems.iter().find(|(at, _)| *at == p.start && table.part(i - 1) != Part::Extended).and_then(|s| s.1),
        name: p.name.clone(),
        flags: kind::flags_of(table, i - 1),
        kind: match table.scheme {
            Scheme::Gpt => p.kind.to_ascii_lowercase(),
            Scheme::Dos => format!("0x{:0>2}", p.kind),
            _ => String::new(),
        },
        uuid: p.uuid.to_string(),
    };
    let mut rows: Vec<_> = table.parts().filter(|(i, _)| !kind::is_whole(table, i - 1)).map(row).collect();
    // The one that holds the logical partitions of an atari table is not counted.
    let outer = table.xgm().map(|p| [p.start as u64, p.last() as u64]);
    rows.extend(outer.map(|span| Row { number: Some(0), part: "extended", ..free_row(span) }));
    if free {
        let all = [false, true].into_iter().flat_map(|logical| shown(&disk.shape, table, logical));
        rows.extend(all.map(free_row));
    }
    // An extended partition stands before what is in it.
    rows.sort_by_key(|row| (row.span[0], std::cmp::Reverse(row.span[1])));
    rows
}

/// A text that a disk or a device brings along, without what could move the cursor.
pub fn plain(text: &str) -> String {
    String::from_utf8_lossy(&bu_table::escape(text.as_bytes(), b"")).into_owned()
}

fn label_name(label: &Label) -> &'static str {
    match label {
        Label::Unknown => "unknown",
        Label::Loop(_) => "loop",
        Label::Table(table) => table.scheme.parted_name(),
    }
}

fn disk_flags(disk: &Disk, label: &Label) -> &'static str {
    match label {
        Label::Table(table) if table.is_gpt() && table.pmbr_boot => "pmbr_boot",
        Label::Table(table) if table.is_dos() && disk.cylinders => "cylinder_alignment",
        _ => "",
    }
}

/// The cylinders, heads, and sectors of a disk, and the size of a cylinder.
fn geometry(shape: &Shape, between: &str) -> String {
    let each = shape.show(shape.cylinder(), Unit::Compact);
    format!("{},{},{}{between}{each}", shape.cylinders(), shape.heads, shape.track)
}

pub fn table(
    disk: &Disk,
    label: &Label,
    systems: &Systems,
    unit: Unit,
    form: Form,
    free: bool,
    out: &mut impl Write,
) -> io::Result<()> {
    let rows = rows(disk, label, systems, free);
    match form {
        Form::Table => for_user(disk, label, unit, &rows, out),
        Form::Machine => for_program(disk, label, unit, &rows, out),
        Form::Json => as_json(disk, label, unit, &rows, out),
    }
}

fn for_user(
    disk: &Disk,
    label: &Label,
    unit: Unit,
    rows: &[Row],
    out: &mut impl Write,
) -> io::Result<()> {
    let shape = &disk.shape;
    writeln!(out, "Model: {} ({})", plain(&disk.model), disk.transport)?;
    writeln!(out, "Disk {}: {}", disk.name(), shape.show_size(unit))?;
    writeln!(out, "Sector size (logical/physical): {}B/{}B", shape.sector, disk.physical)?;
    if unit.is_old() {
        let text = geometry(shape, ".  Each cylinder is ");
        writeln!(out, "BIOS cylinder,head,sector geometry: {text}.")?;
    }
    writeln!(out, "Partition Table: {}", label_name(label))?;
    writeln!(out, "Disk Flags: {}", disk_flags(disk, label))?;
    let (types, names) = match label {
        Label::Unknown => return Ok(()),
        Label::Loop(_) => (false, false),
        Label::Table(table) => {
            let scheme = table.scheme;
            (kind::has_parts(scheme), kind::has_names(scheme) || scheme == Scheme::Sgi)
        }
    };
    let sizes = unit != Unit::Chs;
    let mut lines = vec![vec!["Number".to_owned(), "Start".into(), "End".into()]];
    lines[0].extend(sizes.then(|| "Size".into()));
    lines[0].extend(types.then(|| "Type".into()));
    lines[0].push("File system".into());
    lines[0].extend(names.then(|| "Name".into()));
    lines[0].push("Flags".into());
    for row in rows {
        let [start, end] = row.span;
        let mut line = vec![
            row.number.map_or(String::new(), |n| format!("{n:>2}")),
            shape.show(start, unit),
            shape.show_end(end, unit),
        ];
        line.extend(sizes.then(|| shape.show(end + 1 - start, unit)));
        let free = row.number.is_none();
        line.extend(types.then(|| if free { String::new() } else { row.part.into() }));
        line.push(if free { "Free Space" } else { row.system.unwrap_or("") }.into());
        line.extend(names.then(|| plain(&row.name)));
        line.push(row.flags.join(", "));
        lines.push(line);
    }
    let count = lines[0].len();
    let width = |i: usize| lines.iter().map(|line| bu_table::width(line[i].as_bytes())).max().unwrap_or(0);
    let widths: Vec<_> = (0..count).map(width).collect();
    writeln!(out)?;
    for line in &lines {
        let mut text = String::new();
        for (cell, width) in line.iter().zip(&widths) {
            text.push_str(cell);
            text.extend(std::iter::repeat_n(' ', width - bu_table::width(cell.as_bytes()) + 2));
        }
        writeln!(out, "{}", text.trim_end())?;
    }
    writeln!(out)
}

/// A field, in which neither a colon nor a backslash stands for itself.
fn field(text: &str) -> String {
    let escape = |c| [matches!(c, ':' | '\\').then_some('\\'), Some(c)];
    plain(text).chars().flat_map(escape).flatten().collect()
}

fn for_program(
    disk: &Disk,
    label: &Label,
    unit: Unit,
    rows: &[Row],
    out: &mut impl Write,
) -> io::Result<()> {
    let shape = &disk.shape;
    let kind = match unit {
        Unit::Chs => "CHS",
        Unit::Cylinder => "CYL",
        _ => "BYT",
    };
    writeln!(out, "{kind};")?;
    writeln!(
        out,
        "{}:{}:{}:{}:{}:{}:{}:{};",
        field(&disk.path.to_string_lossy()),
        shape.show_size(unit),
        disk.transport,
        shape.sector,
        disk.physical,
        label_name(label),
        field(&disk.model),
        disk_flags(disk, label)
    )?;
    if unit.is_old() {
        let each = shape.show(shape.cylinder(), Unit::Compact);
        writeln!(out, "{}:{}:{}:{each};", shape.cylinders(), shape.heads, shape.track)?;
    }
    for row in rows {
        let [start, end] = row.span;
        write!(out, "{}:{}:{}", row.number.unwrap_or(1), shape.show(start, unit), shape.show_end(end, unit))?;
        if unit != Unit::Chs {
            write!(out, ":{}", shape.show(end + 1 - start, unit))?;
        }
        match row.number {
            None => writeln!(out, ":free;")?,
            Some(_) => writeln!(
                out,
                ":{}:{}:{};",
                row.system.unwrap_or(""),
                field(&row.name),
                row.flags.join(", ")
            )?,
        }
    }
    Ok(())
}

/// A text as JSON writes it.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn as_json(
    disk: &Disk,
    label: &Label,
    unit: Unit,
    rows: &[Row],
    out: &mut impl Write,
) -> io::Result<()> {
    let shape = &disk.shape;
    let flags = |deep: usize, flags: &[&str]| {
        let own: Vec<_> = flags.iter().map(|flag| quoted(flag)).collect();
        format!("[\n{:deep$}    {}\n{:deep$}]", "", own.join(", "), "")
    };
    let mut fields = vec![
        ("path", quoted(&disk.path.to_string_lossy())),
        ("size", quoted(&shape.show_size(unit))),
        ("model", quoted(&disk.model)),
        ("transport", quoted(disk.transport)),
        ("logical-sector-size", shape.sector.to_string()),
        ("physical-sector-size", disk.physical.to_string()),
        ("label", quoted(label_name(label))),
    ];
    let limit = match label {
        Label::Unknown => None,
        Label::Loop(_) => Some(1),
        Label::Table(table) if table.is_gpt() => {
            fields.push(("uuid", quoted(&table.id.to_ascii_lowercase())));
            Some(table.slots.len())
        }
        Label::Table(table) => Some(match table.scheme {
            Scheme::Dos => 4,
            Scheme::Sgi => 16,
            Scheme::Atari if table.xgm().is_none() => 12,
            _ => table.slots.len(),
        }),
    };
    fields.extend(limit.map(|limit| ("max-partitions", limit.to_string())));
    if unit.is_old() {
        fields.push(("geometry", quoted(&geometry(shape, " "))));
    }
    let set = disk_flags(disk, label);
    if !set.is_empty() {
        fields.push(("flags", flags(6, &[set])));
    }
    if limit.is_some() {
        let gpt = matches!(label, Label::Table(table) if table.is_gpt());
        let one = |row: &Row| {
            let [start, end] = row.span;
            let mut fields = vec![
                ("number", row.number.unwrap_or(0).to_string()),
                ("start", quoted(&shape.show(start, unit))),
                ("end", quoted(&shape.show_end(end, unit))),
            ];
            if unit != Unit::Chs {
                fields.push(("size", quoted(&shape.show(end + 1 - start, unit))));
            }
            fields.push(("type", quoted(row.part)));
            if !row.kind.is_empty() {
                fields.push((if gpt { "type-uuid" } else { "type-id" }, quoted(&row.kind)));
            }
            if gpt && row.number.is_some() {
                fields.push(("uuid", quoted(&row.uuid)));
            }
            if !row.name.is_empty() {
                fields.push(("name", quoted(&row.name)));
            }
            fields.extend(row.system.map(|system| ("filesystem", quoted(system))));
            if !row.flags.is_empty() {
                fields.push(("flags", flags(12, &row.flags)));
            }
            let lines: Vec<_> = fields.iter().map(|(name, value)| format!("{:12}\"{name}\": {value}", "")).collect();
            format!("{{\n{}\n{:9}}}", lines.join(",\n"), "")
        };
        let all: Vec<_> = rows.iter().map(one).collect();
        let list = match all.is_empty() {
            true => "[\n\n      ]".to_owned(),
            false => format!("[\n{:9}{}\n      ]", "", all.join(",")),
        };
        fields.push(("partitions", list));
    }
    let lines: Vec<_> = fields.iter().map(|(name, value)| format!("      \"{name}\": {value}")).collect();
    writeln!(out, "{{\n   \"disk\": {{\n{}\n   }}\n}}", lines.join(",\n"))
}
