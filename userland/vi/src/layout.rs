//! Where the windows are, and how they share the screen: Vim's reference manual, windows.txt.
//! Their sizes are measured from Vim (tests/windows.py). A size here counts the status line
//! below a window and the separator to its right, so that the sizes of the parts of a frame
//! add up to its own.

/// The least size of a window: one row or one column of text.
const LEAST: usize = 2;

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Window(usize),
    /// Side by side, or one above the other.
    Row(Vec<Frame>),
    Column(Vec<Frame>),
}

#[derive(Clone, Debug, PartialEq)]
struct Frame {
    height: usize,
    width: usize,
    kind: Kind,
    /// Whether a window keeps its height and its width where others get equal ones, as
    /// winfixheight and winfixwidth say.
    fixed: [bool; 2],
}

/// Where one window is on the screen, from 0, and the rows and columns of its text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub id: usize,
    pub row: usize,
    pub col: usize,
    pub height: usize,
    pub width: usize,
    /// Whether it has a status line below it.
    pub status: bool,
    /// Whether the row above it has its menus.
    pub bar: bool,
    /// Whether that goes on to the one of the next window at the right.
    pub joined: bool,
}

/// How a window is split.
#[derive(Clone, Copy, Debug, Default)]
pub struct Split {
    /// Side by side.
    pub across: bool,
    /// The new window comes below the old one, or to its right.
    pub after: bool,
    /// The rows or columns of the new window.
    pub size: Option<usize>,
    /// The option equalalways.
    pub equal: bool,
    /// How many rows of the old window are for its menus.
    pub bar: usize,
    /// The least rows and columns of the current window, as winheight and winwidth say.
    pub least: [usize; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left,
    Down,
    Up,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    root: Frame,
}

impl Frame {
    fn window(id: usize) -> Self {
        Self {
            height: 0,
            width: 0,
            kind: Kind::Window(id),
            fixed: [false; 2],
        }
    }
    fn size(&self, across: bool) -> usize {
        if across {
            self.width
        } else {
            self.height
        }
    }
    fn parts(&self) -> &[Frame] {
        match &self.kind {
            Kind::Window(_) => &[],
            Kind::Row(parts) | Kind::Column(parts) => parts,
        }
    }
    fn parts_mut(&mut self) -> &mut [Frame] {
        match &mut self.kind {
            Kind::Window(_) => &mut [],
            Kind::Row(parts) | Kind::Column(parts) => parts,
        }
    }
    /// Whether its parts are one after the other in this direction.
    fn is_along(&self, across: bool) -> bool {
        match self.kind {
            Kind::Window(_) => false,
            Kind::Row(_) => across,
            Kind::Column(_) => !across,
        }
    }
    fn holds(&self, id: usize) -> bool {
        match &self.kind {
            Kind::Window(own) => *own == id,
            _ => self.parts().iter().any(|part| part.holds(id)),
        }
    }
    /// The parts of the frame that a window is directly in.
    fn around(&mut self, id: usize) -> Option<&mut [Frame]> {
        let parts = self.parts_mut();
        if parts.iter().any(|part| part.kind == Kind::Window(id)) {
            return Some(parts);
        }
        parts.iter_mut().find_map(|part| part.around(id))
    }
    /// Whether a window is in a row, and not in a column.
    fn is_across(&self, id: usize) -> bool {
        let part = self.parts().iter().find(|part| part.holds(id));
        match part {
            Some(part) if part.parts().is_empty() => self.is_along(true),
            Some(part) => part.is_across(id),
            None => false,
        }
    }
    fn first(&self) -> usize {
        match &self.kind {
            Kind::Window(id) => *id,
            _ => self.parts()[0].first(),
        }
    }
    fn nest(&self, first: usize) -> bu_lines::Nest {
        let parts = || self.parts().iter().map(|part| part.nest(first)).collect();
        match &self.kind {
            Kind::Window(id) => bu_lines::Nest::Window(first + id),
            Kind::Row(_) => bu_lines::Nest::Row(parts()),
            Kind::Column(_) => bu_lines::Nest::Column(parts()),
        }
    }
    fn ids(&self, all: &mut Vec<usize>) {
        match &self.kind {
            Kind::Window(id) => all.push(*id),
            _ => self.parts().iter().for_each(|part| part.ids(all)),
        }
    }
    /// How many windows it has one after the other in a direction, at most.
    fn count(&self, across: bool) -> usize {
        let counts = self.parts().iter().map(|part| part.count(across));
        match self.kind {
            Kind::Window(_) => 1,
            _ if self.is_along(across) => counts.sum(),
            _ => counts.max().unwrap_or(1),
        }
    }
    fn least(&self, across: bool) -> usize {
        self.count(across) * LEAST
    }
    /// Whether it keeps its size: a row does if all of its windows keep their width, and a
    /// column if one of them does.
    fn is_fixed(&self, across: bool) -> bool {
        let mut parts = self.parts().iter();
        match self.kind {
            Kind::Window(_) => self.fixed[usize::from(across)],
            _ if self.is_along(across) => parts.all(|part| part.is_fixed(across)),
            _ => parts.any(|part| part.is_fixed(across)),
        }
    }
    /// What a window keeps.
    fn keeps(&self, id: usize) -> [bool; 2] {
        match self.kind {
            Kind::Window(own) if own == id => self.fixed,
            _ => {
                let part = self.parts().iter().find(|part| part.holds(id));
                part.map_or([false; 2], |part| part.keeps(id))
            }
        }
    }
    /// The size of its parts that keep theirs, and how many windows the others have.
    fn loose(&self, across: bool) -> (usize, usize) {
        let (kept, free): (Vec<_>, _) = self.parts().iter().partition(|p| p.is_fixed(across));
        let count = free.iter().map(|part: &&Self| part.count(across));
        (kept.iter().map(|part| part.size(across)).sum(), count.sum())
    }
    fn set_fixed(&mut self, keeps: &impl Fn(usize) -> [bool; 2]) {
        if let Kind::Window(id) = self.kind {
            self.fixed = keeps(id);
        }
        for part in self.parts_mut() {
            part.set_fixed(keeps);
        }
    }

