//! How the panes of a window share its place: rows and columns in each other.
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Side by side.
    Row,
    /// One above the other.
    Column,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Pane(u32),
    Group(Way, Vec<Cell>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub kind: Kind,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

/// How many the first lines of a pane go to the line with its name, if there is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Names {
    Off,
    Top,
    Bottom,
}

pub const PRESETS: [&str; 7] = [
    "even-horizontal",
    "even-vertical",
    "main-horizontal",
    "main-horizontal-mirrored",
    "main-vertical",
    "main-vertical-mirrored",
    "tiled",
];

impl Cell {
    pub fn pane(id: u32, w: usize, h: usize) -> Self {
        Self {
            kind: Kind::Pane(id),
            x: 0,
            y: 0,
            w,
            h,
        }
    }

    fn size(&self, way: Way) -> usize {
        if way == Way::Row {
            self.w
        } else {
            self.h
        }
    }
    fn set_size(&mut self, way: Way, size: usize) {
        if way == Way::Row {
            self.w = size
        } else {
            self.h = size
        }
    }

    pub fn panes(&self) -> Vec<u32> {
        match &self.kind {
            Kind::Pane(id) => vec![*id],
            Kind::Group(_, cells) => cells.iter().flat_map(Self::panes).collect(),
        }
    }

    /// The cell of a pane.
    pub fn find(&self, id: u32) -> Option<&Self> {
        match &self.kind {
            Kind::Pane(own) => (*own == id).then_some(self),
            Kind::Group(_, cells) => cells.iter().find_map(|cell| cell.find(id)),
        }
    }

    /// The way to the cell of a pane: which child to take in each group.
    fn path(&self, id: u32) -> Option<Vec<usize>> {
        match &self.kind {
            Kind::Pane(own) => (*own == id).then(Vec::new),
            Kind::Group(_, cells) => cells.iter().enumerate().find_map(|(at, cell)| {
                let mut path = cell.path(id)?;
                path.insert(0, at);
                Some(path)
            }),
        }
    }

    fn at(&mut self, path: &[usize]) -> &mut Self {
        let Some((&first, rest)) = path.split_first() else {
            return self;
        };
        match &mut self.kind {
            Kind::Group(_, cells) => cells[first].at(rest),
            Kind::Pane(_) => unreachable!("a path goes through groups"),
        }
    }

    /// Put another pane where one is.
    pub fn replace(&mut self, from: u32, to: u32) {
        match &mut self.kind {
            Kind::Pane(own) if *own == from => *own = to,
            Kind::Pane(_) => {}
            Kind::Group(_, cells) => cells.iter_mut().for_each(|cell| cell.replace(from, to)),
        }
    }

    /// Give the panes in their order to these ones.
    pub fn assign(&mut self, panes: &mut impl Iterator<Item = u32>) {
        match &mut self.kind {
            Kind::Pane(own) => *own = panes.next().unwrap_or(*own),
            Kind::Group(_, cells) => cells.iter_mut().for_each(|cell| cell.assign(panes)),
        }
    }

    /// Set the places from the sizes.
    pub fn place(&mut self, x: usize, y: usize) {
        (self.x, self.y) = (x, y);
        if let Kind::Group(way, cells) = &mut self.kind {
            let (mut x, mut y) = (x, y);
            for cell in cells {
                cell.place(x, y);
                match way {
                    Way::Row => x += cell.w + 1,
                    Way::Column => y += cell.h + 1,
                }
            }
        }
    }

    /// Whether the line with the name of a pane at the top or at the bottom of a window takes a row of its own.
    fn is_named_at_edge(&self, window: usize, names: Names) -> bool {
        match names {
            Names::Off => false,
            Names::Top => self.y == 0,
            Names::Bottom => self.y + self.h == window,
        }
    }

    /// How much smaller it can get.
    fn slack(&self, way: Way, window: usize, names: Names) -> usize {
        match &self.kind {
            Kind::Pane(_) => {
                let least = if way == Way::Column && self.is_named_at_edge(window, names) {
                    2
                } else {
                    1
                };
                self.size(way).saturating_sub(least)
            }
            Kind::Group(own, cells) if *own == way => cells
                .iter()
                .map(|cell| cell.slack(way, window, names))
                .sum(),
            Kind::Group(_, cells) => cells
                .iter()
                .map(|cell| cell.slack(way, window, names))
                .min()
                .unwrap_or(0),
        }
    }

