//! The formats of sadf(1): fields for a database or for awk(1), JSON, and XML.
use super::*;
use activity::{Row, Table};
use history::Record;
use sar::whole;

/// A value as it stands in every format.
fn number(column: &str, value: f64, dec: usize) -> String {
    match column {
        "idvendor" | "idprod" => format!("{:x}", value as u32),
        "%cap" => format!("{value:.0}"),
        _ if whole(column) => format!("{value:.0}"),
        _ => format!("{value:.dec$}"),
    }
}
/// A battery's state, which sar shows as an arrow.
fn state(arrow: &[u8]) -> &'static [u8] {
    match std::str::from_utf8(arrow) {
        Ok("↑") => b"Full",
        Ok("↗") => b"Charging",
        Ok("→") => b"NotCharging",
        Ok("↘") => b"Discharging",
        _ => b"Unknown",
    }
}
/// What stands before and after the values of a row, with the headings.
type Texts<'a> = Vec<(&'static str, &'a [u8])>;
fn texts<'a>(table: &Table, row: &'a Row) -> [Texts<'a>; 2] {
    let item = table.activity.item;
    match table.activity.kind {
        "fan" | "temperature" | "voltage" => {
            [vec![(item, &row.label), ("DEVICE", &row.tail)], vec![]]
        }
        "battery" => [vec![(item, &row.label)], vec![("status", state(&row.tail))]],
        "usb-devices" => {
            let (maker, product) = row.usb_names();
            [
                vec![(item, &row.label)],
                vec![("manufact", maker), ("product", product)],
            ]
        }
        "fchost" | "filesystems" => [vec![(table.tail, &row.tail)], vec![]],
        _ if item.is_empty() => [vec![], vec![]],
        _ => [vec![(item, &row.label)], vec![]],
    }
}
/// The line that names the fields of -d. With -h it names those of several reports.
pub(super) fn heading(w: &mut impl Write, tables: &[&Table], together: bool) -> Result<()> {
    write!(w, "# hostname;interval;timestamp")?;
    for table in tables {
        let row = Row::default();
        let [before, after] = texts(table, &row);
        for (name, _) in &before {
            write!(w, ";{name}")?;
        }
        match table.activity.kind {
            "intr" => write!(w, ";CPU*")?,
            _ => write!(w, ";{}", table.columns.replace(' ', ";"))?,
        }
        for (name, _) in after {
            write!(w, ";{name}")?;
        }
        if together && !before.is_empty() {
            write!(w, "[...]")?;
        }
    }
    writeln!(w)
}
/// Whole seconds, with half a second as one more, as the original rounds them.
pub(super) fn seconds(dt: f64) -> String {
    format!("{}", dt.round())
}
/// A row's fields after `start`, which has the host, the interval, and the time.
pub(super) fn database(
    w: &mut impl Write,
    start: &[u8],
    table: &Table,
    row: &Row,
    dec: usize,
) -> Result<()> {
    w.write_all(start)?;
    let [before, after] = texts(table, row);
    for (name, text) in before {
        let all = name == "CPU" && text == b"all";
        let text = if all { b"-1" } else { text };
        w.write_all(&[b";", &clean(text)[..]].concat())?;
    }
    for (column, &value) in table.columns.split_whitespace().zip(&row.values) {
        write!(w, ";")?;
        // What the system does not count has an empty field.
        if !value.is_nan() {
            write!(w, "{}", number(column, value, dec))?;
        }
    }
    for (_, text) in after {
        w.write_all(&[b";", &clean(text)[..]].concat())?;
    }
    Ok(())
}
/// A line for each of a row's values.
pub(super) fn pattern(
    w: &mut impl Write,
    start: &[u8],
    table: &Table,
    row: &Row,
    dec: usize,
) -> Result<()> {
    let [before, after] = texts(table, row);
    let name = before.first().map_or(&b"-"[..], |(_, text)| *text);
    let prefix = match table.activity.item {
        "CPU" if name != b"all" => "cpu",
        "TTY" => "ttyS",
        "FAN" => "fan",
        "TEMP" => "temp",
        "IN" => "in",
        "BAT" => "BAT",
        "BUS" => "bus",
        _ => "",
    };
    let start = [start, prefix.as_bytes(), &clean(name), b"\t"].concat();
    let mut line = |column: &str, text: &[u8]| {
        w.write_all(&[&start, column.as_bytes(), b"\t", text, b"\n"].concat())
    };
    for (column, text) in before.iter().skip(1) {
        line(column, &clean(text))?;
    }
    for (column, &value) in table.columns.split_whitespace().zip(&row.values) {
        if !value.is_nan() {
            let column = match column.strip_prefix("CPU") {
                Some(cpu) => format!("cpu{cpu}"),
                None => column.into(),
            };
            line(&column, number(&column, value, dec).as_bytes())?;
        }
    }
    for (column, text) in after {
        line(column, &clean(text))?;
    }
    Ok(())
}