    /// Give it a size. What changes goes to its last parts, as far as they have it.
    fn set(&mut self, across: bool, size: usize) {
        self.stretch(across, size, false);
    }
    /// The same from the first part on, if `first` is set.
    fn stretch(&mut self, across: bool, size: usize, first: bool) {
        let along = self.is_along(across);
        let old = self.size(across);
        if across {
            self.width = size;
        } else {
            self.height = size;
        }
        if !along {
            for part in self.parts_mut() {
                part.stretch(across, size, first);
            }
            return;
        }
        let count = self.parts().len();
        let parts = self.parts_mut();
        let mut less = old.saturating_sub(size);
        // Those that keep their size come last.
        let mut order: Vec<_> = (0..count).collect();
        if !first {
            order.reverse();
        }
        order.sort_by_key(|&at| parts[at].is_fixed(across));
        if size > old {
            let part = &mut parts[order[0]];
            part.stretch(across, part.size(across) + size - old, first);
        }
        for at in order {
            let part = &mut parts[at];
            let own = part.size(across);
            let taken = less.min(own.saturating_sub(part.least(across)));
            if taken > 0 {
                part.stretch(across, own - taken, first);
                less -= taken;
            }
        }
    }

    /// The size that a frame needs, at least, so that one of its windows has some size.
    fn needed(&self, id: usize, across: bool, size: usize) -> usize {
        let Some(part) = self.parts().iter().find(|part| part.holds(id)) else {
            return size;
        };
        let wanted = part.needed(id, across, size);
        if !self.is_along(across) {
            // Those beside it can need more.
            return wanted.max(self.least(across));
        }
        let rest = self.least(across) - part.least(across);
        self.size(across).max(wanted + rest)
    }

    /// Give one of its windows a size.
    fn resize(&mut self, id: usize, across: bool, size: usize) {
        let own = self.size(across);
        let along = self.is_along(across);
        let least = self.least(across);
        let Some(at) = self.parts().iter().position(|part| part.holds(id)) else {
            return;
        };
        let parts = self.parts_mut();
        if !along {
            return parts[at].resize(id, across, size);
        }
        let rest = least - parts[at].least(across);
        let new = parts[at].needed(id, across, size).min(own - rest);
        let old = parts[at].size(across);
        if new < old {
            // What is left goes to the next one.
            let others = || (at + 1..parts.len()).chain((0..at).rev());
            let free = others().find(|&other| !parts[other].is_fixed(across));
            let to = free.or_else(|| others().next()).unwrap_or(at);
            if to != at {
                parts[at].set(across, new);
                let grown = parts[to].size(across) + old - new;
                parts[to].set(across, grown);
            }
        } else {
            let mut more = new - old;
            let mut order: Vec<_> = (at + 1..parts.len()).chain((0..at).rev()).collect();
            order.sort_by_key(|&other| parts[other].is_fixed(across));
            for other in order {
                let has = parts[other].size(across);
                let taken = more.min(has - parts[other].least(across));
                if taken > 0 {
                    parts[other].set(across, has - taken);
                    more -= taken;
                }
            }
            parts[at].set(across, new);
        }
        parts[at].resize(id, across, size);
    }