    /// Make it larger or smaller by so many. What is in it shares this one by one.
    fn change(&mut self, way: Way, by: isize) {
        self.set_size(way, self.size(way).saturating_add_signed(by));
        let Kind::Group(own, cells) = &mut self.kind else {
            return;
        };
        if *own != way {
            return cells.iter_mut().for_each(|cell| cell.change(way, by));
        }
        let mut left = by;
        while left != 0 {
            let before = left;
            for cell in cells.iter_mut() {
                if left > 0 {
                    cell.change(way, 1);
                    left -= 1;
                } else if left < 0 && cell.slack(way, 0, Names::Off) > 0 {
                    cell.change(way, -1);
                    left += 1;
                }
                if left == 0 {
                    break;
                }
            }
            if left == before {
                return;
            }
        }
    }

    /// Fit it in another window. A window can get smaller than its panes allow.
    pub fn resize(&mut self, w: usize, h: usize, names: Names) {
        for (way, size) in [(Way::Row, w), (Way::Column, h)] {
            let now = self.size(way);
            let by = size as isize - now as isize;
            let by = by.max(-(self.slack(way, self.h, names) as isize));
            if by != 0 {
                self.change(way, by);
            }
        }
        self.place(0, 0);
    }

    /// Set the size, and share it among what is inside as it was before.
    fn scale(&mut self, w: usize, h: usize) {
        let (before_w, before_h) = (self.w.max(1), self.h.max(1));
        (self.w, self.h) = (w, h);
        let Kind::Group(way, cells) = &mut self.kind else {
            return;
        };
        let (total, before) = if *way == Way::Row {
            (w, before_w)
        } else {
            (h, before_h)
        };
        let mut left = total;
        let mut after: usize = cells.iter().map(|cell| cell.least(*way) + 1).sum();
        for cell in cells {
            let least = cell.least(*way);
            after -= least + 1;
            let size = if after == 0 {
                left
            } else {
                (total * cell.size(*way) / before)
                    .clamp(least, left.saturating_sub(after).max(least))
            };
            left = left.saturating_sub(size + 1);
            match way {
                Way::Row => cell.scale(size, h),
                Way::Column => cell.scale(w, size),
            }
        }
    }

    /// The smallest size that leaves each pane inside a line and a column.
    fn least(&self, way: Way) -> usize {
        match &self.kind {
            Kind::Pane(_) => 1,
            Kind::Group(own, cells) if *own == way => {
                cells.iter().map(|cell| cell.least(way) + 1).sum::<usize>() - 1
            }
            Kind::Group(_, cells) => cells.iter().map(|cell| cell.least(way)).max().unwrap_or(1),
        }
    }

    /// Make room for a new pane beside one, or, with `whole`, beside all.
    /// `size` is that of the new one. `None` says that there is no room.
    pub fn split(
        &mut self,
        beside: u32,
        new: u32,
        way: Way,
        size: Option<usize>,
        before: bool,
        whole: bool,
        names: Names,
    ) -> Option<()> {
        let window = self.h;
        let mut path = if whole {
            Vec::new()
        } else {
            self.path(beside)?
        };
        let cell = self.at(&path);
        let total = cell.size(way);
        let mut least = 3;
        if way == Way::Column && cell.is_named_at_edge(window, names) {
            least = 4;
        }
        if total < least {
            return None;
        }
        let second = match size {
            None => (total - 1) / 2,
            Some(size) if before => total.saturating_sub(size + 1),
            Some(size) => size,
        }
        .clamp(1, total - 2);
        let first = total - 1 - second;
        let (old_size, new_size) = if before {
            (second, first)
        } else {
            (first, second)
        };
        let (w, h) = (cell.w, cell.h);
        let of = |size: usize| {
            if way == Way::Row {
                (size, h)
            } else {
                (w, size)
            }
        };
        let (new_w, new_h) = of(new_size);
        let (old_w, old_h) = of(old_size);
        if old_w < cell.least(Way::Row) || old_h < cell.least(Way::Column) {
            return None;
        }
        cell.scale(old_w, old_h);
        let new = Self::pane(new, new_w, new_h);
        // In a group of the same way it is one more of its cells.
        if let Kind::Group(own, cells) = &mut cell.kind {
            if *own == way {
                (cell.w, cell.h) = (w, h);
                cells.insert(if before { 0 } else { cells.len() }, new);
                self.place(0, 0);
                return Some(());
            }
        }
        if let Some(last) = path.pop() {
            if let Kind::Group(own, cells) = &mut self.at(&path).kind {
                if *own == way {
                    cells.insert(if before { last } else { last + 1 }, new);
                    self.place(0, 0);
                    return Some(());
                }
            }
            path.push(last);
        }
        let cell = self.at(&path);
        let old = std::mem::replace(
            cell,
            Self {
                kind: Kind::Pane(beside),
                x: 0,
                y: 0,
                w,
                h,
            },
        );
        cell.kind = Kind::Group(
            way,
            if before {
                vec![new, old]
            } else {
                vec![old, new]
            },
        );
        self.place(0, 0);
        Some(())
    }

