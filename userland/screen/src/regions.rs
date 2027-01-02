//! How a display is split into regions. Regions that lie side by side, or one above the other, are a layer, and
//! what is in a layer can be a layer in the other direction.
use crate::model::{Id, Region};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tree {
    Region(u32),
    /// `down` is for one above the other. A size has the row of the caption or the column of the line in it,
    /// and the last column has one beyond the edge.
    Layer {
        down: bool,
        parts: Vec<(usize, Tree)>,
    },
}

/// A place in columns and rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

pub struct Layout {
    pub tree: Tree,
    pub regions: BTreeMap<u32, Region>,
    pub focus: u32,
    next: u32,
    /// Where all of it is, and whether regions have captions, and those at the top.
    pub place: Place,
    pub captions: bool,
    pub captions_top: bool,
}

/// An arrangement of regions that is kept, with the windows in them.
#[derive(Clone)]
pub struct Saved {
    pub title: String,
    pub tree: Tree,
    pub windows: BTreeMap<u32, Option<Id>>,
    pub focus: u32,
}

/// The smallest region: one row and a caption, or one column and a line.
const LEAST: usize = 2;

impl Region {
    pub fn new(window: Option<Id>) -> Self {
        Self {
            window,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            left: 0,
            top: 0,
            over: Vec::new(),
            fitted: None,
        }
    }

    /// Whether there is a place in it at all. A display can be too small for all of its regions, and nothing is drawn in one without room.
    pub fn has_room(&self) -> bool {
        self.w > 0 && self.h > 0
    }
}

/// What `resize` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Is(usize),
    More(isize),
    Share(usize),
    MoreShare(isize),
    Equal,
    Most,
    Least,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Next,
    Prev,
    Up,
    Down,
    Left,
    Right,
    Top,
    Bottom,
}

fn equal(total: usize, count: usize) -> impl Iterator<Item = usize> {
    (0..count).map(move |at| total / count + usize::from(at >= count - total % count))
}

impl Tree {
    /// Regions from the left and the top on.
    pub fn list(&self, out: &mut Vec<u32>) {
        match self {
            Self::Region(id) => out.push(*id),
            Self::Layer { parts, .. } => {
                for (_, part) in parts {
                    part.list(out);
                }
            }
        }
    }

    /// The places on the way to a region.
    fn path(&self, wanted: u32) -> Option<Vec<usize>> {
        match self {
            Self::Region(id) => (*id == wanted).then(Vec::new),
            Self::Layer { parts, .. } => parts.iter().enumerate().find_map(|(at, (_, part))| {
                part.path(wanted).map(|rest| [vec![at], rest].concat())
            }),
        }
    }

    fn at(&mut self, path: &[usize]) -> &mut Self {
        let Some((&first, rest)) = path.split_first() else {
            return self;
        };
        // A path is one that `path` found, and so each of its places is there.
        if !matches!(self, Self::Layer { parts, .. } if first < parts.len()) {
            return self;
        }
        match self {
            Self::Layer { parts, .. } => parts[first].1.at(rest),
            own @ Self::Region(_) => own,
        }
    }

    /// How small it can be in one direction.
    fn least(&self, downwards: bool) -> usize {
        match self {
            Self::Region(_) => LEAST,
            Self::Layer { down, parts } => {
                let all = parts.iter().map(|(_, part)| part.least(downwards));
                if *down == downwards {
                    all.sum()
                } else {
                    all.max().unwrap_or(LEAST)
                }
            }
        }
    }

    /// Fit the sizes in all layers to the place there is, in proportion to what they were.
    fn fit(&mut self, w: usize, h: usize) {
        let Self::Layer { down, parts } = self else {
            return;
        };
        let total = if *down { h } else { w + 1 };
        let before: usize = parts.iter().map(|(size, _)| size).sum();
        let count = parts.len();
        if before != total {
            let mut used = 0;
            for (at, (size, _)) in parts.iter_mut().enumerate() {
                *size = if at + 1 == count {
                    total.saturating_sub(used)
                } else {
                    (*size * total)
                        .checked_div(before)
                        .unwrap_or(total / count)
                        .max(LEAST.min(total / count))
                };
                used += *size;
            }
        }
        for (size, part) in parts {
            if *down {
                part.fit(w, *size);
            } else {
                part.fit(size.saturating_sub(1), h);
            }
        }
    }