    /// Move the line after one of its windows. Returns whether that line is within the frame.
    fn pull(&mut self, id: usize, across: bool, by: isize) -> bool {
        let along = self.is_along(across);
        let parts = self.parts_mut();
        let Some(at) = parts.iter().position(|part| part.holds(id)) else {
            return false;
        };
        if parts[at].pull(id, across, by) {
            return true;
        }
        if !along || at + 1 == parts.len() {
            return false;
        }
        let (grows, order): (_, Vec<_>) = match by > 0 {
            true => (at, (at + 1..parts.len()).collect()),
            false => (at + 1, (0..=at).rev().collect()),
        };
        let mut left = by.unsigned_abs();
        for other in order {
            let has = parts[other].size(across);
            let taken = left.min(has - parts[other].least(across));
            if taken > 0 {
                // It loses them on the side where the line is.
                parts[other].stretch(across, has - taken, by > 0);
                left -= taken;
            }
        }
        let size = parts[grows].size(across) + by.unsigned_abs() - left;
        parts[grows].stretch(across, size, by < 0);
        true
    }

    /// Share the size of a frame among its windows. The current one gets what does not
    /// divide, and at least `least`.
    fn equalize(&mut self, across: bool, current: usize, least: usize, all: bool) {
        self.share(across, (current, true), least, all);
    }
    /// The same, where the current window is one that is not there any more.
    fn share(&mut self, across: bool, (current, there): (usize, bool), least: usize, all: bool) {
        let size = self.size(across);
        if !self.is_along(across) {
            for part in self.parts_mut() {
                // Measured: what has its size and not the current window stays as it is.
                let all = all || part.size(across) != size;
                if all || part.holds(current) {
                    part.set(across, size);
                    part.share(across, (current, there), least, all);
                }
            }
            return;
        }
        let count = |parts: &[Self]| parts.iter().map(|part| part.count(across)).sum::<usize>();
        let loose = |part: &&Self| !part.is_fixed(across);
        let all_count = count(self.parts());
        let free: Vec<_> = self.parts().iter().filter(loose).cloned().collect();
        let own = |part: &Self| part.size(across);
        let kept: usize = size - free.iter().map(own).sum::<usize>().min(size);
        // Those that keep their size do so while the others have room.
        let keeps = !free.is_empty() && kept + count(&free) * LEAST <= size;
        let (count, size) = match keeps {
            true => (count(&free), size - kept),
            false if free.is_empty() => return,
            false => (all_count, size),
        };
        let mut left = count;
        let mut rest = size;
        let own = match (size - count) / count {
            text if text <= least => least,
            _ => (size - count).div_ceil(count),
        };
        let holds = there
            && match keeps {
                true => free.iter().any(|part| part.holds(current)),
                false => self.holds(current),
            };
        let own = match holds {
            true => (own + 1).min(size - (count - 1) * LEAST),
            false => 0,
        };
        rest -= own;
        left -= usize::from(holds);
        for part in self.parts_mut() {
            if keeps && part.is_fixed(across) {
                continue;
            }
            let is_current = part.holds(current);
            let n = part.count(across) - usize::from(is_current && there);
            let share = match n {
                0 => 0,
                n if n == left => rest,
                n => (rest * n + left / 2) / left,
            };
            rest -= share;
            left -= n;
            let share = share + if is_current { own } else { 0 };
            let all = all || part.size(across) != share;
            if all || is_current {
                part.set(across, share);
                part.share(across, (current, there), least, all);
            }
        }
    }

