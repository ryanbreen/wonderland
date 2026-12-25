//! top(1) §3b and §4c: the tasks of one window.
use super::{
    columns::{Kind, Room, FIELDS},
    fields::{Row, Value},
    line::{cells, mark, truncated, Line, Look},
    sample::Frame,
    window::{HEAD, TASK},
    Options, Window,
};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

/// The fields in view, each with its width.
struct Table(Vec<(usize, usize)>);
impl Table {
    // Fixed widths first, then the other fields share what is left (top(1) §4a X).
    fn new(frame: &Frame, o: &Options, w: &Window, width: usize) -> Self {
        let mut columns = Vec::new();
        let mut room = width;
        let mut rest = Vec::new();
        for field in w.visible().skip(w.column) {
            let n = match FIELDS[field].room {
                Room::Fixed(n) => n,
                Room::Grows(n) if o.extra_width >= 0 => n + o.extra_width as usize,
                Room::Grows(n) => {
                    let widest = frame.rows.iter().map(|row| {
                        let value = row.value(&frame.source, w, field);
                        cells(&value.format(field, width, o, frame.total, 1), width).1
                    });
                    widest.max().unwrap_or(0).max(n)
                }
                Room::Rest => {
                    rest.push(columns.len());
                    let n = FIELDS[field].name.len();
                    if columns.is_empty() {
                        n.min(room)
                    } else {
                        n
                    }
                }
            };
            // A space follows each field, but for one that has the row to itself.
            if n == 0 || n > room || (n == room && rest.last() != Some(&0)) {
                rest.retain(|&i| i < columns.len());
                break;
            }
            columns.push((field, n));
            room = room.saturating_sub(n + 1);
        }
        if !rest.is_empty() {
            // On the screen, the last column stays free.
            let used = columns.iter().map(|(_, n)| n + 1).sum::<usize>();
            let share = width.saturating_sub(used) / rest.len();
            for &i in &rest {
                columns[i].1 += share;
            }
        }
        Self(columns)
    }
    /// Whether the one field in view is the last, whose text can be scrolled.
    fn alone(&self) -> bool {
        matches!(self.0.as_slice(), [(field, _)] if FIELDS[*field].room == Room::Rest)
    }

    fn heading(&self, w: &Window, look: Look, line: &mut Line) {
        for &(field, n) in &self.0 {
            let right = if FIELDS[field].kind == Kind::Text {
                w.text_right
            } else {
                !w.numeric_left
            };
            put(line, look, FIELDS[field].name.as_bytes(), n, right);
        }
        line.fill(look);
    }
}

/// A field and the space after it.
fn put(line: &mut Line, look: Look, raw: &[u8], width: usize, right: bool) {
    let (bytes, n) = truncated(raw, width);
    if right {
        line.space(look, width - n);
    }
    line.put(look, bytes);
    line.space(look, if right { 1 } else { width - n + 1 });
}

/// A task, and its place in the tree.
#[derive(Clone, Copy)]
struct Item<'a> {
    row: &'a Row,
    depth: usize,
    /// The children are hidden, and their share of the processors is added here.
    folded: bool,
    cpu: f64,
}

// Preserve sibling sort order and bound traversal even when a procfs
// snapshot straddles a reparenting or PID reuse.
fn ordered<'a>(rows: &[&'a Row], w: &Window) -> Vec<Item<'a>> {
    let item = |row: &'a Row, depth| Item {
        row,
        depth,
        folded: false,
        cpu: row.cpu,
    };
    if !w.forest {
        return rows.iter().map(|row| item(row, 0)).collect();
    }
    let ids = rows.iter().map(|r| r.stat.pid).collect::<BTreeSet<_>>();
    let mut children = BTreeMap::<u32, Vec<&Row>>::new();
    let mut stack = Vec::new();
    for &row in rows.iter().rev() {
        let parent = if row.process.pid != row.stat.pid {
            row.process.pid
        } else {
            row.stat.ppid
        };
        if ids.contains(&parent) && parent != row.stat.pid {
            children.entry(parent).or_default().push(row);
        } else {
            stack.push(item(row, 0));
        }
    }
    let mut result = Vec::new();
    while let Some(mut now) = stack.pop() {
        let mut below = children.remove(&now.row.stat.pid).unwrap_or_default();
        if w.collapsed.contains(&now.row.stat.pid) {
            now.folded = !below.is_empty();
            while let Some(row) = below.pop() {
                now.cpu += row.cpu;
                below.extend(children.remove(&row.stat.pid).unwrap_or_default());
            }
        }
        result.push(now);
        let depth = now.depth + 1;
        stack.extend(below.into_iter().map(|child| item(child, depth)));
    }
    let focus = w.focus.map(|(pid, _)| pid);
    if let Some(at) = result.iter().position(|i| Some(i.row.stat.pid) == focus) {
        result.drain(..at);
        let depth = result[0].depth;
        let more = result.iter().skip(1).position(|i| i.depth <= depth);
        result.truncate(more.map_or(result.len(), |n| n + 1));
    }
    result
}

