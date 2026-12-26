//! The tables util-linux's listing commands print: aligned columns, raw
//! words, NAME="value" pairs, and JSON, with an optional tree.
//!
//! The layout is util-linux 2.41.5's, observed as a black box through lsmem,
//! lsns, losetup, and lsblk.
#![forbid(unsafe_code)]
mod fit;
mod tree;
pub use fit::{fit, Need};
pub use tree::{Group, Place, Tree};

use bu_locale::{units, wcwidth};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    /// JSON shows it without quotes, and a table aligns it to the right.
    Number,
    /// JSON shows `true` for the cell `1` or `yes`, and `false` for any other.
    Flag,
    /// JSON shows a list of the cell's lines.
    Lines,
    /// The same for a cell whose lines are numbers, without quotes.
    Numbers,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Column {
    pub name: &'static str,
    pub kind: Kind,
    /// Align it to the right in a table.
    pub right: bool,
    /// The least width of its cells. A heading wider than every cell sets the
    /// width alone.
    pub least: usize,
    /// Where the table is wider than the terminal, cut its cells.
    pub cut: bool,
    /// Where the table is wider than the terminal, let its unusually long
    /// cells run over, and put the rest of their row on the next line.
    pub spill: bool,
}

impl Column {
    pub const fn text(name: &'static str) -> Self {
        Self { name, kind: Kind::Text, right: false, least: 0, cut: false, spill: false }
    }
    pub const fn number(name: &'static str, least: usize) -> Self {
        Self { kind: Kind::Number, right: true, least, ..Self::text(name) }
    }
    pub const fn flag(name: &'static str) -> Self {
        Self { kind: Kind::Flag, right: true, least: 1, ..Self::text(name) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Format {
    #[default]
    Table,
    Raw,
    Pairs,
    Json,
}

/// Whether the locale cannot show line-drawing characters.
pub fn ascii_only() -> bool {
    !["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|value| value.to_ascii_lowercase().contains("utf"))
}

/// A row's cells, one for each column. An empty cell has no value. A newline
/// starts another line of the same cell, unless the table is `flat`.
pub type Row = Vec<Vec<u8>>;

#[derive(Default)]
pub struct Table {
    /// The name of the list in JSON. Without one, JSON shows the rows alone.
    pub name: &'static str,
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    pub tree: Option<Tree>,
    /// The width of the terminal, for a table that has to fit it.
    pub width: Option<usize>,
    /// The headings stand above already, so the columns are as wide as they are.
    pub headed: bool,
    /// Name the columns so that a shell takes them for variables.
    pub shell: bool,
    /// The rows to show in color.
    pub marked: Vec<usize>,
    /// What the cell in a row and a column links to, which only a table shows.
    pub links: BTreeMap<(usize, usize), String>,
    /// A newline is part of the text, except in a list.
    pub flat: bool,
}

/// The columns a comma-separated list names. An error holds the message, or
/// None for an empty list, which the reference refuses in silence.
pub fn list<T>(text: &[u8], find: impl Fn(&[u8]) -> Option<T>) -> Result<Vec<T>, Option<String>> {
    if text.is_empty() {
        return Err(None);
    }
    let mut found = Vec::new();
    let mut start = 0;
    for word in text.split(|&b| b == b',') {
        if word.is_empty() && start < text.len() {
            return Err(None);
        }
        // The message names the rest of the list from the bad word on, and
        // where a comma ends the list from the word before it.
        found.push(find(word).ok_or_else(|| {
            let before = text[..start.saturating_sub(1)].iter().rposition(|&b| b == b',').map_or(0, |at| at + 1);
            let from = if word.is_empty() { before } else { start };
            Some(format!("unknown column: {}", String::from_utf8_lossy(&escape(&text[from..], b""))))
        })?);
        start += word.len() + 1;
    }
    Ok(found)
}

/// Whether each byte is a character that takes one cell, as in most tables.
fn plain(text: &[u8]) -> bool {
    text.iter().all(|b| matches!(b, b' '..=b'~'))
}

/// Replace what could move the cursor with `\xHH`, and the backslash of a text that looks
/// like that. The raw forms name their separators in `special`, and keep only ASCII.
pub fn escape(text: &[u8], special: &[u8]) -> Vec<u8> {
    if plain(text) && !text.iter().any(|b| *b == b'\\' || special.contains(b)) {
        return text.to_vec();
    }
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    for (c, bytes) in units(text) {
        at += bytes.len();
        if c == '\\' && text.get(at) == Some(&b'x') {
            out.extend(b"\\x5c");
            continue;
        }
        let malformed = c == char::REPLACEMENT_CHARACTER && bytes.len() == 1;
        let raw = !special.is_empty() && (!c.is_ascii() || special.contains(&bytes[0]));
        if malformed || c.is_control() || raw {
            out.extend(bytes.iter().flat_map(|b| format!("\\x{b:02x}").into_bytes()));
        } else {
            out.extend(bytes);
        }
    }
    out
}

/// A string for JSON (RFC 8259). A malformed byte becomes U+FFFD.
pub fn json_string(text: &[u8]) -> String {
    let mut out = String::from("\"");
    for c in String::from_utf8_lossy(text).chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            '\u{8}' => out += "\\b",
            '\t' => out += "\\t",
            '\n' => out += "\\n",
            '\u{c}' => out += "\\f",
            '\r' => out += "\\r",
            c if (c as u32) < 0x20 => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

/// The cells of the terminal that a text takes.
pub fn width(text: &[u8]) -> usize {
    if plain(text) {
        return text.len();
    }
    units(text).map(|(c, _)| wcwidth(c).max(0) as usize).sum()
}

/// A size in the largest unit that leaves a whole part, to the nearest tenth.
pub fn size(bytes: u64) -> String {
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 1024. {
        value /= 1024.;
        unit += 1;
    }
    format!("{}{}", (value * 10.).round() / 10., b"BKMGTPE"[unit] as char)
}

impl Table {
    /// The rows in the order to print, and the width of the lines that join
    /// groups. A tree too deep to draw, or one with a cycle, prints as a list.
    fn order(&self) -> (Vec<Place>, usize) {
        self.tree.as_ref().and_then(Tree::places).unwrap_or_else(|| {
            let place = |row| Place { row, first: String::new(), below: String::new() };
            ((0..self.rows.len()).map(place).collect(), 0)
        })
    }

    /// Whether a newline in a cell starts another line.
    fn splits(&self, kind: Kind) -> bool {
        !self.flat || matches!(kind, Kind::Lines | Kind::Numbers)
    }

    /// A cell of several lines as one, which the raw forms and JSON need.
    fn one_line(&self, kind: Kind, cell: &[u8]) -> Vec<u8> {
        let joined = !self.flat && !matches!(kind, Kind::Lines | Kind::Numbers);
        cell.iter().map(|&b| if b == b'\n' && joined { b',' } else { b }).collect()
    }

    fn branch<'a>(&self, column: usize, art: &'a str) -> &'a [u8] {
        match &self.tree {
            Some(tree) if tree.column == column => art.as_bytes(),
            _ => b"",
        }
    }

    fn title(&self, column: &Column) -> String {
        if self.shell {
            column.name.replace('%', "_PCT").replace([':', '-', '.'], "_")
        } else {
            column.name.into()
        }
    }

    pub fn print(&self, out: &mut dyn Write, format: Format, headings: bool) -> io::Result<()> {
        let names = || self.columns.iter().map(|column| self.title(column));
        let cells =
            |row: usize| self.columns.iter().zip(&self.rows[row]).map(|(column, cell)| self.one_line(column.kind, cell));
        match format {
            Format::Json => self.json(out),
            Format::Table => self.aligned(out, headings),
            Format::Raw => {
                if headings && !self.rows.is_empty() {
                    writeln!(out, "{}", names().collect::<Vec<_>>().join(" "))?;
                }
                for Place { row, first, .. } in self.order().0 {
                    let words = cells(row)
                        .enumerate()
                        .map(|(j, cell)| escape(&[self.branch(j, &first), &cell].concat(), b" \\"));
                    line(out, &words.collect::<Vec<_>>().join(&b' '))?;
                }
                Ok(())
            }
            Format::Pairs => {
                // A shell that evaluates the lines must take each value as
                // it is, and never run what somebody named a device.
                for Place { row, .. } in self.order().0 {
                    let words = names()
                        .zip(cells(row))
                        .map(|(name, cell)| [name.as_bytes(), b"=\"", &escape(&cell, b"\\\"$`"), b"\""].concat());
                    line(out, &words.collect::<Vec<_>>().join(&b' '))?;
                }
                Ok(())
            }
        }
    }

    fn aligned(&self, out: &mut dyn Write, headings: bool) -> io::Result<()> {
        let (order, indent) = self.order();
        if order.is_empty() {
            return Ok(());
        }
        // Each row is a list of cells, and each cell a list of lines.
        let rows: Vec<Vec<Vec<Vec<u8>>>> = order
            .iter()
            .map(|place| {
                let cells = self.rows[place.row].iter().enumerate().map(|(j, cell)| {
                    let art = |n| self.branch(j, if n == 0 { &place.first } else { &place.below });
                    let splits = self.splits(self.columns[j].kind);
                    let lines = cell.split(|&b| b == b'\n' && splits).enumerate();
                    lines.map(|(n, text)| [art(n), &escape(text, b"")].concat()).collect()
                });
                cells.collect()
            })
            .collect();
        let needs: Vec<Need> = self
            .columns
            .iter()
            .enumerate()
            .map(|(j, column)| {
                let cells = rows.iter().map(|cells| cells[j].iter().map(|text| width(text)).max().unwrap_or(0));
                Need::new(if headings || self.headed { self.title(column).len() } else { 0 }, &cells.collect::<Vec<_>>())
            })
            .collect();
        let mut widths: Vec<usize> = needs.iter().zip(&self.columns).map(|(need, column)| need.width(column)).collect();
        if let Some(room) = self.width {
            fit(&self.columns, &needs, &mut widths, room, 1, false);
        }
        if headings {
            let title = |(j, column)| [self.branch(j, &" ".repeat(indent)), self.title(column).as_bytes()].concat();
            let titles: Vec<_> = self.columns.iter().enumerate().map(|column| vec![title(column)]).collect();
            self.row(out, &widths, &titles, "", None)?;
        }
        for (place, cells) in order.iter().zip(&rows) {
            self.row(out, &widths, cells, &place.below, Some(place.row))?;
        }
        Ok(())
    }

    /// Print the lines of a row. A cell wider than its column is cut, or runs
    /// over: then what is to the right of it goes on the next line.
    fn row(
        &self,
        out: &mut dyn Write,
        widths: &[usize],
        cells: &[Vec<Vec<u8>>],
        below: &str,
        row: Option<usize>,
    ) -> io::Result<()> {
        let print = |out: &mut dyn Write, text: &[u8]| match row.is_some_and(|row| self.marked.contains(&row)) {
            true => line(out, &[b"\x1b[31m", text, b"\x1b[0m"].concat()),
            false => line(out, text),
        };
        // What stands for a cell on a line of its own: the lines of the tree,
        // which are never cut.
        let lines_of = |k: usize, wide: usize| {
            let mut art = self.branch(k, below).to_vec();
            if art.last().is_some_and(|&b| b != b' ') {
                art.push(b' ')
            }
            let pad = wide.saturating_sub(width(&art));
            art.extend(vec![b' '; pad]);
            art
        };
        for n in 0..cells.iter().map(Vec::len).max().unwrap_or(0) {
            let mut text = Vec::new();
            for (j, column) in self.columns.iter().enumerate() {
                let last = j + 1 == widths.len();
                let tree = self.tree.as_ref().is_some_and(|tree| tree.column == j);
                let mut cell = cells[j].get(n).map_or(if tree { below.as_bytes() } else { b"" }, Vec::as_slice);
                if column.cut && self.width.is_some() {
                    cell = start(cell, widths[j]);
                }
                let pad = vec![b' '; widths[j].saturating_sub(width(cell))];
                if j > 0 {
                    text.push(b' ');
                }
                // A column that shows the tree starts at its left edge.
                let right = column.right && !tree;
                if right && !(last && cell.is_empty()) {
                    text.extend(&pad);
                }
                match row.and_then(|row| self.links.get(&(row, j))).filter(|_| !cell.is_empty()) {
                    Some(link) => {
                        text.extend(format!("\x1b]8;;{link}\x1b\\").bytes().chain(cell.iter().copied()));
                        text.extend(b"\x1b]8;;\x1b\\");
                    }
                    None => text.extend(cell),
                }
                if last {
                    break;
                }
                if width(cell) > widths[j] {
                    if n < cells[j].len() {
                        print(out, &text)?;
                        text.clear();
                        for (k, &wide) in widths[..j].iter().enumerate() {
                            text.extend(lines_of(k, wide));
                            text.push(b' ');
                        }
                    } else {
                        text.truncate(text.len() - cell.len());
                    }
                    text.extend(lines_of(j, widths[j]));
                } else if !right {
                    text.extend(&pad);
                }
            }
            print(out, &text)?;
        }
        Ok(())
    }

    fn json(&self, out: &mut dyn Write) -> io::Result<()> {
        let (order, _) = self.order();
        // Only a tree that can be drawn nests, so the depth has a bound.
        let nests = order.iter().any(|place| !place.first.is_empty());
        let mut children = vec![Vec::new(); self.rows.len() + 1];
        for Place { row, .. } in order {
            let parent = self.tree.as_ref().filter(|_| nests).and_then(|tree| tree.parents[row]);
            children[parent.filter(|&p| p != row).unwrap_or(self.rows.len())].push(row);
        }
        if self.name.is_empty() {
            return self.objects(out, &children, self.rows.len(), 0);
        }
        writeln!(out, "{{\n   \"{}\": [", self.name)?;
        if self.rows.is_empty() {
            writeln!(out)?;
        }
        self.objects(out, &children, self.rows.len(), 6)?;
        out.write_all(b"   ]\n}\n")
    }

    fn objects(&self, out: &mut dyn Write, children: &[Vec<usize>], of: usize, indent: usize) -> io::Result<()> {
        for (n, &i) in children[of].iter().enumerate() {
            if n == 0 {
                write!(out, "{:indent$}", "")?;
            } else {
                out.write_all(b",")?;
            }
            out.write_all(b"{\n")?;
            let inner = indent + 3;
            for (j, (column, cell)) in self.columns.iter().zip(&self.rows[i]).enumerate() {
                let value = match column.kind {
                    Kind::Flag => (cell == b"1" || cell == b"yes").to_string(),
                    Kind::Lines | Kind::Numbers if cell.is_empty() => "[]".into(),
                    Kind::Lines | Kind::Numbers => {
                        let shown = |line| match column.kind {
                            Kind::Numbers => String::from_utf8_lossy(line).into_owned(),
                            _ => json_string(line),
                        };
                        let lines: Vec<_> = cell.split(|&b| b == b'\n').map(shown).collect();
                        format!("[\n{0:1$}{2}\n{0:inner$}]", "", inner + 4, lines.join(", "))
                    }
                    _ if cell.is_empty() => "null".into(),
                    Kind::Number => String::from_utf8_lossy(cell).into_owned(),
                    Kind::Text => json_string(&self.one_line(column.kind, cell)),
                };
                let comma = if j + 1 < self.columns.len() || !children[i].is_empty() { "," } else { "" };
                writeln!(out, "{:inner$}\"{}\": {value}{comma}", "", column.name.to_ascii_lowercase())?;
            }
            if !children[i].is_empty() {
                writeln!(out, "{:inner$}\"children\": [", "")?;
                self.objects(out, children, i, inner + 3)?;
                writeln!(out, "{:inner$}]", "")?;
            }
            write!(out, "{:indent$}}}", "")?;
            if n + 1 == children[of].len() {
                out.write_all(b"\n")?;
            }
        }
        Ok(())
    }
}

/// The part of a text that fits in `room` cells of the terminal.
fn start(text: &[u8], room: usize) -> &[u8] {
    let mut used = 0;
    let fits = units(text).take_while(|(c, _)| {
        used += wcwidth(*c).max(0) as usize;
        used <= room
    });
    &text[..fits.map(|(_, bytes)| bytes.len()).sum()]
}

fn line(out: &mut dyn Write, text: &[u8]) -> io::Result<()> {
    out.write_all(&[text, b"\n"].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[&[&str]]) -> Table {
        Table {
            name: "things",
            columns: vec![Column::number("ID", 4), Column::text("PATH"), Column::flag("RO"), Column::text("NAME")],
            rows: rows.iter().map(|row| row.iter().map(|cell| cell.as_bytes().to_vec()).collect()).collect(),
            ..Table::default()
        }
    }
    fn print(table: &Table, format: Format, headings: bool) -> String {
        let mut out = Vec::new();
        table.print(&mut out, format, headings).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_heading_wider_than_every_cell_sets_the_width_alone() {
        let short = table(&[&["7", "", "1", "a"]]);
        assert_eq!(print(&short, Format::Table, true), "ID PATH RO NAME\n 7       1 a\n");
        assert_eq!(print(&short, Format::Table, false), "   7  1 a\n");
        let long = table(&[&["77", "/run/a", "0", ""]]);
        assert_eq!(print(&long, Format::Table, true), "  ID PATH   RO NAME\n  77 /run/a  0 \n");
        assert_eq!(print(&table(&[]), Format::Table, true), "");
    }

    /// A terminal must never see a control byte from a path.
    #[test]
    fn unsafe_bytes_are_escaped_in_every_form() {
        let mut sample = table(&[&["1", "a b\x1b[31m\"\\$`é", "0", ""]]);
        sample.rows[0][3] = b"\xff".to_vec();
        assert_eq!(print(&sample, Format::Table, false), "   1 a b\\x1b[31m\"\\$`é 0 \\xff\n");
        assert_eq!(print(&sample, Format::Raw, false), "1 a\\x20b\\x1b[31m\"\\x5c$`\\xc3\\xa9 0 \\xff\n");
        assert_eq!(
            print(&sample, Format::Pairs, false),
            "ID=\"1\" PATH=\"a b\\x1b[31m\\x22\\x5c\\x24\\x60\\xc3\\xa9\" RO=\"0\" NAME=\"\\xff\"\n"
        );
        let json = print(&sample, Format::Json, true);
        assert!(json.contains("\"path\": \"a b\\u001b[31m\\\"\\\\$`é\",\n"), "{json}");
        assert!(json.contains("\"name\": \"\u{fffd}\"\n"), "{json}");
    }

    #[test]
    fn a_cell_can_have_several_lines() {
        let sample = table(&[&["1", "/a\n/bc", "0", "x"], &["2", "/d", "1", "y"]]);
        assert_eq!(print(&sample, Format::Table, false), "   1 /a  0 x\n     /bc   \n   2 /d  1 y\n");
        assert_eq!(print(&sample, Format::Raw, false), "1 /a,/bc 0 x\n2 /d 1 y\n");
        assert!(print(&sample, Format::Json, false).contains("\"path\": \"/a,/bc\""));
        // A name that holds a newline does not look like two rows.
        let flat = Table { flat: true, ..sample };
        assert_eq!(print(&flat, Format::Table, false), "   1 /a\\x0a/bc 0 x\n   2 /d        1 y\n");
        assert_eq!(print(&flat, Format::Raw, false), "1 /a\\x0a/bc 0 x\n2 /d 1 y\n");
        assert!(print(&flat, Format::Json, false).contains("\"path\": \"/a\\n/bc\""));
    }

    #[test]
    fn a_list_of_numbers_has_no_quotes_and_a_link_no_width() {
        let columns = vec![Column { kind: Kind::Numbers, ..Column::text("FDS") }, Column::text("NAME")];
        let row = |cells: [&str; 2]| cells.map(|cell| cell.as_bytes().to_vec()).to_vec();
        let links = [((0, 1), "file:///a".to_owned())].into();
        let rows = vec![row(["3\n4", "a"]), row(["", "bc"])];
        let sample = Table { columns, rows, links, ..Table::default() };
        assert!(print(&sample, Format::Json, false).contains("[\n       3, 4\n   ]"));
        let linked = "3   \x1b]8;;file:///a\x1b\\a\x1b]8;;\x1b\\\n4   \n    bc\n";
        assert_eq!(print(&sample, Format::Table, true), format!("FDS NAME\n{linked}"));
        assert_eq!(print(&sample, Format::Raw, false), "3\\x0a4 a\n bc\n");
    }

    #[test]
    fn rows_hang_from_their_parents() {
        let mut sample =
            table(&[&["1", "", "0", "a"], &["2", "", "0", "b"], &["3", "", "0", "c"], &["4", "", "0", "d"]]);
        let tree = |parents: &[Option<usize>], ascii| {
            Some(Tree { column: 3, parents: parents.to_vec(), ascii, ..Tree::default() })
        };
        sample.tree = tree(&[None, Some(0), Some(0), Some(1)], true);
        assert_eq!(print(&sample, Format::Raw, false), "1  0 a\n2  0 |-b\n4  0 |\\x20`-d\n3  0 `-c\n");
        sample.tree = tree(&[None, Some(0), Some(0), Some(1)], false);
        assert!(print(&sample, Format::Table, false).ends_with("   4  0 │ └─d\n   3  0 └─c\n"));
        sample.columns.truncate(1);
        sample.rows.iter_mut().for_each(|row| row.truncate(1));
        assert_eq!(
            print(&sample, Format::Json, false),
            "{
   \"things\": [
      {
         \"id\": 1,
         \"children\": [
            {
               \"id\": 2,
               \"children\": [
                  {
                     \"id\": 4
                  }
               ]
            },{
               \"id\": 3
            }
         ]
      }
   ]
}
"
        );
        // Rows that name each other as parents still print.
        sample.tree = tree(&[Some(1), Some(0), None, None], true);
        assert_eq!(print(&sample, Format::Table, false), "   1\n   2\n   3\n   4\n");
        assert_eq!(print(&sample, Format::Json, false).matches("\"id\"").count(), 4);
    }