    /// Take a window out. Returns where to go, or nothing if it is the whole frame.
    fn remove(&mut self, id: usize, before: [bool; 2]) -> Option<usize> {
        let at = self.parts().iter().position(|part| part.holds(id))?;
        if let Kind::Window(_) = self.parts()[at].kind {
            let across = self.is_along(true);
            let (Kind::Row(parts) | Kind::Column(parts)) = &mut self.kind else {
                return None;
            };
            let gone = parts.remove(at);
            let (up, down) = (at.max(1) - 1, at.min(parts.len() - 1));
            let (to, other) = match before[usize::from(across)] {
                true => (up, down),
                false => (down, up),
            };
            // One that keeps its size does not get the room, if another one can.
            let free = |at: usize| !parts[at].is_fixed(across);
            let nearest = (0..parts.len()).filter(|&at| free(at));
            let to = match free(to) {
                true => to,
                false if free(other) => other,
                false => nearest.min_by_key(|&own| own.abs_diff(to)).unwrap_or(to),
            };
            let size = parts[to].size(across) + gone.size(across);
            parts[to].stretch(across, size, to >= at);
            let next = parts[to].first();
            self.simplify();
            return Some(next);
        }
        let next = self.parts_mut()[at].remove(id, before);
        self.simplify();
        next
    }

    /// A frame with one part is that part, and one inside another of its kind is part of it.
    fn simplify(&mut self) {
        if self.parts().len() == 1 {
            let only = self.parts_mut()[0].clone();
            *self = only;
        }
        let across = self.is_along(true);
        let (Kind::Row(parts) | Kind::Column(parts)) = &mut self.kind else {
            return;
        };
        if let Some(at) = parts.iter().position(|part| part.is_along(across)) {
            let inner = parts[at].parts().to_vec();
            parts.splice(at..=at, inner);
        }
    }

    /// Put a frame before or after a window.
    fn insert(&mut self, id: usize, new: Frame, how: Split) {
        let along = self.is_along(how.across);
        let at = self.parts().iter().position(|part| part.holds(id));
        let place = match at {
            Some(at) if along && matches!(self.parts()[at].kind, Kind::Window(_)) => at,
            Some(at) => return self.parts_mut()[at].insert(id, new, how),
            None => {
                let own = self.clone();
                self.kind = match how.across {
                    true => Kind::Row(vec![own]),
                    false => Kind::Column(vec![own]),
                };
                0
            }
        };
        let (Kind::Row(parts) | Kind::Column(parts)) = &mut self.kind else {
            return;
        };
        let old = &mut parts[place];
        let mut new = new;
        let size = old.size(how.across);
        let wanted = new.size(how.across);
        new.set(!how.across, old.size(!how.across));
        old.set(how.across, size - wanted);
        parts.insert(place + usize::from(how.after), new);
    }

    /// Where the windows are, each with its status line and the column beside it.
    fn places(&self, row: usize, col: usize, joined: bool, all: &mut Vec<Place>) {
        if let Kind::Window(id) = self.kind {
            all.push(Place {
                id,
                row,
                col,
                height: self.height,
                width: self.width,
                status: true,
                bar: false,
                joined,
            });
        }
        let (mut row, mut col) = (row, col);
        let across = self.is_along(true);
        for (i, part) in self.parts().iter().enumerate() {
            let last = i + 1 == self.parts().len();
            let joined = if last { joined } else { across };
            part.places(row, col, joined, all);
            match across {
                true => col += part.width,
                false => row += part.height,
            }
        }
    }
}

impl Layout {
    /// One window on a screen of some rows and columns for windows and their status lines.
    pub fn new(id: usize, rows: usize, cols: usize) -> Self {
        let mut root = Frame::window(id);
        (root.height, root.width) = (rows, cols + 1);
        Self { root }
    }

    /// Some windows side by side, or one above the other. Their sizes are not set yet.
    pub fn line(ids: &[usize], across: bool, rows: usize, cols: usize) -> Self {
        let mut layout = Self::new(ids[0], rows, cols);
        let parts = ids.iter().map(|&id| Frame::window(id)).collect();
        layout.root.kind = match across {
            true => Kind::Row(parts),
            false => Kind::Column(parts),
        };
        layout
    }

    /// Say which windows keep their height, and which their width.
    pub fn set_fixed(&mut self, keeps: impl Fn(usize) -> [bool; 2]) {
        self.root.set_fixed(&keeps);
    }
    /// How the windows share the screen, whose identities count from `first`.
    pub fn nest(&self, first: usize) -> bu_lines::Nest {
        self.root.nest(first)
    }

    pub fn ids(&self) -> Vec<usize> {
        let mut all = Vec::new();
        self.root.ids(&mut all);
        all
    }

    /// Where the windows are, in the order that Ctrl-W w has. `last` tells which kind of
    /// status line the last window has: the value of laststatus.
    pub fn places(&self, last: usize) -> Vec<Place> {
        let mut all = self.frames();
        let shown = last == 2 || last == 1 && all.len() > 1;
        for place in &mut all {
            place.status = shown || place.row + place.height < self.root.height;
            place.height -= usize::from(place.status);
            place.width -= 1;
        }
        all
    }