    /// Take a pane out. The one before it, or else after it, gets its place.
    pub fn remove(&mut self, id: u32) {
        let Some(mut path) = self.path(id) else {
            return;
        };
        let Some(at) = path.pop() else { return };
        let group = self.at(&path);
        let Kind::Group(way, cells) = &mut group.kind else {
            return;
        };
        let way = *way;
        let gone = cells.remove(at);
        let heir = &mut cells[at.saturating_sub(1)];
        heir.change(way, gone.size(way) as isize + 1);
        if let [_] = cells[..] {
            let only = cells.remove(0);
            group.kind = only.kind;
            // A group in a group of the same way is part of it.
            if let Some(last) = path.pop() {
                if let Kind::Group(outer, cells) = &mut self.at(&path).kind {
                    if matches!(&cells[last].kind, Kind::Group(inner, _) if inner == outer) {
                        if let Kind::Group(_, inner) = cells.remove(last).kind {
                            cells.splice(last..last, inner);
                        }
                    }
                }
            }
        }
        self.place(0, 0);
    }

    /// Move the border of a pane, by so many to the right or down. The border is the one after the
    /// pane, or, for the last one, the one before it.
    pub fn move_border(&mut self, id: u32, way: Way, by: isize, names: Names) {
        let Some((path, at)) = self.group_of(id, way) else {
            return;
        };
        let window = self.h;
        let Kind::Group(_, cells) = &mut self.at(&path).kind else {
            return;
        };
        let border = if at + 1 == cells.len() { at - 1 } else { at };
        let mut left = by.unsigned_abs();
        while left > 0 {
            // The nearest cell that can get smaller does.
            let (from, to) = if by > 0 {
                (
                    (border + 1..cells.len()).find(|&at| cells[at].slack(way, window, names) > 0),
                    border,
                )
            } else {
                (
                    (0..=border)
                        .rev()
                        .find(|&at| cells[at].slack(way, window, names) > 0),
                    border + 1,
                )
            };
            let Some(from) = from else { break };
            let step = left.min(cells[from].slack(way, window, names));
            cells[from].change(way, -(step as isize));
            cells[to].change(way, step as isize);
            left -= step;
        }
        self.place(0, 0);
    }

    /// The nearest group of this way with the pane somewhere in it, and in which of its cells.
    fn group_of(&self, id: u32, way: Way) -> Option<(Vec<usize>, usize)> {
        let path = self.path(id)?;
        let mut cell = self;
        let mut found = None;
        for (depth, &at) in path.iter().enumerate() {
            let Kind::Group(own, cells) = &cell.kind else {
                break;
            };
            if *own == way {
                found = Some((path[..depth].to_vec(), at));
            }
            cell = &cells[at];
        }
        found
    }

    /// Give a pane a size.
    pub fn resize_to(&mut self, id: u32, way: Way, size: usize, names: Names) {
        let Some((path, at)) = self.group_of(id, way) else {
            return;
        };
        let Kind::Group(_, cells) = &self.at(&path).kind else {
            return;
        };
        let (by, is_last) = (
            size as isize - cells[at].size(way) as isize,
            at + 1 == cells.len(),
        );
        self.move_border(id, way, if is_last { -by } else { by }, names);
    }

    /// Give the cells of the group that has the pane the same size.
    pub fn spread(&mut self, id: u32, names: Names) {
        let window = self.h;
        let Some(mut path) = self.path(id) else {
            return;
        };
        while path.pop().is_some() {
            let group = self.at(&path);
            let (w, h) = (group.w, group.h);
            let named = group.is_named_at_edge(window, names);
            let Kind::Group(way, cells) = &mut group.kind else {
                return;
            };
            let count = cells.len();
            let mut total = if *way == Way::Row { w } else { h };
            if *way == Way::Column && named {
                total -= 1;
            }
            if total < 2 * count - 1 {
                return;
            }
            let each = (total - (count - 1)) / count;
            if each == 0 {
                return;
            }
            let mut rest = total - (count - 1) - each * count;
            let mut changed = false;
            for (at, cell) in cells.iter_mut().enumerate() {
                let mut size = each;
                if *way == Way::Column && named && at == 0 {
                    size += 1;
                }
                if rest > 0 && at + 1 == count {
                    size += rest;
                    rest = 0;
                }
                let by = size as isize - cell.size(*way) as isize;
                if by != 0 {
                    cell.change(*way, by);
                    changed = true;
                }
            }
            if changed {
                break;
            }
        }
        self.place(0, 0);
    }

