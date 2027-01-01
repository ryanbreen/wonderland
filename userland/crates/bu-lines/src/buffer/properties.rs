//! The properties of texts: marks on parts of lines that go with the text. Vim's reference
//! manual, textprop.txt.
//!
//! A line has them with its text, so that undoing a change brings those back that it had.
use super::{Buffer, Line, Text};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// What a type of properties is.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub highlight: Option<Vec<u8>>,
    pub priority: i64,
    /// Its look goes on top of that of the syntax, and does not take its place.
    pub combine: bool,
    /// Its look is on top of all others.
    pub over: bool,
    /// Whether text that is put in at its start is a part of it, and at its end.
    pub incl: [bool; 2],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            highlight: None,
            priority: 0,
            combine: true,
            over: false,
            incl: [false; 2],
        }
    }
}

/// A type of properties. Properties that are there keep it when it is deleted.
#[derive(Debug, Default)]
pub struct Kind {
    pub name: Vec<u8>,
    /// The file whose lines it is for, or 0.
    pub file: usize,
    pub settings: RefCell<Settings>,
    pub gone: Cell<bool>,
}

/// Where a text of a property is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Aligned {
    Above,
    /// In the line, before a byte.
    Inside,
    Right,
    Below,
    After,
}

/// A text that is shown and is not a part of the line.
#[derive(Clone, Debug, PartialEq)]
pub struct Virtual {
    pub text: Vec<u8>,
    pub side: Aligned,
    pub padding: usize,
    pub wrap: Option<bool>,
}

/// A property of a line, or the part of one that goes on in other lines.
#[derive(Clone, Debug)]
pub struct Property {
    pub id: i64,
    pub kind: Rc<Kind>,
    /// Its bytes in the line. The end of the line counts as one.
    pub from: usize,
    pub to: usize,
    pub starts: bool,
    pub ends: bool,
    pub shown: Option<Rc<Virtual>>,
}

impl Property {
    /// Where it is among the others of the line.
    fn order(&self) -> (usize, usize, i64) {
        let part = match self.side() {
            Aligned::Above => 0,
            Aligned::Inside => 1,
            _ => 2,
        };
        (part, self.from, self.kind.settings.borrow().priority)
    }
    pub fn side(&self) -> Aligned {
        self.shown.as_ref().map_or(Aligned::Inside, |own| own.side)
    }
    fn floats(&self) -> bool {
        self.side() != Aligned::Inside
    }
    fn is_like(&self, other: &Self) -> bool {
        self.id == other.id && Rc::ptr_eq(&self.kind, &other.kind)
    }
    /// Follow a change of the text. Returns whether it is still there.
    fn follow(&mut self, step: Step) -> bool {
        let Step {
            at,
            gone,
            come,
            keeps,
        } = step;
        if self.floats() || gone == come {
            return true;
        }
        let incl = self.kind.settings.borrow().incl;
        let zero = self.from == self.to;
        if gone == 0 {
            let first = self.starts && !incl[0] && !(zero && incl[1]);
            let moves = self.from > at || self.from == at && first;
            let grows = self.to > at || self.to == at && (incl[1] || zero && moves);
            self.from += if moves { come } else { 0 };
            self.to += if grows { come } else { 0 };
            return true;
        }
        if come > gone {
            let more = come - gone;
            self.from += if self.from > at { more } else { 0 };
            self.to += if self.to > at { more } else { 0 };
            return true;
        }
        let end = at + gone - come;
        let map = |place: usize| place.min(at).max(place.saturating_sub(end - at));
        let inside = zero && self.from > at && self.from < end;
        (self.from, self.to) = (map(self.from), map(self.to));
        let emptied = !zero && self.from == self.to;
        !(emptied || inside) || come > 0 || keeps || incl != [false; 2]
    }
}

/// Some bytes that took the place of others.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Step {
    pub at: usize,
    pub gone: usize,
    pub come: usize,
    /// A property stays without the text that it had.
    pub keeps: bool,
}

impl Step {
    /// What makes one text of another. `near` is where the change was, if that is known.
    fn between(old: &[u8], new: &[u8], near: Option<usize>) -> Self {
        let most = old.len().min(new.len());
        let same = |(a, b): &(&u8, &u8)| a == b;
        let first = old.iter().zip(new).take_while(same).count();
        let last = old.iter().rev().zip(new.iter().rev());
        let last = last.take_while(same).count();
        // Where there is a choice, as in a row of equal letters, it is there.
        let at = match near {
            Some(near) if first + last > most => near.clamp(most - last, first),
            _ => first,
        };
        let last = last.min(most - at);
        Self {
            at,
            gone: old.len() - at - last,
            come: new.len() - at - last,
            keeps: false,
        }
    }
}