    fn frames(&self) -> Vec<Place> {
        let mut all = Vec::new();
        self.root.places(0, 0, false, &mut all);
        all
    }

    /// The rows of a window and its status line, or its columns and the one after them.
    pub fn size(&self, id: usize, across: bool) -> usize {
        let all = self.frames();
        let own = all.iter().find(|place| place.id == id);
        own.map_or(0, |place| if across { place.width } else { place.height })
    }

    /// Make room for a new window next to another, if there is any. Returns the rows or
    /// columns that it had before all windows of its column or row got their shares.
    pub fn split(&mut self, id: usize, new: usize, how: Split) -> Option<usize> {
        let across = how.across;
        let old = self.size(id, across);
        let wanted = how.size.map(|size| size.max(1) + 1);
        let needed = wanted.unwrap_or(LEAST) + LEAST;
        if !how.equal && old < 2 * LEAST {
            return None;
        }
        let before = self.clone();
        let forced = old < needed;
        if forced {
            self.root.resize(id, across, needed);
        }
        let old = self.size(id, across);
        if old < 2 * LEAST {
            *self = before;
            return None;
        }
        let share = match wanted {
            Some(wanted) => wanted.min(old - LEAST),
            None => old - (old - 2 - how.bar) / 2 - 1 - how.bar,
        };
        if self.root.keeps(id)[usize::from(across)] {
            // The others give the room for the new one, as far as they have it.
            self.root.resize(id, across, old + share);
        }
        let mut frame = Frame::window(new);
        match across {
            true => frame.width = share,
            false => frame.height = share,
        }
        self.root.insert(id, frame, how);
        // Measured: next to windows that are not larger nothing changes.
        let siblings = self.root.around(new).unwrap_or_default();
        let least = share.min(old - share);
        let larger = |part: &Frame| match part.kind {
            Kind::Window(own) => own != new && own != id && part.size(across) > least,
            _ => false,
        };
        let uneven = siblings.len() == 2 && how.bar == 0 || siblings.iter().any(larger);
        if how.equal && (forced || wanted.is_none() && uneven) {
            self.equalize(new, Some(across), how.least);
            if let Some(wanted) = wanted.filter(|&wanted| wanted > self.size(new, across)) {
                self.root.resize(new, across, wanted);
            }
        }
        Some(share - 1)
    }

    /// Whether a window is in a row of windows.
    pub fn is_across(&self, id: usize) -> bool {
        self.root.is_across(id)
    }

    pub fn equalize(&mut self, current: usize, across: Option<bool>, least: [usize; 2]) {
        let all = across.is_none();
        if across != Some(true) {
            self.root.equalize(false, current, least[0], all);
        }
        if across != Some(false) {
            self.root.equalize(true, current, least[1], all);
        }
    }

    /// Take a window away. Its room goes to the next one, or to the one before it if that is
    /// where a new one would have come from. Returns the window to go to.
    pub fn close(
        &mut self,
        id: usize,
        before: [bool; 2],
        equal: bool,
        least: [usize; 2],
    ) -> Option<usize> {
        let across = self.root.is_across(id);
        let next = self.root.remove(id, before)?;
        if equal {
            let own = least[usize::from(across)];
            self.root.equalize(across, next, own, true);
        }
        Some(next)
    }

    /// The window that is next to another, seen from a place in it.
    pub fn neighbor(&self, id: usize, side: Side, (row, col): (usize, usize)) -> Option<usize> {
        let all = self.frames();
        let own = *all.iter().find(|place| place.id == id)?;
        let (row, col) = (own.row + row, own.col + col);
        let (row, col) = match side {
            Side::Left => (row, own.col.checked_sub(1)?),
            Side::Right => (row, own.col + own.width),
            Side::Up => (own.row.checked_sub(1)?, col),
            Side::Down => (own.row + own.height, col),
        };
        let has = |place: &&Place| {
            (place.row..place.row + place.height).contains(&row)
                && (place.col..place.col + place.width).contains(&col)
        };
        all.iter().find(has).map(|place| place.id)
    }