    fn places(&self, place: Place, out: &mut Vec<(u32, Place)>) {
        let Place { mut x, mut y, w, h } = place;
        match self {
            Self::Region(id) => out.push((*id, place)),
            Self::Layer { down: true, parts } => {
                for (size, part) in parts {
                    part.places(Place { x, y, w, h: *size }, out);
                    y += size;
                }
            }
            Self::Layer { parts, .. } => {
                for (size, part) in parts {
                    part.places(
                        Place {
                            x,
                            y,
                            w: size.saturating_sub(1),
                            h,
                        },
                        out,
                    );
                    x += size;
                }
            }
        }
    }

    /// A layer with one part is that part, and a layer in a layer of the same direction is a part of it.
    fn settle(&mut self) {
        let Self::Layer { down, parts } = self else {
            return;
        };
        for (_, part) in parts.iter_mut() {
            part.settle();
        }
        let mut all = Vec::new();
        for (size, part) in parts.drain(..) {
            match part {
                Self::Layer {
                    down: inner,
                    parts: within,
                } if inner == *down => all.extend(within),
                part => all.push((size, part)),
            }
        }
        *parts = all;
        if parts.len() == 1 {
            *self = parts.remove(0).1;
        }
    }
}

impl Layout {
    pub fn new(window: Option<Id>) -> Self {
        Self {
            tree: Tree::Region(0),
            regions: BTreeMap::from([(0, Region::new(window))]),
            focus: 0,
            next: 1,
            place: Place::default(),
            captions: false,
            captions_top: false,
        }
    }

    pub fn of(saved: &Saved) -> Self {
        let regions = saved
            .windows
            .iter()
            .map(|(&id, &window)| (id, Region::new(window)))
            .collect();
        let next = saved.windows.keys().max().map_or(0, |id| id + 1);
        Self {
            tree: saved.tree.clone(),
            regions,
            focus: saved.focus,
            next,
            place: Place::default(),
            captions: false,
            captions_top: false,
        }
    }

    pub fn save(&self, title: &str) -> Saved {
        Saved {
            title: title.to_owned(),
            tree: self.tree.clone(),
            windows: self
                .regions
                .iter()
                .map(|(&id, region)| (id, region.window))
                .collect(),
            focus: self.focus,
        }
    }

    pub fn focused(&self) -> &Region {
        &self.regions[&self.focus]
    }
    // The region with the focus is always there: `remove` moves the focus first.
    pub fn focused_mut(&mut self) -> &mut Region {
        self.regions
            .entry(self.focus)
            .or_insert_with(|| Region::new(None))
    }
    pub fn shows(&self, window: Id) -> bool {
        self.regions
            .values()
            .any(|region| region.window == Some(window))
    }
    pub fn list(&self) -> Vec<u32> {
        let mut all = Vec::new();
        self.tree.list(&mut all);
        all
    }

    /// Give each region its place.
    pub fn arrange(&mut self) {
        self.tree.fit(self.place.w, self.place.h);
        let mut places = Vec::new();
        self.tree.places(self.place, &mut places);
        let caption = usize::from(self.captions);
        for (id, place) in places {
            let Some(region) = self.regions.get_mut(&id) else {
                continue;
            };
            (region.x, region.y, region.w) = (
                place.x,
                place.y + if self.captions_top { caption } else { 0 },
                place.w,
            );
            region.h = place.h.saturating_sub(caption);
        }
    }