/// What joining lines made of them: some blanks went, and at most two came between two lines.
fn joints(old: &[Text], new: &[u8]) -> Option<Vec<Step>> {
    let (first, rest) = old.split_first()?;
    let mut left = new.strip_prefix(&first[..])?;
    let (mut at, mut steps) = (first.len(), Vec::new());
    for line in rest {
        let blanks = line
            .iter()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        let ways = [(0, 0), (0, blanks), (1, blanks), (2, blanks)];
        let (come, gone) = ways.into_iter().find(|&(come, gone)| {
            let after = left.strip_prefix(&b"  "[..come]);
            after.is_some_and(|after| after.starts_with(&line[gone..]))
        })?;
        steps.push(Step {
            at,
            gone: gone + 1,
            come,
            keeps: false,
        });
        left = &left[come + line.len() - gone..];
        at += line.len() + 1;
    }
    left.is_empty().then_some(steps)
}

/// Lines as one text, with a newline after each one.
fn joined(lines: &[Text]) -> Vec<u8> {
    let mut all = Vec::with_capacity(lines.iter().map(|line| line.len() + 1).sum());
    for line in lines {
        all.extend_from_slice(line);
        all.push(b'\n');
    }
    all
}

/// Give new lines the properties of the ones whose place they take. Without steps, comparing the
/// lines says what changed.
pub(super) fn carry(old: &[Text], new: &mut [Text], steps: &[Step], near: Option<usize>) {
    if old.iter().all(|line| line.properties().is_empty()) {
        return;
    }
    if old.len() == new.len() && steps.is_empty() {
        for (old, new) in old.iter().zip(new) {
            let mut all = old.properties().to_vec();
            if !all.is_empty() {
                let step = Step::between(old, new, near);
                all.retain_mut(|own| own.follow(step));
                new.set_properties(all);
            }
        }
        return;
    }
    let same = |a: Option<&Text>, b: Option<&Text>| a.zip(b).is_some_and(|(a, b)| a == b);
    if old.len() == 1 && new.len() > 1 && steps.is_empty() {
        // Whole lines came before it or after it.
        let last = new.len() - 1;
        for at in [last, 0] {
            if same(old.first(), new.get(at)) {
                let all = old[0].properties().to_vec();
                return new[at].set_properties(all);
            }
        }
    }
    // The properties of all lines, with their places in the whole text.
    let mut all: Vec<Property> = Vec::new();
    let mut start = 0;
    let cut = match steps {
        [] => Some(Step::between(&joined(old), &joined(new), near)),
        _ => None,
    };
    let cut = cut.filter(|cut| cut.come == 0);
    for (row, line) in old.iter().enumerate() {
        // A line that is deleted as a whole keeps nothing, unlike the parts of two others.
        let whole = cut.is_some_and(|cut| cut.at < start && start + line.len() < cut.at + cut.gone);
        for own in line.properties() {
            if whole && own.starts && own.ends {
                continue;
            }
            if own.floats() && (new.len() < old.len() || row > 0) {
                // Measured: they are gone when lines are joined.
                continue;
            }
            let mut own = own.clone();
            (own.from, own.to) = (own.from + start, own.to + start);
            let known = all.iter_mut().find(|known| {
                !own.starts && !known.ends && known.to <= start && known.is_like(&own)
            });
            match known {
                Some(known) => (known.to, known.ends) = (own.to, own.ends),
                None => all.push(own),
            }
        }
        start += line.len() + 1;
    }
    let mut steps = steps.to_vec();
    if steps.is_empty() && new.len() == 1 {
        steps = joints(old, &new[0]).unwrap_or_default();
    }
    if steps.is_empty() {
        let near = near.filter(|_| old.len() == 1);
        steps.push(Step::between(&joined(old), &joined(new), near));
    }
    for step in steps.iter().rev() {
        all.retain_mut(|own| own.follow(*step));
    }
    let count = new.len();
    let mut start = 0;
    for (row, line) in new.iter_mut().enumerate() {
        let end = start + line.len();
        let mut here = Vec::new();
        for own in &all {
            let mut part = own.clone();
            if own.floats() {
                let there = match own.side() {
                    Aligned::Above => 0,
                    _ => count - 1,
                };
                if row == there {
                    here.push(part);
                }
                continue;
            }
            // Its end can be right after a newline that was put in where it ended.
            let grown = old.len() == 1 && own.to == end + 1;
            let goes_on = (own.to > end + 1 || grown) && row + 1 < count;
            let past = own.to < start || own.to == start && old.len() > 1;
            if own.from > end || own.from < start && past {
                continue;
            }
            part.starts = own.starts && own.from >= start;
            part.ends = own.ends && !goes_on;
            part.from = own.from.max(start) - start;
            part.to = if goes_on { end } else { own.to } - start;
            here.push(part);
        }
        line.set_properties(here);
        start = end + 1;
    }
}