    /// Exchange a window with another of its row or column: the one of that number, or the
    /// next one, or the one before the last one. Returns the other.
    pub fn exchange(&mut self, id: usize, count: Option<usize>) -> Option<usize> {
        let parts = self.root.around(id)?;
        let at = parts
            .iter()
            .position(|part| part.kind == Kind::Window(id))?;
        let to = match count {
            Some(count) => count.clamp(1, parts.len()) - 1,
            None if at + 1 < parts.len() => at + 1,
            None => at.checked_sub(1)?,
        };
        let Kind::Window(other) = parts[to].kind else {
            return None;
        };
        parts.swap(at, to);
        (at != to).then_some(other)
    }

    /// Rotate the windows of a row or column. Fails if one of them is split.
    pub fn rotate(&mut self, id: usize, back: bool) -> bool {
        let Some(parts) = self.root.around(id) else {
            return false;
        };
        if parts
            .iter()
            .any(|part| !matches!(part.kind, Kind::Window(_)))
        {
            return false;
        }
        match back {
            true => parts.rotate_left(1),
            false => parts.rotate_right(1),
        }
        true
    }

    /// Put a window at a side of the screen, as wide or as high as that is. Returns whether
    /// there is room for it.
    pub fn shift(
        &mut self,
        id: usize,
        side: Side,
        equal: bool,
        least: [usize; 2],
        after: [bool; 2],
    ) -> bool {
        let height = self.size(id, false);
        let fixed = self.root.keeps(id);
        let from = self.root.is_across(id);
        let before = self.clone();
        let Some(next) = self.root.remove(id, after) else {
            return true;
        };
        let across = matches!(side, Side::Left | Side::Right);
        if self.root.size(across) < self.root.least(across) + LEAST {
            *self = before;
            return false;
        }
        // Measured: one that keeps its width gets half of the one that was at that side.
        let edge = match self.root.is_along(across) {
            true if matches!(side, Side::Right | Side::Down) => self.root.parts().last(),
            true => self.root.parts().first(),
            false => None,
        };
        let edge = edge.unwrap_or(&self.root).size(across);
        // Measured: this makes windows equal also without equalalways.
        let own = |across| least[usize::from(across)];
        self.root.share(from, (next, false), own(from), true);
        let last = matches!(side, Side::Right | Side::Down);
        let size = self.root.size(across);
        let wanted = match across {
            true if fixed[1] => (edge - (edge.max(2) - 2) / 2 - 1).max(LEAST),
            true => size - (size - 2) / 2 - 1,
            false => height.min(size - self.root.least(false)),
        };
        // Windows that keep their size do so also here.
        let wanted = match self.root.loose(across) {
            (kept, free) if kept > 0 && free > 0 && self.root.is_along(across) => wanted
                .min(size.saturating_sub(kept + free * LEAST))
                .max(LEAST),
            _ => wanted,
        };
        self.wall(id, across, last, wanted);
        self.root.set_fixed(&|window| match window == id {
            true => fixed,
            false => before.root.keeps(window),
        });
        self.root.equalize(across, id, own(across), true);
        if !equal && !across {
            self.root.resize(id, false, height);
        }
        true
    }

    /// Make a new window at a side of the screen, like split.
    pub fn split_edge(&mut self, new: usize, how: Split) -> Option<usize> {
        let size = self.root.size(how.across);
        let most = size.saturating_sub(self.root.least(how.across));
        if most < LEAST {
            return None;
        }
        let wanted = match how.size {
            Some(size) => size.max(1) + 1,
            None => size - (size - 2) / 2 - 1,
        };
        let share = wanted.clamp(LEAST, most);
        self.wall(new, how.across, how.after, share);
        if how.equal && how.size.is_none() {
            let least = how.least[usize::from(how.across)];
            self.root.equalize(how.across, new, least, true);
        }
        Some(share - 1)
    }

    /// Put a window at a side of the screen, next to all the others.
    fn wall(&mut self, id: usize, across: bool, last: bool, wanted: usize) {
        let size = self.root.size(across);
        let mut frame = Frame::window(id);
        frame.set(!across, self.root.size(!across));
        frame.set(across, wanted);
        self.root.set(across, size - wanted);
        if !self.root.is_along(across) {
            let own = self.root.clone();
            self.root.kind = match across {
                true => Kind::Row(vec![own]),
                false => Kind::Column(vec![own]),
            };
        }
        if let Kind::Row(parts) | Kind::Column(parts) = &mut self.root.kind {
            parts.insert(if last { parts.len() } else { 0 }, frame);
        }
        match across {
            true => self.root.width = size,
            false => self.root.height = size,
        }
    }