    /// One of the layouts that have a name. The sizes are those of the options for the main pane and the others.
    pub fn preset(
        name: &str,
        panes: &[u32],
        w: usize,
        h: usize,
        main: [usize; 2],
        other: [usize; 2],
        names: Names,
    ) -> Option<Self> {
        if let [only] = *panes {
            return Some(Self::pane(only, w, h));
        }
        let mut root = match name {
            "even-horizontal" => Self::even(Way::Row, panes, w, h, names),
            "even-vertical" => Self::even(Way::Column, panes, w, h, names),
            "main-horizontal" | "main-horizontal-mirrored" => Self::main(
                Way::Column,
                panes,
                w,
                h,
                main[1],
                other[1],
                name.ends_with("mirrored"),
                names,
            ),
            "main-vertical" | "main-vertical-mirrored" => Self::main(
                Way::Row,
                panes,
                w,
                h,
                main[0],
                other[0],
                name.ends_with("mirrored"),
                names,
            ),
            "tiled" => Self::tiled(panes, w, h),
            _ => return None,
        };
        root.place(0, 0);
        Some(root)
    }

    fn even(way: Way, panes: &[u32], w: usize, h: usize, names: Names) -> Self {
        let total = if way == Way::Row { w } else { h };
        let count = panes.len();
        let named = usize::from(way == Way::Column && names != Names::Off);
        let each = (total.saturating_sub(count - 1 + named) / count).max(1);
        let mut left = total.max(2 * count - 1 + named);
        let mut cells = Vec::new();
        for (at, &pane) in panes.iter().enumerate() {
            let extra = usize::from(named == 1 && (names == Names::Top && at == 0));
            let size = if at + 1 == count { left } else { each + extra };
            left = left.saturating_sub(size + 1);
            cells.push(if way == Way::Row {
                Self::pane(pane, size, h)
            } else {
                Self::pane(pane, w, size)
            });
        }
        let (w, h) = if way == Way::Row {
            (w.max(2 * count - 1), h)
        } else {
            (w, h.max(2 * count - 1 + named))
        };
        Self {
            kind: Kind::Group(way, cells),
            x: 0,
            y: 0,
            w,
            h,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn main(
        way: Way,
        panes: &[u32],
        w: usize,
        h: usize,
        main: usize,
        other: usize,
        mirrored: bool,
        names: Names,
    ) -> Self {
        let total = if way == Way::Row { w } else { h }.max(3);
        let room = total - 1;
        let main = if main + 1 >= room {
            room - 1
        } else if other > 0 && main + other < room {
            room - other
        } else {
            main.max(1)
        };
        let rest = room - main;
        let (count, cross) = (
            panes.len() - 1,
            if way == Way::Row {
                Way::Column
            } else {
                Way::Row
            },
        );
        let (first, others) = match way {
            Way::Row => (Self::pane(panes[0], main, h), (rest, h)),
            Way::Column => (Self::pane(panes[0], w, main), (w, rest)),
        };
        let second = if count == 1 {
            Self::pane(panes[1], others.0, others.1)
        } else {
            Self::even(cross, &panes[1..], others.0, others.1, names)
        };
        let (w, h) = if way == Way::Row {
            (total, h.max(second.h))
        } else {
            (w.max(second.w), total)
        };
        Self {
            kind: Kind::Group(
                way,
                if mirrored {
                    vec![second, first]
                } else {
                    vec![first, second]
                },
            ),
            x: 0,
            y: 0,
            w,
            h,
        }
    }

    /// A row for names on the borders takes no part in it.
    fn tiled(panes: &[u32], w: usize, h: usize) -> Self {
        let count = panes.len();
        let (mut rows, mut columns) = (1, 1);
        while rows * columns < count {
            rows += 1;
            if rows * columns < count {
                columns += 1;
            }
        }
        let width = (w.saturating_sub(columns - 1) / columns).max(1);
        let height = (h.saturating_sub(rows - 1) / rows).max(1);
        let (all_w, all_h) = (
            w.max(width * columns + columns - 1),
            h.max(height * rows + rows - 1),
        );
        let mut cells = Vec::new();
        let mut top = 0;
        for (at, row) in panes.chunks(columns).enumerate() {
            let tall = if at + 1 == rows { all_h - top } else { height };
            top += tall + 1;
            let last = row.len() - 1;
            let mut inside: Vec<Self> = row
                .iter()
                .map(|&pane| Self::pane(pane, width, tall))
                .collect();
            inside[last].w = all_w - last * (width + 1);
            cells.push(if last == 0 {
                inside.remove(0)
            } else {
                Self {
                    kind: Kind::Group(Way::Row, inside),
                    x: 0,
                    y: 0,
                    w: all_w,
                    h: tall,
                }
            });
        }
        if cells.len() == 1 {
            return cells.remove(0);
        }
        Self {
            kind: Kind::Group(Way::Column, cells),
            x: 0,
            y: 0,
            w: all_w,
            h: all_h,
        }
    }

    /// The layout as text, with a checksum before it.
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        format!("{:04x},{out}", checksum(&out))
    }

    fn write(&self, out: &mut String) {
        let _ = write!(out, "{}x{},{},{}", self.w, self.h, self.x, self.y);
        let (way, cells) = match &self.kind {
            Kind::Pane(id) => {
                let _ = write!(out, ",{id}");
                return;
            }
            Kind::Group(way, cells) => (way, cells),
        };
        let (open, close) = if *way == Way::Row {
            ('{', '}')
        } else {
            ('[', ']')
        };
        out.push(open);
        for (at, cell) in cells.iter().enumerate() {
            if at > 0 {
                out.push(',');
            }
            cell.write(out);
        }
        out.push(close);
    }

    /// Read a layout from text. The numbers of the panes in it do not count.
    pub fn parse(text: &str) -> Option<Self> {
        let (sum, rest) = text.split_once(',')?;
        if u16::from_str_radix(sum, 16)
            .ok()
            .filter(|_| sum.len() == 4)?
            != checksum(rest)
        {
            return None;
        }
        let mut at = rest;
        let mut cell = parse(&mut at)?;
        if !at.is_empty() || !cell.is_sound() {
            return None;
        }
        cell.place(0, 0);
        Some(cell)
    }

    fn is_sound(&self) -> bool {
        let Kind::Group(way, cells) = &self.kind else {
            return true;
        };
        let total: usize =
            cells.iter().map(|cell| cell.size(*way)).sum::<usize>() + cells.len() - 1;
        let cross = if *way == Way::Row {
            Way::Column
        } else {
            Way::Row
        };
        total == self.size(*way)
            && cells
                .iter()
                .all(|cell| cell.size(cross) == self.size(cross) && cell.is_sound())
    }
}

fn checksum(text: &str) -> u16 {
    text.bytes().fold(0u16, |sum, byte| {
        sum.rotate_right(1).wrapping_add(byte.into())
    })
}

fn number(at: &mut &str) -> Option<usize> {
    let end = at.find(|c: char| !c.is_ascii_digit()).unwrap_or(at.len());
    let (digits, rest) = at.split_at(end);
    *at = rest;
    digits.parse().ok().filter(|&n| n <= 10_000)
}

fn parse(at: &mut &str) -> Option<Cell> {
    let skip = |at: &mut &str, c: char| {
        *at = at.strip_prefix(c)?;
        Some(())
    };
    let w = number(at)?;
    skip(at, 'x')?;
    let h = number(at)?;
    skip(at, ',')?;
    let x = number(at)?;
    skip(at, ',')?;
    let y = number(at)?;
    if w == 0 || h == 0 {
        return None;
    }
    let (way, close) = match at.chars().next() {
        Some('{') => (Way::Row, '}'),
        Some('[') => (Way::Column, ']'),
        // A comma comes before the number of a pane, or before the next cell.
        Some(',') => {
            let digits = at[1..].trim_start_matches(|c: char| c.is_ascii_digit());
            if !digits.starts_with('x') {
                *at = digits;
            }
            return Some(Cell {
                kind: Kind::Pane(0),
                x,
                y,
                w,
                h,
            });
        }
        _ => {
            return Some(Cell {
                kind: Kind::Pane(0),
                x,
                y,
                w,
                h,
            })
        }
    };
    *at = &at[1..];
    let mut cells = vec![parse(at)?];
    while at.starts_with(',') {
        *at = &at[1..];
        cells.push(parse(at)?);
    }
    skip(at, close)?;
    if cells.len() < 2 {
        return None;
    }
    Some(Cell {
        kind: Kind::Group(way, cells),
        x,
        y,
        w,
        h,
    })
}