impl Buffer {
    /// Whether a line may have properties.
    pub fn has_properties(&self) -> bool {
        self.propertied
    }
    /// Whether a line may have a text that is not a part of it.
    pub fn has_virtual(&self) -> bool {
        self.floating
    }
    pub fn properties(&self, row: usize) -> &[Property] {
        match self.propertied {
            true => self.shared_line(row).map_or(&[], Text::properties),
            false => &[],
        }
    }
    /// Give a line other properties, which is no change of the text.
    pub(crate) fn put_properties(&mut self, row: usize, all: Vec<Property>) {
        if row == 0 || row > self.rows() {
            return;
        }
        self.propertied |= !all.is_empty();
        self.floating |= all.iter().any(|own| own.shown.is_some());
        let mut text = self.lines[row - 1].text.clone();
        text.set_properties(all);
        self.lines[row - 1].text = text;
        self.marked_again += 1;
    }
    /// A number that is another one when properties came or went without a change of the text.
    pub fn properties_version(&self) -> u64 {
        self.marked_again
    }
    pub(crate) fn add_property(&mut self, row: usize, new: Property) {
        let mut all = self.properties(row).to_vec();
        // Measured: a new one comes before those that are like it.
        let at = all.partition_point(|own| own.order() < new.order());
        all.insert(at, new);
        self.put_properties(row, all);
    }
    /// The properties of a line whose characters others are written over.
    pub fn kept_properties(&self, row: usize) -> Option<Vec<Property>> {
        let own = self.properties(row);
        (!own.is_empty()).then(|| own.to_vec())
    }
    /// Give them back to the line after some bytes took the place of others.
    pub fn overwrite(
        &mut self,
        row: usize,
        kept: Option<Vec<Property>>,
        [at, gone, come]: [usize; 3],
    ) {
        if let Some(mut own) = kept {
            let keeps = true;
            let step = Step {
                at,
                gone,
                come,
                keeps,
            };
            own.retain_mut(|own| own.follow(step));
            self.put_properties(row, own);
        }
    }
    /// Say where the change that comes next is, for a text that does not tell it.
    pub fn work_near(&mut self, row: usize, col: usize) {
        self.near = Some((row, col));
    }
    /// Give lines that take the place of others their properties.
    pub(super) fn keep_properties(
        &self,
        at: usize,
        remove: usize,
        new: &mut [Line],
        steps: &[Step],
    ) {
        if self.propertied && remove > 0 && !new.is_empty() {
            let old = self.lines.range(at..at + remove);
            let old: Vec<_> = old.map(|line| line.text.clone()).collect();
            let near = self.near.filter(|near| near.0 == at + 1);
            let mut texts: Vec<_> = new.iter().map(|line| line.text.clone()).collect();
            carry(&old, &mut texts, steps, near.map(|near| near.1));
            for (line, text) in new.iter_mut().zip(texts) {
                line.text = text;
            }
        }
    }
    /// The parts of properties that go on over a place where lines come.
    pub(super) fn go_on(&self, at: usize, insert: &mut [Line]) {
        if !self.propertied || at == 0 || insert.is_empty() {
            return;
        }
        let after = self.properties(at + 1);
        let over = self.properties(at).iter().filter(|own| !own.ends);
        let over = over.filter(|own| after.iter().any(|next| !next.starts && next.is_like(own)));
        let over: Vec<_> = over.cloned().collect();
        if over.is_empty() {
            return;
        }
        for line in insert {
            let whole = |own: &Property| Property {
                from: 0,
                to: line.text.len() + 1,
                starts: false,
                ends: false,
                ..own.clone()
            };
            let all = over.iter().map(whole).collect();
            line.text.set_properties(all);
        }
    }
    /// Look at where two lines meet: a property that does not go on there any more starts or
    /// ends, and with `join` one that goes on again does.
    pub(super) fn seam(&mut self, row: usize, join: bool) {
        if !self.propertied {
            return;
        }
        let above = self.properties(row).to_vec();
        let below = self.properties(row + 1).to_vec();
        let (mut first, mut second) = (above.clone(), below.clone());
        let mut other = [false; 2];
        for own in first.iter_mut().filter(|own| !own.floats()) {
            let like = |next: &&Property| next.is_like(own);
            let next = below.iter().filter(like).any(|next| !next.starts);
            let again = || join && below.iter().filter(like).any(|next| next.from == 0);
            if !own.ends && !next && !again() || join && own.ends && next {
                own.ends = !own.ends;
                other[0] = true;
            }
        }
        for own in second.iter_mut().filter(|own| !own.floats()) {
            let before = above.iter().any(|last| last.is_like(own) && !last.ends);
            if !own.starts && !before || join && own.starts && own.from == 0 && before {
                own.starts = !own.starts;
                other[1] = true;
            }
        }
        if other[0] {
            self.put_properties(row, first);
        }
        if other[1] {
            self.put_properties(row + 1, second);
        }
    }
}
