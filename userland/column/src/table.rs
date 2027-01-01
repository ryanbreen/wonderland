//! A table: its columns, how it fits a width, and how it is printed.
use crate::style::{self, Style};
use bu_table::{json_string, Need, Place, Tree};
use std::{
    collections::HashMap,
    io::{self, Write},
};

/// What JSON shows for a cell.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Kind {
    #[default]
    Text,
    Number,
    Flag,
    /// A list of one text.
    List,
}

#[derive(Clone, Default)]
pub struct Field {
    pub name: String,
    pub kind: Kind,
    pub right: bool,
    pub hidden: bool,
    /// What to do where the table is too wide: cut its cells, put the rest of them on more
    /// lines, or let the longest of them run over, with the rest of their row on another line.
    pub cut: bool,
    pub wrap: bool,
    pub spill: bool,
}

pub struct Table<'a> {
    pub fields: Vec<Field>,
    pub rows: Vec<Vec<&'a str>>,
    /// The columns to show, in order.
    pub shown: Vec<usize>,
    pub glue: &'a [u8],
    pub headings: bool,
    /// The most width, if there is a limit, and whether to fill it.
    pub room: Option<usize>,
    pub fill: bool,
    /// After how many rows to print the headings again.
    pub page: Option<usize>,
    pub tree: Option<Tree>,
}

/// The parts of a text that a terminal takes as one, with their width. A sequence that sets
/// colors has none. One that names a link has that of its letters, as in the original.
fn parts(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let mut len = first.len_utf8();
        let mut width = bu_locale::wcwidth(first).max(0) as usize;
        if let Some(sequence) = rest.strip_prefix("\x1b[") {
            if let Some(end) = sequence.find(|c| ('@'..='~').contains(&c)) {
                (len, width) = (end + 3, 0);
            }
        } else if let Some(sequence) = rest.strip_prefix("\x1b]") {
            if let Some(end) = sequence.find(['\x07', '\x1b']) {
                let is_bell = sequence[end..].starts_with('\x07');
                if is_bell || sequence[end..].starts_with("\x1b\\") {
                    len = 2 + end + if is_bell { 1 } else { 2 };
                    let widths = rest[..len].chars().map(bu_locale::wcwidth);
                    width = widths.map(|width| width.max(0) as usize).sum();
                }
            }
        }
        let (part, tail) = rest.split_at(len);
        rest = tail;
        Some((width, part))
    })
}

pub fn width(text: &str) -> usize {
    if text.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return text.len();
    }
    parts(text).map(|(width, _)| width).sum()
}

/// The start of a text that is at most `room` wide, and the rest.
fn split(text: &str, room: usize) -> (&str, &str) {
    let mut used = 0;
    let fits = parts(text).take_while(|(width, _)| {
        used += width;
        used <= room
    });
    text.split_at(fits.map(|(_, part)| part.len()).sum())
}

/// The colors and links in a text that was cut off, such as the end of a color, which would go
/// on in all that follows. A sequence that moves the cursor or erases is cut off with the text.
fn sequences(text: &str) -> impl Iterator<Item = &str> {
    let parts = parts(text).map(|(_, part)| part);
    parts.filter(|part| part.starts_with("\x1b]8;") || style::codes(part).is_some())
}

/// A text in lines of `room`. A character that is wider has a line of its own. The colors end
/// with each line, and start again on the next.
fn wrapped(mut text: &str, room: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut style = Style::default();
    loop {
        let (mut line, mut rest) = split(text, room);
        if line.is_empty() {
            let len = parts(text).next().map_or(0, |(_, part)| part.len());
            (line, rest) = text.split_at(len);
        }
        let mut whole = style.to_string() + line;
        for codes in sequences(line).filter_map(style::codes) {
            style.apply(codes);
        }
        if style != Style::default() && !rest.is_empty() {
            whole.push_str("\x1b[0m");
        }
        lines.push(whole);
        text = rest;
        if text.is_empty() {
            return lines;
        }
    }
}

/// Hang each row from the last one with the ID that it names, unless that hangs from the
/// row itself.
pub fn tree(rows: &[Vec<&str>], column: usize, id: usize, parent: usize) -> Tree {
    const DEEP: usize = 200;
    fn cell<'a>(row: &[&'a str], i: usize) -> &'a str {
        row.get(i).copied().unwrap_or("")
    }
    let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, row) in rows.iter().enumerate() {
        children.entry(cell(row, parent)).or_default().push(i);
    }
    let mut parents = vec![None; rows.len()];
    for (i, row) in rows.iter().enumerate() {
        for &child in children.get(cell(row, id)).into_iter().flatten() {
            // A tree this deep is not drawn, so it does not matter what is above.
            let mut above = std::iter::successors(Some(i), |&at| parents[at]).take(DEEP);
            if above.all(|at| at != child) {
                parents[child] = Some(i);
            }
        }
    }
    Tree {
        column,
        parents,
        ascii: bu_table::ascii_only(),
        ..Tree::default()
    }
}