    /// Make a new region after the one with the focus.
    pub fn split(&mut self, downwards: bool) -> Result<(), &'static str> {
        let path = self.tree.path(self.focus).unwrap_or_default();
        let (id, focus) = (self.next, self.focus);
        let region = self.focused();
        // As many as fit, each of them with something to see.
        let room = if downwards {
            region.h + 1
        } else {
            region.w + 1
        };
        let (count, total) = match path.split_last() {
            Some((_, above)) => match self.tree.clone().at(above) {
                Tree::Layer { down, parts } if *down == downwards => {
                    (parts.len() + 1, parts.iter().map(|(size, _)| size).sum())
                }
                _ => (2, room),
            },
            None => (2, room),
        };
        if total < count * LEAST {
            return Err("no room");
        }
        let part = |id| (0, Tree::Region(id));
        match path.split_last() {
            Some((&at, above)) if matches!(self.tree.at(above), Tree::Layer { down, .. } if *down == downwards) => {
                if let Tree::Layer { parts, .. } = self.tree.at(above) {
                    parts.insert(at + 1, part(id));
                    let count = parts.len();
                    for (part, size) in parts.iter_mut().zip(equal(total, count)) {
                        part.0 = size;
                    }
                }
            }
            _ => {
                let sizes: Vec<usize> = equal(room, 2).collect();
                *self.tree.at(&path) = Tree::Layer {
                    down: downwards,
                    parts: vec![
                        (sizes[0], Tree::Region(focus)),
                        (sizes[1], Tree::Region(id)),
                    ],
                };
            }
        }
        self.next += 1;
        self.regions.insert(id, Region::new(None));
        Ok(())
    }

    /// Take the region with the focus away. The others beside it have the same size then.
    pub fn remove(&mut self) -> bool {
        let Some(path) = self.tree.path(self.focus) else {
            return false;
        };
        let Some((&at, above)) = path.split_last() else {
            return false;
        };
        let list = self.list();
        let place = list.iter().position(|id| *id == self.focus).unwrap_or(0);
        let next = if place > 0 { list[place - 1] } else { list[1] };
        if let Tree::Layer { parts, .. } = self.tree.at(above) {
            let total = parts.iter().map(|(size, _)| size).sum();
            parts.remove(at);
            let count = parts.len();
            for (part, size) in parts.iter_mut().zip(equal(total, count)) {
                part.0 = size;
            }
        }
        self.tree.settle();
        self.regions.remove(&self.focus);
        self.focus = next;
        true
    }

    /// Keep only the region with the focus.
    pub fn only(&mut self) {
        let focus = self.focus;
        self.regions.retain(|&id, _| id == focus);
        self.tree = Tree::Region(focus);
    }

    /// Where the focus gets.
    pub fn towards(&self, to: To) -> u32 {
        let list = self.list();
        let at = list.iter().position(|id| *id == self.focus).unwrap_or(0);
        let own = self.focused();
        // The one that touches the corner, beyond the line or the caption.
        let touching = |x: isize, y: isize| {
            self.regions
                .iter()
                .find(|(_, region)| {
                    let within = |at: isize, from: usize, size: usize| {
                        at >= from as isize && at <= (from + size) as isize
                    };
                    within(x, region.x, region.w) && within(y, region.y, region.h)
                })
                .map_or(self.focus, |(&id, _)| id)
        };
        let (x, y) = (own.x as isize, own.y as isize);
        let gap = if self.captions_top { 2 } else { 1 };
        match to {
            To::Next => list[(at + 1) % list.len()],
            To::Prev => list[(at + list.len() - 1) % list.len()],
            To::Top => list[0],
            To::Bottom => list[list.len() - 1],
            To::Up => touching(x, y - gap),
            To::Down => touching(x, y + own.h as isize + 1),
            To::Left => touching(x - 2, y),
            To::Right => touching(x + own.w as isize + 1, y),
        }
    }

    /// Change the size of the region with the focus. `across` is for its width, and without it what the layer has.
    pub fn resize(&mut self, direction: Option<bool>, perpendicular: bool, to: Size) {
        let Some(path) = self.tree.path(self.focus) else {
            return;
        };
        // The closest layer in the wanted direction.
        let mut length = path.len();
        let mut skips = usize::from(perpendicular && direction.is_none());
        let found = loop {
            let Some(above) = length.checked_sub(1) else {
                return;
            };
            let Tree::Layer { down, .. } = self.tree.at(&path[..above]) else {
                return;
            };
            if skips == 0 && direction.is_none_or(|across| across != *down) {
                break above;
            }
            skips = skips.saturating_sub(1);
            length = above;
        };
        let at = path[found];
        let Tree::Layer { down, parts } = self.tree.at(&path[..found]) else {
            return;
        };
        let total: usize = parts.iter().map(|(size, _)| size).sum();
        let least: Vec<usize> = parts.iter().map(|(_, part)| part.least(*down)).collect();
        let most = total.saturating_sub(least.iter().sum::<usize>() - least[at]);
        let now = parts[at].0;
        let wanted = match to {
            Size::Equal => {
                let count = parts.len();
                for (part, size) in parts.iter_mut().zip(equal(total, count)) {
                    part.0 = size;
                }
                return;
            }
            Size::Is(size) => size,
            Size::More(by) => now.saturating_add_signed(by),
            Size::Share(share) => total * share / 100,
            Size::MoreShare(by) => now
                .saturating_add_signed(total as isize * by)
                .div_euclid(100),
            Size::Most => most,
            Size::Least => least[at],
        }
        .clamp(least[at].min(most), most);
        parts[at].0 = wanted;
        // The regions after it give or take first, the closest one before the others, and then those before it.
        let others = (at + 1..parts.len()).chain((0..at).rev());
        if wanted > now {
            let mut missing = wanted - now;
            for other in others {
                let gives = missing.min(parts[other].0.saturating_sub(least[other]));
                parts[other].0 -= gives;
                missing -= gives;
            }
        } else if let Some(other) = { others }.next() {
            parts[other].0 += now - wanted;
        }
    }

    /// The commands that make this arrangement out of one region.
    pub fn commands(&self) -> String {
        fn describe(tree: &Tree, out: &mut String) {
            let Tree::Layer { down, parts } = tree else {
                return out.push_str("focus\n");
            };
            for _ in 1..parts.len() {
                out.push_str(if *down { "split\n" } else { "split -v\n" });
            }
            for (_, part) in parts {
                describe(part, out);
            }
        }
        let mut out = String::new();
        describe(&self.tree, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(layout: &Layout) -> Vec<usize> {
        match &layout.tree {
            Tree::Layer { parts, .. } => parts.iter().map(|(size, _)| *size).collect(),
            Tree::Region(_) => Vec::new(),
        }
    }

    #[test]
    fn regions_share_a_display() {
        let mut layout = Layout::new(Some(1));
        layout.place = Place {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };
        (layout.captions, layout.captions_top) = (true, false);
        layout.arrange();
        for _ in 0..2 {
            layout.split(false).unwrap();
            layout.arrange();
        }
        assert_eq!(sizes(&layout), [27, 27, 27]);
        layout.resize(None, false, Size::Is(10));
        assert_eq!(sizes(&layout), [10, 44, 27]);
        layout.resize(None, false, Size::Most);
        assert_eq!(sizes(&layout), [77, 2, 2]);
        layout.resize(None, false, Size::Equal);
        layout.split(true).unwrap();
        layout.arrange();
        // The new one is below the first, and they are a layer of their own.
        assert_eq!(layout.list(), [0, 3, 2, 1]);
        assert_eq!(
            (
                layout.regions[&0].h,
                layout.regions[&3].y,
                layout.regions[&0].w
            ),
            (11, 12, 26)
        );
        assert_eq!(
            (
                layout.towards(To::Down),
                layout.towards(To::Right),
                layout.towards(To::Up),
                layout.towards(To::Prev)
            ),
            (3, 2, 0, 1)
        );
        assert!(layout.remove());
        assert_eq!((layout.focus, layout.list()), (3, vec![3, 2, 1]));
        layout.focus = 1;
        layout.only();
        assert!(!layout.remove());
    }
}