    /// The rows of all windows together, with their status lines.
    pub fn whole_height(&self) -> usize {
        self.root.size(false)
    }
    /// Give a window some rows or columns of text, as far as the others can spare them.
    pub fn resize(&mut self, id: usize, across: bool, size: usize) {
        self.root.resize(id, across, size.max(1) + 1);
    }

    /// Move the line below a window, or the one beside it, by some rows or columns. The windows
    /// on the side to which it goes get smaller, the nearest one first.
    pub fn pull(&mut self, id: usize, across: bool, by: isize) {
        if !self.root.pull(id, across, by) && by > 0 {
            // Measured: the last one has no line there, and grows on its other side.
            let size = self.size(id, across);
            if size > 0 {
                self.resize(id, across, size - 1 + by.unsigned_abs());
            }
        }
    }

    /// The rows that the windows need.
    pub fn least(&self) -> usize {
        self.root.least(false)
    }

    /// Fit the windows on a screen of another size. Returns whether they do, and otherwise
    /// they stay as they are.
    pub fn fit(&mut self, rows: usize, cols: usize) -> bool {
        let fits = rows >= self.root.least(false) && cols + 1 >= self.root.least(true);
        if fits {
            self.root.set(false, rows);
            self.root.set(true, cols + 1);
        }
        fits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every line of tests/windows.tsv, which tests/windows.py records from Vim.
    #[test]
    fn windows_match_vim() {
        let path = std::env::var("VI_WINDOWS")
            .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/tests/windows.tsv").into());
        let table = std::fs::read_to_string(path).unwrap();
        let (mut total, mut wrong) = (0, 0);
        for case in table.split("= ").filter(|case| !case.is_empty()) {
            total += 1;
            let mut lines = case.lines();
            let head = lines.next().unwrap();
            let mut fields = head.split(' ');
            let mut size = || fields.next().unwrap().parse::<usize>().unwrap();
            let (rows, cols) = (size(), size());
            let mut screen = Windows::new(rows, cols, head);
            for line in lines {
                let (step, wanted) = line.split_once('\t').unwrap();
                screen.run(step);
                let got = screen.look();
                if got != wanted {
                    wrong += 1;
                    bu_sys::println!("= {case}\t{step}\ngot\t{got}\nnot\t{wanted}\n");
                    break;
                }
            }
        }
        assert_eq!(wrong, 0, "of {total} cases");
    }

    #[test]
    fn a_window_leaves_those_beside_it_the_room_they_need() {
        let mut layout = Layout::new(1, 22, 40);
        for (id, across) in [(1, false), (2, true), (3, false)] {
            let (after, equal, size, least) = (true, true, None, [1, 1]);
            let how = Split {
                across,
                after,
                size,
                equal,
                least,
                bar: 0,
            };
            layout.split(id, id + 1, how).unwrap();
        }
        // Measured.
        layout.resize(2, false, 1);
        assert_eq!([1, 2, 3, 4].map(|id| layout.size(id, false)), [18, 4, 2, 2]);
    }

    #[test]
    fn a_pulled_line_takes_rows_from_the_nearest_window_first() {
        let mut layout = Layout::new(0, 23, 80);
        let below = || Split {
            across: false,
            after: true,
            size: None,
            equal: true,
            bar: 0,
            least: [1, 1],
        };
        layout.split(0, 1, below()).unwrap();
        layout.split(1, 2, below()).unwrap();
        let sizes = |layout: &Layout| [0, 1, 2].map(|id| layout.size(id, false));
        let before = sizes(&layout);
        layout.pull(0, false, 1);
        assert_eq!(sizes(&layout), [before[0] + 1, before[1] - 1, before[2]]);
        layout.pull(0, false, 100);
        // The rows of the status lines count.
        let rest = before.iter().sum::<usize>() - 4;
        assert_eq!(sizes(&layout), [rest, 2, 2]);
        layout.pull(1, false, -100);
        assert_eq!(sizes(&layout), [2, 2, rest]);
    }

    struct Windows {
        layout: Layout,
        current: usize,
        before: usize,
        made: usize,
        equal: bool,
        after: [bool; 2],
        last: usize,
        fixed: std::collections::BTreeMap<usize, [bool; 2]>,
    }

    impl Windows {
        fn new(rows: usize, cols: usize, head: &str) -> Self {
            Self {
                layout: Layout::new(0, rows - 1, cols),
                current: 0,
                before: 0,
                made: 0,
                equal: !head.contains("noequalalways"),
                after: [head.contains("splitbelow"), head.contains("splitright")],
                last: if head.contains("laststatus=2") { 2 } else { 1 },
                fixed: Default::default(),
            }
        }
        fn look(&self) -> String {
            let name = |id: usize| char::from(b'a' + id as u8);
            let show = |place: Place| {
                let mark = if place.id == self.current { "*" } else { "" };
                format!(
                    "{}{mark}{}x{}+{}+{}",
                    name(place.id),
                    place.height,
                    place.width,
                    place.row + 1,
                    place.col + 1
                )
            };
            let all = self.layout.places(self.last).into_iter().map(show);
            all.collect::<Vec<_>>().join(" ")
        }
        fn go(&mut self, id: usize) {
            if id != self.current {
                self.before = self.current;
                self.current = id;
                self.widen();
            }
        }
        fn widen(&mut self) {
            if self.layout.size(self.current, true) < 21 {
                self.layout.resize(self.current, true, 20);
            }
        }
        fn run(&mut self, step: &str) {
            let fixed = &self.fixed;
            self.layout
                .set_fixed(|id| fixed.get(&id).copied().unwrap_or_default());
            if let Some(option) = step.strip_prefix(":setl_") {
                let own = self.fixed.entry(self.current).or_default();
                own[usize::from(option.ends_with("wfw"))] = !option.starts_with("no");
                return;
            }
            if let Some(command) = step.strip_prefix(':') {
                if command == "close" {
                    let ids = self.layout.ids();
                    if ids.len() == 1 {
                        return;
                    }
                    let gone = self.current;
                    let next = self.layout.close(gone, self.after, self.equal, [1, 20]);
                    self.current = next.unwrap();
                    self.widen();
                    return;
                }
                let digits = command.trim_end_matches(|c: char| c.is_ascii_alphabetic());
                let across = command.ends_with("vs");
                let how = Split {
                    across,
                    after: self.after[usize::from(across)],
                    size: digits.parse().ok(),
                    equal: self.equal,
                    bar: 0,
                    least: [1, 20],
                };
                if self
                    .layout
                    .split(self.current, self.made + 1, how)
                    .is_some()
                {
                    self.made += 1;
                    self.go(self.made);
                }
                return;
            }
            let digits: String = step.chars().take_while(char::is_ascii_digit).collect();
            let count: Option<usize> = digits.parse().ok();
            let n = count.unwrap_or(1);
            let size = |across| self.layout.size(self.current, across) - 1;
            match step.as_bytes()[digits.len()] {
                b'+' => self.layout.resize(self.current, false, size(false) + n),
                b'-' => self
                    .layout
                    .resize(self.current, false, size(false).saturating_sub(n)),
                b'>' => self.layout.resize(self.current, true, size(true) + n),
                b'<' => self
                    .layout
                    .resize(self.current, true, size(true).saturating_sub(n)),
                b'_' => self
                    .layout
                    .resize(self.current, false, count.unwrap_or(9999)),
                b'|' => self
                    .layout
                    .resize(self.current, true, count.unwrap_or(9999)),
                b'=' => self.layout.equalize(self.current, None, [1, 20]),
                key @ (b'x' | b'r' | b'R') => {
                    if key != b'x' {
                        self.layout.rotate(self.current, key == b'R');
                    } else if let Some(other) = self.layout.exchange(self.current, None) {
                        self.go(other);
                    }
                }
                key @ (b'H' | b'J' | b'K' | b'L') => {
                    let side = match key {
                        b'H' => Side::Left,
                        b'J' => Side::Down,
                        b'K' => Side::Up,
                        _ => Side::Right,
                    };
                    self.layout
                        .shift(self.current, side, self.equal, [1, 20], self.after);
                    self.widen();
                }
                key => {
                    let ids = self.layout.ids();
                    let at = ids.iter().position(|&id| id == self.current).unwrap();
                    let to = match key {
                        b'w' => Some(ids[(at + 1) % ids.len()]),
                        b'W' => Some(ids[(at + ids.len() - 1) % ids.len()]),
                        b't' => Some(ids[0]),
                        b'b' => ids.last().copied(),
                        b'p' => ids.iter().copied().find(|&id| id == self.before),
                        _ => {
                            let side = match key {
                                b'h' => Side::Left,
                                b'j' => Side::Down,
                                b'k' => Side::Up,
                                _ => Side::Right,
                            };
                            self.layout.neighbor(self.current, side, (0, 0))
                        }
                    };
                    if let Some(to) = to {
                        self.go(to);
                    }
                }
            }
        }
    }
}