impl Table<'_> {
    fn places(&self) -> Option<Vec<Place>> {
        Some(self.tree.as_ref()?.places()?.0)
    }

    fn cell(&self, row: &[&str], i: usize) -> usize {
        width(row.get(i).copied().unwrap_or(""))
    }

    /// The width of each column, or none for one that is not there: with -m, a column can give
    /// up all of its width.
    fn widths(&self, places: Option<&[Place]>) -> Vec<Option<usize>> {
        let gap = width(&String::from_utf8_lossy(self.glue));
        let gaps = gap * self.shown.len().saturating_sub(1);
        let heading = |i: usize| {
            if self.headings {
                width(&self.fields[i].name)
            } else {
                0
            }
        };
        let art = |row: usize, i: usize| match (places, &self.tree) {
            (Some(places), Some(tree)) if tree.column == i => width(&places[row].first),
            _ => 0,
        };
        let row = |n: usize| match places {
            Some(places) => &self.rows[places[n].row],
            None => &self.rows[n],
        };
        let cells = |i: usize| (0..self.rows.len()).map(move |n| art(n, i) + self.cell(row(n), i));
        let mut widths = vec![0; self.fields.len()];
        for &i in &self.shown {
            widths[i] = cells(i).max().unwrap_or(0).max(heading(i));
        }
        let total: usize = self.shown.iter().map(|&i| widths[i]).sum();
        let Some(room) = self.room.filter(|&room| total + gaps > room || self.fill) else {
            return widths.into_iter().map(Some).collect();
        };
        let needs = self.shown.iter().map(|&i| {
            // A column with any text always has a character.
            Need::new(
                heading(i).max(widths[i].min(1)),
                &cells(i).collect::<Vec<_>>(),
            )
        });
        let needs: Vec<_> = needs.collect();
        let mut fitted: Vec<_> = self.shown.iter().map(|&i| widths[i]).collect();
        let columns = self.shown.iter().map(|&i| {
            let field = &self.fields[i];
            bu_table::Column {
                cut: field.cut || field.wrap,
                spill: field.spill,
                right: field.right,
                // Its width is not a part of the room.
                least: 1,
                ..bu_table::Column::text("")
            }
        });
        let columns: Vec<_> = columns.collect();
        bu_table::fit(&columns, &needs, &mut fitted, room, gap, self.fill);
        let mut whole = vec![0; widths.len()];
        for (&i, fitted) in self.shown.iter().zip(fitted) {
            (whole[i], widths[i]) = (widths[i], fitted);
        }
        let is_there = |(width, whole)| (width > 0 || whole == 0).then_some(width);
        widths.into_iter().zip(whole).map(is_there).collect()
    }

    pub fn print(&self, out: &mut impl Write) -> io::Result<()> {
        let places = self.places();
        let widths = self.widths(places.as_deref());
        let names: Vec<_> = self.fields.iter().map(|f| f.name.as_str()).collect();
        for n in 0..self.rows.len() {
            let again = self.page.is_some_and(|page| n % page == 0);
            if self.headings && (n == 0 || again) {
                self.row(out, &widths, &names, None)?;
            }
            let place = places.as_ref().map(|places| &places[n]);
            let row = &self.rows[place.map_or(n, |place| place.row)];
            self.row(out, &widths, row, place)?;
        }
        Ok(())
    }

    fn row(
        &self,
        out: &mut impl Write,
        widths: &[Option<usize>],
        row: &[&str],
        place: Option<&Place>,
    ) -> io::Result<()> {
        let art = |i: usize, first: bool| match (place, &self.tree) {
            (Some(place), Some(tree)) if tree.column == i => {
                if first {
                    place.first.as_str()
                } else {
                    place.below.as_str()
                }
            }
            _ => "",
        };
        let end = self.shown.iter().rposition(|&i| widths[i].is_some());
        // The cells that go on below, with the lines of each.
        let mut lines: Vec<(usize, Vec<String>)> = Vec::new();
        for &i in &self.shown {
            let Some(limit) = widths[i].filter(|_| self.fields[i].wrap && !self.fields[i].cut)
            else {
                continue;
            };
            let text = row.get(i).copied().unwrap_or("");
            // The lines of the tree are not wrapped.
            let room = limit.saturating_sub(width(art(i, true))).max(1);
            if width(text) > room {
                lines.push((i, wrapped(text, room)));
            }
        }
        for n in 0..lines
            .iter()
            .map(|(_, lines)| lines.len())
            .max()
            .unwrap_or(1)
        {
            let mut is_first = true;
            for (j, &i) in self.shown.iter().enumerate() {
                let Some(room) = widths[i] else { continue };
                if !std::mem::take(&mut is_first) {
                    out.write_all(self.glue)?;
                }
                let mut text = match lines.iter().find(|(column, _)| *column == i) {
                    Some((_, lines)) => lines.get(n).map_or("", |line| line),
                    None if n == 0 => row.get(i).copied().unwrap_or(""),
                    None => "",
                };
                let last = Some(j) == end;
                let art = art(i, n == 0);
                if last && !self.fill && text.is_empty() && art.is_empty() {
                    break;
                }
                let before = width(art);
                let mut rest = "";
                if self.fields[i].cut {
                    (text, rest) = split(text, room.saturating_sub(before));
                }
                let used = before + width(text);
                let pad = room.saturating_sub(used);
                let right = self.fields[i].right && n == 0;
                if right {
                    bu_io::pad(out, b' ', pad)?;
                }
                write!(out, "{art}{text}")?;
                sequences(rest).try_for_each(|part| out.write_all(part.as_bytes()))?;
                if used > room && (!last || (self.fill && !self.fields[i].right)) {
                    // The rest of the row starts below, where its column does.
                    writeln!(out)?;
                    self.indent(out, widths, j, place)?;
                } else if !right && (self.fill || !last) {
                    bu_io::pad(out, b' ', pad)?;
                }
            }
            writeln!(out)?;
        }
        Ok(())
    }

    /// The columns up to the one at `last`, empty but for the tree. As in the original, those
    /// without any width count with their gap here.
    fn indent(
        &self,
        out: &mut impl Write,
        widths: &[Option<usize>],
        last: usize,
        place: Option<&Place>,
    ) -> io::Result<()> {
        for (j, &i) in self.shown[..=last].iter().enumerate() {
            if j > 0 {
                out.write_all(self.glue)?;
            }
            let below = match (place, &self.tree) {
                (Some(place), Some(tree)) if tree.column == i => place.below.as_str(),
                _ => "",
            };
            write!(out, "{below}")?;
            bu_io::pad(
                out,
                b' ',
                widths[i].unwrap_or(0).saturating_sub(width(below)),
            )?;
        }
        Ok(())
    }

    pub fn json(&self, out: &mut impl Write, name: &str) -> io::Result<()> {
        writeln!(out, "{{\n   {}: [", json_string(name.as_bytes()))?;
        let count = self.rows.len();
        let mut children = vec![Vec::new(); count + 1];
        match (self.places(), &self.tree) {
            (Some(places), Some(tree)) => {
                for Place { row, .. } in places {
                    children[tree.parents[row].unwrap_or(count)].push(row);
                }
            }
            _ => children[count] = (0..count).collect(),
        }
        self.objects(out, &children, count, 6)?;
        out.write_all(b"\n   ]\n}\n")
    }

    fn objects(
        &self,
        out: &mut impl Write,
        children: &[Vec<usize>],
        of: usize,
        indent: usize,
    ) -> io::Result<()> {
        for (n, &row) in children[of].iter().enumerate() {
            if n > 0 {
                out.write_all(b",")?;
            } else {
                write!(out, "{:indent$}", "")?;
            }
            out.write_all(b"{")?;
            let inner = indent + 3;
            for (j, &i) in self.shown.iter().enumerate() {
                let comma = if j > 0 { "," } else { "" };
                let key = json_string(self.fields[i].name.to_lowercase().as_bytes());
                let text = self.rows[row].get(i).copied().unwrap_or("");
                write!(out, "{comma}\n{:inner$}{key}: ", "")?;
                self.value(out, self.fields[i].kind, text, inner)?;
            }
            if !children[row].is_empty() {
                let comma = if self.shown.is_empty() { "" } else { "," };
                writeln!(out, "{comma}\n{:inner$}\"children\": [", "")?;
                self.objects(out, children, row, inner + 3)?;
                write!(out, "\n{:inner$}]", "")?;
            }
            write!(out, "\n{:indent$}}}", "")?;
        }
        Ok(())
    }

    fn value(&self, out: &mut impl Write, kind: Kind, text: &str, indent: usize) -> io::Result<()> {
        let quoted = || json_string(text.as_bytes());
        match kind {
            Kind::Flag => write!(
                out,
                "{}",
                !matches!(text.bytes().next(), None | Some(b'0' | b'n' | b'N'))
            ),
            Kind::List if text.is_empty() => out.write_all(b"[]"),
            Kind::List => write!(
                out,
                "[\n{0:1$}{2}\n{0:3$}]",
                "",
                indent + 4,
                quoted(),
                indent
            ),
            _ if text.is_empty() => out.write_all(b"null"),
            Kind::Number if is_number(text) => write!(out, "{text}"),
            Kind::Number | Kind::Text => write!(out, "{}", quoted()),
        }
    }
}

