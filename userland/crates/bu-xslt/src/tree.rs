//! Documents and results as trees. The nodes are in one list in document order: an element, its
//! attributes, and what is in it. So the next node behind an element with all that is in it is
//! known, and the text of an element is one piece of the text of the tree.
use crate::{names::*, Fault, Meter};
use std::{collections::HashMap, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Root,
    Element,
    Attribute,
    Text,
    Comment,
    Instruction,
}
/// The number of no node.
pub const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub kind: Kind,
    /// Text that goes out as it is.
    pub is_raw: bool,
    pub name: Name,
    pub prefix: Word,
    pub parent: u32,
    /// The sibling before.
    pub before: u32,
    /// The first node behind this one and all that is in it.
    pub end: u32,
    /// Where its text begins and ends.
    pub start: u32,
    pub stop: u32,
    /// The last declaration of a namespace that counts here.
    pub scope: u32,
}
#[derive(Clone, Copy, Debug)]
pub struct Scope {
    pub outer: u32,
    pub prefix: Word,
    pub uri: Word,
    /// How many count here, with this one.
    count: u32,
}
#[derive(Debug)]
pub struct Tree {
    pub items: Vec<Item>,
    /// What is in text nodes, and in one piece for each element.
    text: String,
    /// What is in other nodes.
    other: String,
    pub scopes: Vec<Scope>,
    pub ids: HashMap<Box<str>, u32>,
    /// The addresses of entities that are no XML.
    pub unparsed: HashMap<Box<str>, Box<str>>,
    /// Where it came from.
    pub from: Rc<str>,
    /// The lines of its elements, for a style sheet.
    pub lines: Vec<(u32, u32)>,
}
impl Tree {
    pub fn item(&self, at: u32) -> &Item {
        &self.items[at as usize]
    }
    pub fn text(&self, at: u32) -> &str {
        let item = self.item(at);
        let whole = match item.kind {
            Kind::Root | Kind::Element | Kind::Text => &self.text,
            _ => &self.other,
        };
        &whole[item.start as usize..item.stop as usize]
    }
    /// The line of a node, or of the last element before it.
    pub fn line(&self, at: u32) -> u32 {
        let next = self.lines.partition_point(|(own, _)| *own <= at);
        next.checked_sub(1).map_or(1, |last| self.lines[last].1)
    }
    pub fn end(&self, at: u32) -> u32 {
        self.item(at).end
    }
    /// The first node in an element that is no attribute, or its end.
    pub fn inside(&self, at: u32) -> u32 {
        let end = self.end(at);
        let mut at = at + 1;
        while at < end && self.item(at).kind == Kind::Attribute {
            at += 1;
        }
        at
    }
    pub fn attributes(&self, at: u32) -> std::ops::Range<u32> {
        at + 1..self.inside(at)
    }
    pub fn children(&self, at: u32) -> impl Iterator<Item = u32> + '_ {
        let end = self.end(at);
        let mut next = self.inside(at);
        std::iter::from_fn(move || {
            let at = next;
            (at < end).then(|| {
                next = self.end(at);
                at
            })
        })
    }
    pub fn attribute(&self, at: u32, name: Name) -> Option<&str> {
        let mut all = self.attributes(at);
        let found = all.find(|at| self.item(*at).name == name)?;
        Some(self.text(found))
    }
    /// The first element of the tree.
    pub fn document_element(&self) -> Option<u32> {
        self.children(0)
            .find(|at| self.item(*at).kind == Kind::Element)
    }
    /// The declaration of a prefix that counts at a scope.
    pub fn uri(&self, mut scope: u32, prefix: Word) -> Option<Word> {
        while scope != NONE {
            let own = &self.scopes[scope as usize];
            if own.prefix == prefix {
                return Some(own.uri);
            }
            scope = own.outer;
        }
        match prefix {
            EMPTY => Some(EMPTY),
            XML => Some(XML_SPACE),
            _ => None,
        }
    }
    /// How many declarations count at a scope.
    pub fn count_of_spaces(&self, scope: u32) -> usize {
        let own = self.scopes.get(scope as usize);
        own.map_or(0, |own| own.count as usize)
    }
    /// All namespaces of an element, with their prefixes, and without one that is taken back.
    pub fn spaces(&self, at: u32) -> Vec<(Word, Word)> {
        let mut all = vec![(XML, XML_SPACE)];
        let mut hidden = Vec::new();
        let mut scope = self.item(at).scope;
        while scope != NONE {
            let own = &self.scopes[scope as usize];
            let is_new = !hidden.contains(&own.prefix) && own.prefix != XML;
            if is_new {
                hidden.push(own.prefix);
                if own.uri != EMPTY {
                    all.push((own.prefix, own.uri));
                }
            }
            scope = own.outer;
        }
        // In the order of the document.
        all[1..].reverse();
        all
    }
    /// Whether an element is in a place where xml:space keeps what is only space.
    pub fn keeps_space(&self, mut at: u32, space: Option<Name>) -> bool {
        let Some(space) = space else { return false };
        while at != NONE {
            match self.attribute(at, space) {
                Some("preserve") => return true,
                Some("default") => return false,
                _ => at = self.item(at).parent,
            }
        }
        false
    }
    pub fn size(&self) -> usize {
        self.items.len() * size_of::<Item>()
            + self.text.len()
            + self.other.len()
            + self.scopes.len() * size_of::<Scope>()
    }
}