/// A line of JSON or XML, or what stands between two.
struct Block {
    open: Vec<u8>,
    parts: Vec<Block>,
    close: Option<String>,
}
impl Block {
    fn line(text: impl Into<Vec<u8>>) -> Self {
        Self {
            open: text.into(),
            parts: Vec::new(),
            close: None,
        }
    }
    fn around(open: impl Into<Vec<u8>>, parts: Vec<Self>, close: impl Into<String>) -> Self {
        Self {
            open: open.into(),
            parts,
            close: Some(close.into()),
        }
    }
    /// Writes it without the end of its last line.
    fn write(&self, w: &mut impl Write, depth: usize, json: bool) -> Result<()> {
        let tabs = "\t".repeat(depth);
        write!(w, "{tabs}")?;
        w.write_all(&self.open)?;
        if let Some(close) = &self.close {
            writeln!(w)?;
            for (i, part) in self.parts.iter().enumerate() {
                part.write(w, depth + 1, json)?;
                let more = json && i + 1 < self.parts.len();
                writeln!(w, "{}", if more { "," } else { "" })?;
            }
            write!(w, "{tabs}{close}")?;
        }
        Ok(())
    }
}
/// The parts of a text that holds these fields.
struct Fields {
    json: bool,
    out: Vec<u8>,
}
impl Fields {
    fn new(json: bool) -> Self {
        Self {
            json,
            out: Vec::new(),
        }
    }
    fn raw(&mut self, name: &str, value: &[u8]) {
        if self.json {
            let comma = if self.out.is_empty() { "" } else { ", " };
            self.out.extend(format!("{comma}\"{name}\": ").bytes());
            self.out.extend(value);
        } else {
            self.out.extend(format!(" {name}=\"").bytes());
            self.out.extend(value);
            self.out.push(b'"');
        }
    }
    fn text(&mut self, name: &str, value: &[u8]) {
        let value = match self.json {
            true => [b"\"", &quoted(value)[..], b"\""].concat(),
            false => marked(value),
        };
        self.raw(name, &value);
    }
}
/// A text in XML, which cannot hold these characters as they are.
pub(super) fn marked(text: &[u8]) -> Vec<u8> {
    let mut out = String::new();
    for c in String::from_utf8_lossy(text).chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            // XML 1.0 has no other control characters below the space.
            '\t' | '\n' | '\r' | '\x7f'..='\u{9f}' => out += &format!("&#{};", c as u32),
            '\0'..='\x1f' => out.push('?'),
            _ => out.push(c),
        }
    }
    out.into_bytes()
}
/// The name of a column in JSON and XML.
fn field(kind: &str, column: &str, json: bool) -> String {
    if kind.starts_with("psi-") {
        let (scope, rest) = column.trim_start_matches('%').split_at(1);
        let scope = if scope == "s" { "some" } else { "full" };
        let span = rest.rsplit_once('-').map_or("", |(_, span)| span);
        return format!("{scope}_avg{span}");
    }
    let name = column.trim_end_matches("/s");
    match (kind, name) {
        ("CPU", _) => return name.trim_start_matches('%').into(),
        ("filesystems", _) if json => return name.into(),
        ("cpu-frequency", _) => return "frequency".into(),
        ("cpu-weighted-frequency", _) => return "weighted-frequency".into(),
        ("battery", "%cap") => return "percent-capacity".into(),
        ("battery", _) => return "variation".into(),
        ("temperature" | "voltage", _) => return name.replace('%', "percent-"),
        (_, "kbinact") => return "inactive".into(),
        _ => (),
    }
    match name.strip_prefix('%') {
        Some(name) => format!("{name}-percent"),
        None => name.trim_start_matches("kb").into(),
    }
}
/// The names around a report's items: the list's in JSON, the block's and its attribute
/// in XML, the item's in XML, and those of the item's own name in both. The name is a
/// number where the last is set.
struct Shape {
    list: &'static str,
    unit: &'static str,
    element: &'static str,
    id: [&'static str; 2],
    number: bool,
}
fn shape(table: &Table) -> Option<Shape> {
    let second = " per=\"second\"";
    let (list, unit, element, id, number) = match table.activity.kind {
        "CPU" => ("cpu-load", "", "cpu", ["cpu", "number"], false),
        "serial" => ("serial", second, "tty", ["line", "line"], true),
        "DEV" => ("disk", second, "disk-device", ["disk-device", "dev"], false),
        "IFACE" => ("net-dev", "", "net-dev", ["iface", "iface"], false),
        "net-edev" => ("net-edev", "", "net-edev", ["iface", "iface"], false),
        "fchost" => ("fchosts", "", "fchost", ["fchost", "name"], false),
        "softnet" => ("softnet", "", "softnet", ["cpu", "cpu"], false),
        "cpu-frequency" => (
            "cpu-frequency",
            " unit=\"MHz\"",
            "cpufreq",
            ["number"; 2],
            false,
        ),
        "fan" => ("fan-speed", " unit=\"rpm\"", "fan", ["number"; 2], true),
        "temperature" => (
            "temperature",
            " unit=\"degree Celsius\"",
            "temp",
            ["number"; 2],
            true,
        ),
        "voltage" => ("voltage-input", " unit=\"V\"", "in", ["number"; 2], true),
        "cpu-weighted-frequency" => (
            "cpu-weighted-frequency",
            " unit=\"MHz\"",
            "cpuwfreq",
            ["number"; 2],
            false,
        ),
        "battery" => ("battery", " unit=\"minute\"", "bat", ["number"; 2], true),
        "usb-devices" => ("usb-devices", "", "usb", ["bus_number"; 2], true),
        "filesystems" if table.tail == "MOUNTPOINT" => (
            "filesystems",
            "",
            "filesystem",
            ["mountpoint", "mountp"],
            false,
        ),
        "filesystems" => (
            "filesystems",
            "",
            "filesystem",
            ["filesystem", "fsname"],
            false,
        ),
        _ => return None,
    };
    Some(Shape {
        list,
        unit,
        element,
        id,
        number,
    })
}
/// The values of a row by their names.
fn values(table: &Table, row: &Row, json: bool, dec: usize) -> Vec<(String, String)> {
    let kind = table.activity.kind;
    let mut list = Vec::new();
    for (column, &value) in table.columns.split_whitespace().zip(&row.values) {
        if value.is_nan() {
            continue;
        }
        let digits = if kind == "fan" { 0 } else { dec };
        let text = number(column, value, digits);
        // Older names that count in sectors stand next to some.
        let older = match column {
            "rkB/s" if kind == "DEV" => {
                let sectors = |n: usize| format!("{:.dec$}", row.values[n] * 2.);
                let names = ["rd_sec", "wr_sec", "dc_sec"];
                list.extend(
                    names
                        .iter()
                        .enumerate()
                        .map(|(i, name)| (name.to_string(), sectors(i + 1))),
                );
                None
            }
            "areq-sz" => Some(("avgrq-sz", format!("{:.dec$}", value * 2.))),
            "aqu-sz" => Some(("avgqu-sz", text.clone())),
            _ => None,
        };
        list.extend(older.map(|(name, value)| (name.to_string(), value)));
        list.push((field(kind, column, json), text));
    }
    list
}
/// The fields of a row, with its name and what follows the values.
fn row_fields(table: &Table, shape: Option<&Shape>, row: &Row, json: bool, dec: usize) -> Vec<u8> {
    let mut fields = Fields::new(json);
    let [before, after] = texts(table, row);
    if let (Some(shape), Some((_, name))) = (shape, before.first()) {
        let id = shape.id[usize::from(!json)];
        // A name that JSON has as a number.
        let plain = parse::<u64>(name).is_ok_and(|n| n.to_string().as_bytes() == *name);
        match shape.number && json && plain {
            true => fields.raw(id, name),
            false => fields.text(id, name),
        }
    }
    for (name, value) in values(table, row, json, dec) {
        match name.as_str() {
            "idvendor" | "idprod" => fields.text(&name, value.as_bytes()),
            _ => fields.raw(&name, value.as_bytes()),
        }
    }
    for (_, device) in before.iter().skip(1) {
        fields.text("device", device);
    }
    for (name, text) in after {
        fields.text(name, text);
    }
    fields.out
}
fn object(name: &str, fields: &[u8]) -> Block {
    Block::line([format!("\"{name}\": {{").as_bytes(), fields, b"}"].concat())
}
fn element(name: &str, fields: &[u8]) -> Block {
    Block::line([format!("<{name}").as_bytes(), fields, b"/>"].concat())
}
/// The transfers, which JSON and XML sort by what they did.
fn transfers(table: &Table, row: &Row, json: bool, dec: usize) -> Block {
    let list = values(table, row, json, dec);
    let find = |name: &str| {
        list.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    // The system may not count them.
    let total = find("tps");
    let mut parts = Vec::new();
    for (group, names) in [
        ("io-reads", ["rtps", "bread"]),
        ("io-writes", ["wtps", "bwrtn"]),
        ("io-discard", ["dtps", "bdscd"]),
    ] {
        let mut fields = Fields::new(json);
        for name in names {
            if let Some(value) = find(name) {
                fields.raw(name, value.as_bytes());
            }
        }
        if !fields.out.is_empty() {
            parts.push(if json {
                object(group, &fields.out)
            } else {
                element(group, &fields.out)
            });
        }
    }
    if json {
        let total = total.map(|total| format!("\"tps\": {total}").into_bytes());
        let parts = parts.into_iter().map(|part| part.open);
        let list: Vec<_> = total.into_iter().chain(parts).collect();
        return object("io", &list.join(&b", "[..]));
    }
    if let Some(total) = total {
        parts.insert(0, Block::line(format!("<tps>{total}</tps>")));
    }
    Block::around("<io per=\"second\">", parts, "</io>")
}
/// The interrupts, where XML has an element for each count.
fn interrupts(table: &Table, json: bool, dec: usize) -> Block {
    let mut parts = Vec::new();
    for row in &table.rows {
        let list = values(table, row, json, dec);
        if json {
            let mut fields = Fields::new(json);
            fields.text("intr", &row.label);
            for (name, value) in list {
                fields.raw(&name, value.as_bytes());
            }
            parts.push(Block::line([b"{", &fields.out[..], b"}"].concat()));
            continue;
        }
        for (name, value) in list {
            let mut fields = Fields::new(json);
            fields.text("intr", &row.label);
            fields.raw("cpu", name.trim_start_matches("CPU").as_bytes());
            fields.raw("value", value.as_bytes());
            parts.push(element("irq", &fields.out));
        }
    }
    if json {
        return Block::around("\"interrupts\": [", parts, "]");
    }
    let all = Block::around("<int-global per=\"second\">", parts, "</int-global>");
    Block::around("<interrupts>", vec![all], "</interrupts>")
}
/// A report's block. In XML the items of a group stand in it as they are.
fn report(table: &Table, json: bool, dec: usize) -> Vec<Block> {
    let kind = table.activity.kind;
    if kind == "intr" {
        return vec![interrupts(table, json, dec)];
    }
    if let Some(shape) = shape(table) {
        let fields = |row| row_fields(table, Some(&shape), row, json, dec);
        let list = shape.list;
        let rows = table.rows.iter();
        return if json {
            let rows = rows.map(|row| Block::line([b"{", &fields(row)[..], b"}"].concat()));
            vec![Block::around(format!("\"{list}\": ["), rows.collect(), "]")]
        } else {
            let rows: Vec<_> = rows
                .map(|row| element(shape.element, &fields(row)))
                .collect();
            if group(kind) == Some("network") {
                return rows;
            }
            vec![Block::around(
                format!("<{list}{}>", shape.unit),
                rows,
                format!("</{list}>"),
            )]
        };
    }
    let name = if kind == "tasks" {
        "process-and-context-switch"
    } else {
        kind
    };
    let unit = match kind {
        "tasks" | "swap-pages" | "paging" if !json => " per=\"second\"",
        _ => "",
    };
    let one = |row| match (kind, json) {
        ("io", _) => transfers(table, row, json, dec),
        (_, true) => object(name, &row_fields(table, None, row, json, dec)),
        ("hugepages", _) => Block::around(
            "<hugepages unit=\"kB\">",
            amounts(table, row, dec),
            "</hugepages>",
        ),
        _ => element(
            &format!("{name}{unit}"),
            &row_fields(table, None, row, json, dec),
        ),
    };
    table.rows.iter().map(one).collect()
}
/// An element for each amount of memory.
fn amounts(table: &Table, row: &Row, dec: usize) -> Vec<Block> {
    let list = values(table, row, false, dec).into_iter();
    list.map(|(name, value)| Block::line(format!("<{name}>{value}</{name}>")))
        .collect()
}
/// The block that holds several reports.
fn group(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "memory" | "swap" => "memory",
        "IFACE" | "fchost" | "softnet" => "network",
        "cpu-frequency"
        | "fan"
        | "temperature"
        | "voltage"
        | "cpu-weighted-frequency"
        | "battery"
        | "usb-devices" => "power-management",
        _ if kind.starts_with("net-") => "network",
        _ if kind.starts_with("psi-") => "psi",
        _ => return None,
    })
}
/// The reports of a reading.
fn reports(tables: &[Table], json: bool, dec: usize) -> Vec<Block> {
    let mut blocks = Vec::new();
    for tables in tables.chunk_by(|a, b| {
        let [a, b] = [a, b].map(|table| group(table.activity.kind));
        a.is_some() && a == b
    }) {
        let Some(name) = group(tables[0].activity.kind) else {
            blocks.extend(report(&tables[0], json, dec));
            continue;
        };
        if name == "memory" {
            let rows = tables
                .iter()
                .flat_map(|table| table.rows.iter().map(move |row| (table, row)));
            if json {
                let fields: Vec<_> = rows
                    .map(|(table, row)| row_fields(table, None, row, json, dec))
                    .collect();
                blocks.push(object(name, &fields.join(&b", "[..])));
            } else {
                let parts = rows
                    .flat_map(|(table, row)| amounts(table, row, dec))
                    .collect();
                blocks.push(Block::around("<memory unit=\"kB\">", parts, "</memory>"));
            }
            continue;
        }
        let parts = tables
            .iter()
            .flat_map(|table| report(table, json, dec))
            .collect();
        blocks.push(match (json, name) {
            (true, _) => Block::around(format!("\"{name}\": {{"), parts, "}"),
            (_, "power-management") => {
                Block::around(format!("<{name}>"), parts, format!("</{name}>"))
            }
            _ => Block::around(
                format!("<{name} per=\"second\">"),
                parts,
                format!("</{name}>"),
            ),
        });
    }
    blocks
}