/// The tasks of a window, in their order, before any is drawn.
pub(super) struct Tasks<'a> {
    frame: &'a Frame,
    o: &'a Options,
    w: &'a Window,
    table: Table,
    width: usize,
    cores: usize,
    rows: Vec<Item<'a>>,
    artwork: usize,
}
impl<'a> Tasks<'a> {
    pub fn new(frame: &'a Frame, o: &'a Options, w: &'a Window, width: usize) -> Self {
        let source = &frame.source;
        let mut rows = frame.rows.iter().collect::<Vec<_>>();
        rows.retain(|r| r.process.matches(&source.proc, w));
        // A tree has the order of the PIDs.
        let order = if w.forest { 0 } else { w.order };
        let key = |r: &&Row| (r.value(source, w, order), r.stat.pid);
        if w.ascending || w.forest {
            rows.sort_by_cached_key(key);
        } else {
            rows.sort_by_cached_key(|r| {
                let (value, pid) = key(r);
                (Reverse(value), pid)
            });
        }
        let mut tasks = Self {
            frame,
            o,
            w,
            table: Table::new(frame, o, w, width - usize::from(o.alternate)),
            width,
            cores: frame.cpus.len().saturating_sub(1).max(1),
            rows: ordered(&rows, w),
            artwork: super::columns::index("COMMAND"),
        };
        let kept = tasks
            .rows
            .iter()
            .filter(|item| tasks.shown(item))
            .copied()
            .collect();
        tasks.rows = kept;
        tasks
    }
    fn shown(&self, item: &Item) -> bool {
        if self.w.active && item.cpu == 0. {
            return false;
        }
        // A filter counts while its field is in view.
        self.w.predicates.iter().all(|p| {
            let column = self.table.0.iter().find(|(field, _)| *field == p.field);
            column.is_none_or(|&(field, n)| {
                let mut line = Line::new(n + 1);
                self.cell(&mut line, Look::default(), item, field, n);
                p.accepts(&line.done())
            })
        })
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn at(&self, at: usize) -> Option<&'a Row> {
        Some(self.rows.get(at)?.row)
    }

    pub fn heading(&self, number: usize) -> Vec<u8> {
        let look = if self.o.batch {
            Look::default()
        } else {
            self.w.reversed(HEAD)
        };
        let mut line = Line::new(self.width);
        if self.o.alternate {
            line.put(look, number.to_string());
        }
        self.table.heading(self.w, look, &mut line);
        end(line, self.o.batch)
    }
    fn cell(&self, line: &mut Line, look: Look, item: &Item, field: usize, width: usize) {
        let (o, w) = (self.o, self.w);
        let value = match FIELDS[field].name {
            "%CPU" if item.cpu > 0. => Value::Percent(item.cpu.to_bits()),
            _ => item.row.value(&self.frame.source, w, field),
        };
        let text = FIELDS[field].kind == Kind::Text;
        // Not the numbers for which zero is a value like another.
        let counted = !text
            && !matches!(FIELDS[field].room, Room::Grows(_))
            && !matches!(
                FIELDS[field].name,
                "PID"
                    | "PPID"
                    | "PGRP"
                    | "TPGID"
                    | "SID"
                    | "TGID"
                    | "PR"
                    | "P"
                    | "NU"
                    | "AGID"
                    | "STARTED"
                    | "ELAPSED"
            );
        let zero = value.is_zero();
        let mut raw = value.format(field, width, o, self.frame.total, self.cores);
        if o.suppress_zero && counted && zero {
            raw.clear();
        }
        if field == self.artwork && item.depth > 0 {
            let mut indent = vec![b' '; (4 * item.depth - 3).min(self.width)];
            if item.folded {
                indent[0] = b'+';
            } else if w.focus.is_some() {
                indent[0] = b'|';
            }
            raw = [&indent, &b"\x60- "[..], &raw].concat();
        }
        if self.table.alone() && w.shift > 0 {
            raw = bu_locale::units(&raw)
                .skip(w.shift)
                .flat_map(|(_, b)| b.to_vec())
                .collect();
        }
        let right = if text { w.text_right } else { !w.numeric_left };
        put(line, look, &raw, width, right);
    }
    /// The first field to show for the last one to be in view.
    pub fn last_column(frame: &Frame, o: &Options, width: usize) -> usize {
        let fields = o.visible().count();
        let mut w = Window {
            fields: o.fields.clone(),
            ..Window::default()
        };
        while w.column + 1 < fields {
            let shown = Table::new(frame, o, &w, width - usize::from(o.alternate)).0;
            let whole = shown
                .last()
                .is_some_and(|&(f, n)| n >= FIELDS[f].name.len());
            if w.column + shown.len() >= fields && whole {
                break;
            }
            w.column += 1;
        }
        w.column
    }
    /// The text of a row, without its looks.
    pub fn plain(&self, at: usize) -> Vec<u8> {
        let line = self.line(at);
        let mut parts = line.split(|&b| b == 27);
        let mut out = parts.next().unwrap_or_default().to_vec();
        for part in parts {
            let text = part.iter().position(|&b| b == b'm').map_or(0, |i| i + 1);
            out.extend(&part[text..]);
        }
        out
    }
    pub fn line(&self, at: usize) -> Vec<u8> {
        let Some(item) = self.rows.get(at) else {
            return Vec::new();
        };
        let (o, w) = (self.o, self.w);
        let running = w.mark_running && item.row.stat.state == b'R' && !o.batch;
        let look = if running { w.marked() } else { w.colored(TASK) };
        let mut line = Line::new(self.width);
        if o.alternate {
            line.space(look, 1);
        }
        for &(field, n) in &self.table.0 {
            let look = if w.mark_sort && field == w.order && !o.batch {
                w.marked()
            } else {
                look
            };
            self.cell(&mut line, look, item, field, n);
        }
        if running && look.reverse {
            line.fill(look);
        }
        let row = end(line, o.batch);
        if o.batch || w.search.is_empty() {
            return row;
        }
        mark(&row, &w.search, w.reversed(HEAD))
    }
}

/// A row, without the blanks at its end if nothing marks them.
fn end(mut line: Line, batch: bool) -> Vec<u8> {
    let mut row = line.done();
    if batch || !row.contains(&27) {
        row.truncate(row.trim_ascii_end().len());
    }
    row
}