/// Is this a number in JSON (RFC 8259)?
fn is_number(text: &str) -> bool {
    fn digits(text: &str) -> Option<&str> {
        let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
        (rest.len() < text.len()).then_some(rest)
    }
    let number = || {
        let text = text.strip_prefix('-').unwrap_or(text);
        let mut rest = match text.strip_prefix('0') {
            Some(rest) => rest,
            None => digits(text)?,
        };
        if let Some(fraction) = rest.strip_prefix('.') {
            rest = digits(fraction)?;
        }
        if let Some(power) = rest.strip_prefix(['e', 'E']) {
            rest = digits(power.strip_prefix(['+', '-']).unwrap_or(power))?;
        }
        rest.is_empty().then_some(())
    };
    number().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_between_what_a_terminal_shows() {
        assert_eq!(width("\x1b[31mred\x1b[0m 日本"), 8);
        assert_eq!(split("\x1b[31mred\x1b[0mdish", 3).0, "\x1b[31mred\x1b[0m");
        assert_eq!(wrapped("a日本b", 2), ["a", "日", "本", "b"]);
        assert_eq!(wrapped("a日本b", 1), ["a", "日", "本", "b"]);
        assert_eq!(wrapped("", 1), [""]);
    }

    #[test]
    fn a_color_stays_in_its_cell() {
        let text = "\x1b[1mab\x1b[31mcd\x1b[0mef";
        let lines = ["\x1b[1mab\x1b[31m\x1b[0m", "\x1b[1;31mcd\x1b[0m", "ef"];
        assert_eq!(wrapped(text, 2), lines);
        let link = "\x1b]8;;x\x1b\\name\x1b]8;;\x07";
        let (shown, rest) = split(link, 8);
        assert_eq!(shown, "\x1b]8;;x\x1b\\na");
        assert_eq!(sequences(rest).collect::<String>(), "\x1b]8;;\x07");
        let moves = "a\x1b[2Kb\x1b[H\x1b[31mc\x1b]0;title\x07\x1b[?25l\x1b[m";
        assert_eq!(sequences(moves).collect::<String>(), "\x1b[31m\x1b[m");
        let table = Table {
            fields: vec![
                Field {
                    cut: true,
                    ..Field::default()
                },
                Field::default(),
            ],
            rows: vec![vec!["\x1b[31mlong red\x1b[0m", "z"]],
            shown: vec![0, 1],
            glue: b" ",
            headings: false,
            room: Some(6),
            fill: false,
            page: None,
            tree: None,
        };
        let mut out = Vec::new();
        table.print(&mut out).unwrap();
        assert_eq!(out, b"\x1b[31mlo\x1b[0m z\n");
    }

    #[test]
    fn json_has_only_numbers_without_quotes() {
        assert!(["0", "-12", "1.50", "2e+9"].iter().all(|n| is_number(n)));
        assert!(["", "01", "1.", ".5", "+1", "1e", "0x1", "count"]
            .iter()
            .all(|n| !is_number(n)));
    }

    #[test]
    fn rows_hang_from_the_last_one_with_their_parent_and_never_from_themselves() {
        let rows = |text: &'static str| -> Vec<Vec<&str>> {
            text.split(';')
                .map(|row| row.split(' ').collect())
                .collect()
        };
        let parents = |text| tree(&rows(text), 2, 0, 1).parents;
        assert_eq!(parents("1 0 a;1 0 b;2 1 c"), [None, None, Some(1)]);
        assert_eq!(parents("1 1 a;2 1 b"), [None, Some(0)]);
        assert_eq!(parents("1 2 a;2 1 b"), [None, Some(0)]);
        assert_eq!(parents("3 2 c;2 1 b;1 9 a"), [Some(1), Some(2), None]);
    }
}