/// A tree that grows.
#[derive(Debug)]
pub struct Builder {
    pub tree: Tree,
    /// The element that is open, and the last node in it.
    pub open: u32,
    last: u32,
    pub depth: usize,
    /// How much of it the meter knows.
    known: usize,
}
impl Builder {
    pub fn new(from: Rc<str>) -> Self {
        let root = Item {
            kind: Kind::Root,
            is_raw: false,
            name: 0,
            prefix: EMPTY,
            parent: NONE,
            before: NONE,
            end: 1,
            start: 0,
            stop: 0,
            scope: NONE,
        };
        Self {
            tree: Tree {
                items: vec![root],
                text: String::new(),
                other: String::new(),
                scopes: Vec::new(),
                ids: HashMap::new(),
                unparsed: HashMap::new(),
                from,
                lines: Vec::new(),
            },
            open: 0,
            last: NONE,
            depth: 0,
            known: 0,
        }
    }
    /// Tell the meter how much the tree has grown, now and then.
    fn weigh(&mut self, meter: &Meter) -> Result<(), Fault> {
        let size = self.tree.size();
        if size < self.known + 4096 {
            return Ok(());
        }
        meter.take(size - self.known)?;
        self.known = size;
        if size > u32::MAX as usize / 2 {
            return Err(Fault::new("the tree is too large"));
        }
        Ok(())
    }
    fn push(&mut self, kind: Kind, name: Name, prefix: Word, range: (usize, usize)) -> u32 {
        let at = self.tree.items.len() as u32;
        let scope = self.tree.item(self.open).scope;
        self.tree.items.push(Item {
            kind,
            is_raw: false,
            name,
            prefix,
            parent: self.open,
            before: if kind == Kind::Attribute {
                NONE
            } else {
                self.last
            },
            end: at + 1,
            start: range.0 as u32,
            stop: range.1 as u32,
            scope,
        });
        if kind != Kind::Attribute {
            self.last = at;
        }
        at
    }
    pub fn start(&mut self, name: Name, prefix: Word, meter: &Meter) -> Result<(), Fault> {
        self.weigh(meter)?;
        let from = self.tree.text.len();
        self.open = self.push(Kind::Element, name, prefix, (from, from));
        self.last = NONE;
        self.depth += 1;
        if self.depth > meter.depth {
            return Err(Fault::new("too many elements in each other"));
        }
        Ok(())
    }
    /// The element that is open has another namespace from here on. Too many of them would make
    /// each look for one slow.
    pub fn declare(&mut self, prefix: Word, uri: Word) -> bool {
        let at = self.tree.scopes.len() as u32;
        let open = &mut self.tree.items[self.open as usize];
        let outer = self.tree.scopes.get(open.scope as usize);
        let count = 1 + outer.map_or(0, |outer| outer.count);
        self.tree.scopes.push(Scope {
            outer: open.scope,
            prefix,
            uri,
            count,
        });
        open.scope = at;
        count <= 1000
    }
    /// Whether the element that is open has nothing in it yet but attributes.
    pub fn is_fresh(&self) -> bool {
        self.last == NONE && self.open != 0
    }
    /// An attribute of the element that is open, in place of an older one of the same name.
    pub fn attribute(
        &mut self,
        name: Name,
        prefix: Word,
        value: &str,
        meter: &Meter,
    ) -> Result<(), Fault> {
        let from = self.tree.other.len();
        self.tree.other.push_str(value);
        let range = (from, self.tree.other.len());
        let old = self.tree.attributes_so_far(self.open);
        meter.work(old.len())?;
        for at in old {
            let item = &mut self.tree.items[at as usize];
            if item.name == name {
                (item.start, item.stop) = (range.0 as u32, range.1 as u32);
                return Ok(());
            }
        }
        self.push(Kind::Attribute, name, prefix, range);
        self.weigh(meter)
    }
    /// An attribute that is known to be a new one.
    pub fn new_attribute(&mut self, name: Name, prefix: Word, value: &str) -> u32 {
        let from = self.tree.other.len();
        self.tree.other.push_str(value);
        self.push(Kind::Attribute, name, prefix, (from, self.tree.other.len()))
    }
    pub fn text(&mut self, text: &str, is_raw: bool, meter: &Meter) -> Result<(), Fault> {
        if text.is_empty() {
            return Ok(());
        }
        let from = self.tree.text.len();
        self.tree.text.push_str(text);
        let stop = self.tree.text.len();
        let last = self.tree.items.len() - 1;
        let before = self.tree.items.last_mut();
        // Texts beside each other are one.
        if let Some(before) = before.filter(|before| before.kind == Kind::Text) {
            if self.last as usize == last && before.is_raw == is_raw {
                before.stop = stop as u32;
                return self.weigh(meter);
            }
        }
        let at = self.push(Kind::Text, 0, EMPTY, (from, stop));
        self.tree.items[at as usize].is_raw = is_raw;
        self.weigh(meter)
    }
    pub fn other(
        &mut self,
        kind: Kind,
        name: Name,
        text: &str,
        meter: &Meter,
    ) -> Result<(), Fault> {
        let from = self.tree.other.len();
        self.tree.other.push_str(text);
        self.push(kind, name, EMPTY, (from, self.tree.other.len()));
        self.weigh(meter)
    }
    pub fn end(&mut self) {
        let end = self.tree.items.len() as u32;
        let stop = self.tree.text.len() as u32;
        let item = &mut self.tree.items[self.open as usize];
        (item.end, item.stop) = (end, stop);
        self.last = self.open;
        self.open = item.parent;
        self.depth = self.depth.saturating_sub(1);
    }
    /// The whole tree, and how much of it the meter knows.
    pub fn finish(mut self) -> (Tree, usize) {
        let end = self.tree.items.len() as u32;
        let stop = self.tree.text.len() as u32;
        let root = &mut self.tree.items[0];
        (root.end, root.stop) = (end, stop);
        (self.tree, self.known)
    }
}
impl Tree {
    /// The attributes of the element that is open.
    pub fn attributes_so_far(&self, at: u32) -> std::ops::Range<u32> {
        let end = self.items.len() as u32;
        let is_attribute = |at: &u32| self.items[*at as usize].kind == Kind::Attribute;
        let count = (at + 1..end).take_while(is_attribute).count();
        at + 1..at + 1 + count as u32
    }
}