/// The names of the times of a mark or of a reading.
pub(super) struct Moment {
    pub date: String,
    pub clock: String,
    pub zone: String,
}
impl Moment {
    fn fields(&self, json: bool) -> Fields {
        let mut fields = Fields::new(json);
        for (name, value) in [
            ("date", &self.date),
            ("time", &self.clock),
            ("tz", &self.zone),
        ] {
            fields.text(name, value.as_bytes());
        }
        fields
    }
}
/// A document of JSON or XML, which a run writes as it reads the records.
pub(super) struct Document {
    json: bool,
    dec: usize,
    begun: bool,
    /// Whether a reading waits for the end of its line.
    open: bool,
    restarts: Vec<Block>,
    comments: Vec<Block>,
}
impl Document {
    pub fn new(json: bool, dec: usize) -> Self {
        Self {
            json,
            dec,
            begun: false,
            open: false,
            restarts: Vec::new(),
            comments: Vec::new(),
        }
    }
    /// What the first record says of the file, once.
    pub fn start(
        &mut self,
        w: &mut impl Write,
        r: &Record,
        cpus: Option<usize>,
        statistics: bool,
    ) -> Result<()> {
        if self.begun {
            return Ok(());
        }
        self.begun = true;
        let [os, host, release, machine] = r.system().map_or_else(live_system, Ok)?;
        let local = r.time.saturating_add_signed(r.offset().unwrap_or(0));
        let mut about: Vec<(&str, Vec<u8>, bool)> = vec![
            ("sysname", os, true),
            ("release", release, true),
            ("machine", machine, true),
        ];
        if let Some(cpus) = cpus {
            about.push(("number-of-cpus", cpus.to_string().into(), false));
        }
        about.extend([
            ("file-date", at(local, "%Y-%m-%d")?.into(), true),
            ("file-utc-time", at(r.time, "%T")?.into(), true),
            (
                "timezone",
                r.zone().unwrap_or_else(|| "UTC".into()).into(),
                true,
            ),
        ]);
        if self.json {
            write!(w, "{{\"sysstat\": {{\n\t\"hosts\": [\n\t\t{{\n")?;
            about.insert(0, ("nodename", host, true));
            let lines = about.iter().map(|(name, value, text)| {
                let mut fields = Fields::new(true);
                if *text {
                    fields.text(name, value);
                } else {
                    fields.raw(name, value);
                }
                [b"\t\t\t", &fields.out[..]].concat()
            });
            w.write_all(&lines.collect::<Vec<_>>().join(&b",\n"[..]))?;
            writeln!(
                w,
                "{}",
                if statistics {
                    ",\n\t\t\t\"statistics\": ["
                } else {
                    ""
                }
            )
        } else {
            write!(
                w,
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<sysstat\nxmlns=\"https://sysstat.github.io\"\n\
                 xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\"\n\
                 xsi:schemaLocation=\"https://sysstat.github.io https://sysstat.github.io/sysstat.xsd\">\n\
                 \t<sysdata-version>3.16</sysdata-version>\n\t<host nodename=\""
            )?;
            w.write_all(&marked(&host))?;
            writeln!(w, "\">")?;
            for (name, value, _) in about {
                write!(w, "\t\t<{name}>")?;
                w.write_all(&marked(&value))?;
                writeln!(w, "</{name}>")?;
            }
            if statistics {
                writeln!(w, "\t\t<statistics>")?;
            }
            Ok(())
        }
    }
    pub fn reading(
        &mut self,
        w: &mut impl Write,
        time: &Moment,
        dt: f64,
        tables: &[Table],
    ) -> Result<()> {
        let json = self.json;
        let mut fields = time.fields(json);
        fields.raw("interval", seconds(dt).as_bytes());
        let mut parts = reports(tables, json, self.dec);
        if json {
            parts.insert(0, object("timestamp", &fields.out));
            if self.open {
                writeln!(w, ",")?;
            }
            Block::around("{", parts, "}").write(w, 4, json)?;
        } else {
            let open = [b"<timestamp", &fields.out[..], b">"].concat();
            Block::around(open, parts, "</timestamp>").write(w, 3, json)?;
            writeln!(w)?;
        }
        self.open = json;
        w.flush()
    }
    pub fn restart(&mut self, time: &Moment, cpus: Option<usize>) {
        let mut fields = time.fields(self.json);
        if let Some(cpus) = cpus {
            fields.raw("cpu_count", cpus.to_string().as_bytes());
        }
        self.restarts.push(self.mark("boot", &fields.out));
    }
    pub fn comment(&mut self, time: &Moment, text: &[u8]) {
        let mut fields = time.fields(self.json);
        fields.text("com", text);
        self.comments.push(self.mark("comment", &fields.out));
    }
    fn mark(&self, name: &str, fields: &[u8]) -> Block {
        if self.json {
            Block::around("{", vec![object(name, fields)], "}")
        } else {
            element(name, fields)
        }
    }
    /// The marks and the end. `comments` says that -C asked for them.
    pub fn finish(&mut self, w: &mut impl Write, statistics: bool, comments: bool) -> Result<()> {
        if self.json {
            if statistics {
                write!(w, "{}\t\t\t]", if self.open { "\n" } else { "" })?;
                let lists = [
                    ("restarts", &mut self.restarts),
                    ("comments", &mut self.comments),
                ];
                for (name, list) in lists.into_iter().take(1 + usize::from(comments)) {
                    writeln!(w, ",")?;
                    Block::around(format!("\"{name}\": ["), std::mem::take(list), "]")
                        .write(w, 3, true)?;
                }
                writeln!(w)?;
            }
            return write!(w, "\t\t}}\n\t]\n}}}}\n");
        }
        if statistics {
            writeln!(w, "\t\t</statistics>")?;
            let lists = [
                ("restarts", &mut self.restarts),
                ("comments", &mut self.comments),
            ];
            for (name, list) in lists.into_iter().take(1 + usize::from(comments)) {
                Block::around(
                    format!("<{name}>"),
                    std::mem::take(list),
                    format!("</{name}>"),
                )
                .write(w, 2, false)?;
                writeln!(w)?;
            }
        }
        write!(w, "\t</host>\n</sysstat>\n")
    }
}
/// A time in UTC.
pub(super) fn at(time: u64, form: &str) -> Result<String> {
    let time = time.try_into().map_err(|_| invalid())?;
    bu_time::Timestamp::new(time, 0)
        .and_then(|time| bu_time::Zone::utc().format(time, form))
        .map_err(|_| invalid())
}