    /// Names in a tree, one a row, with the rows that share children.
    fn joined(names: &[&str], parents: &[Option<usize>], groups: &[(&[usize], &[usize])], ascii: bool) -> String {
        let group = |(members, children): &(&[usize], &[usize])| Group {
            members: members.to_vec(),
            children: children.to_vec(),
        };
        let table = Table {
            columns: vec![Column::text("NAME")],
            rows: names.iter().map(|name| vec![name.as_bytes().to_vec()]).collect(),
            tree: Some(Tree {
                parents: parents.to_vec(),
                groups: groups.iter().map(group).collect(),
                ascii,
                ..Tree::default()
            }),
            ..Table::default()
        };
        print(&table, Format::Table, true)
    }

    #[test]
    fn groups_share_what_hangs_below_them() {
        // Two stripes that cross over two disks, and a volume over both.
        let names = ["a", "a1", "a2", "b", "b1", "b2", "m1\nmore", "m2", "v"];
        let parents = [None, Some(0), Some(0), None, Some(3), Some(3), None, None, None];
        let groups: [(&[usize], &[usize]); 3] = [(&[1, 4], &[6]), (&[2, 5], &[7]), (&[6, 7], &[8])];
        let lines = [
            "          NAME",
            "          a",
            "      ┌┈▶ ├─a1",
            "   ┌┈▶┆   └─a2",
            "   ┆  ┆   b",
            "   ┆  └┬▶ ├─b1",
            "   └┬▶ ┆  └─b2",
            "┌┈▶ ┆  └┈┈m1",
            "┆   ┆     more",
            "└┬▶ └┈┈┈┈┈m2",
            " └┈┈┈┈┈┈┈┈v",
            "",
        ];
        assert_eq!(joined(&names, &parents, &groups, false), lines.join("\n"));
        let lines = [",-> a", "|-> b", "'-> c", " |--x", " |  `-z", " `--y", ""];
        let parents = [None, None, None, None, None, Some(3)];
        let ascii = joined(&["a", "b", "c", "x", "y", "z"], &parents, &[(&[0, 1, 2], &[3, 4])], true);
        assert_eq!(ascii, format!("    NAME\n{}", lines.join("\n")));
        // A group that waits for its own children cannot be drawn.
        assert_eq!(joined(&["a", "b"], &[None, None], &[(&[1], &[1])], true), "NAME\na\nb\n");
    }

    #[test]
    fn a_table_gives_way_to_a_narrow_terminal() {
        let mut sample = Table {
            columns: vec![
                Column { spill: true, ..Column::text("NAME") },
                Column { cut: true, ..Column::text("KIND") },
                Column::text("LAST"),
            ],
            rows: ["a|b|1", "a|b|2", "a|b|3", "longest name|kind of row|a long cell"]
                .iter()
                .map(|row| row.split('|').map(|cell| cell.as_bytes().to_vec()).collect())
                .collect(),
            ..Table::default()
        };
        let mut at = |width| {
            sample.width = Some(width);
            print(&sample, Format::Table, true).lines().skip(3).map(|line| line.to_owned() + "\n").collect::<String>()
        };
        assert_eq!(at(36), "a            b           3\nlongest name kind of row a long cell\n");
        assert_eq!(at(30), "a         b        3\nlongest name\n          kind of  a long cell\n");
        assert_eq!(at(1), "a    b    3\nlongest name\n     kind a long cell\n");
    }

    /// As fincore of util-linux 2.41.5 shows files of these sizes.
    #[test]
    fn a_size_is_rounded_to_a_tenth() {
        let sizes = [0, 1023, 1024, 1280, 1048524, 1048575, 5000000, u64::MAX];
        assert_eq!(sizes.map(size), ["0B", "1023B", "1K", "1.3K", "1023.9K", "1024K", "4.8M", "16E"]);
    }

    #[test]
    fn a_text_cannot_look_like_an_escaped_one() {
        assert_eq!(escape(b"a\\x41 \\y", b""), b"a\\x5cx41 \\y");
    }

    #[test]
    fn a_list_names_known_columns() {
        let find = |word: &[u8]| ["A", "B"].into_iter().find(|name| name.as_bytes().eq_ignore_ascii_case(word));
        assert_eq!(list(b"b,A", find), Ok(vec!["B", "A"]));
        assert_eq!(list(b"a,x,b", find), Err(Some("unknown column: x,b".into())));
        assert_eq!(list(b"a,b,", find), Err(Some("unknown column: b,".into())));
        assert_eq!(list(b"a,,b", find), Err(None));
        assert_eq!(list(b"", find), Err(None));
    }
}
