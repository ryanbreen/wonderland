//! Values that hold each other. A count says how often each value of a script is held, and one
//! that nobody holds any more goes away at once. A list that is in itself, or a dictionary with
//! a function that remembers it, still counts then. This finds those: Vim's reference manual,
//! garbagecollect().
//!
//! A value can only become a part of itself when a list or a dictionary that is there already
//! gets an item that holds something. `Shared::takes` tells of each one, and only these and what
//! they hold are looked at.
//!
//! All that is found is safe to take apart at any time, also while an expression runs: for each
//! value the holders among the ones that were found are counted. One that has more holders than
//! these, such as a variable, a loop, or a function that runs, stays, with all that it holds.
use super::{
    functions::{Body, Frame, Function},
    value::{Callee, Dict, List, Value},
    vim9::{Closure, Object, Slot},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

/// A list or a dictionary that can be a part of itself.
#[derive(Debug)]
pub(crate) enum Known {
    List(Weak<List>),
    Dict(Weak<Dict>),
    Object(Weak<Object>),
    /// A variable that a function of Vim9 script took along.
    Slot(Weak<RefCell<Value>>),
}
impl Known {
    fn find(&self) -> Option<Node> {
        Some(match self {
            Known::List(list) => Node::List(list.upgrade()?),
            Known::Dict(dict) => Node::Dict(dict.upgrade()?),
            Known::Object(object) => Node::Object(object.upgrade()?),
            Known::Slot(slot) => Node::Slot(slot.upgrade()?),
        })
    }
    fn is_there(&self) -> bool {
        match self {
            Known::List(list) => list.strong_count() > 0,
            Known::Dict(dict) => dict.strong_count() > 0,
            Known::Object(object) => object.strong_count() > 0,
            Known::Slot(slot) => slot.strong_count() > 0,
        }
    }
}

/// So many new ones are worth a look, however few there were before.
const FEW: usize = 1000;
/// So many more bytes that the editor has are worth one too: a few large values.
const MUCH: u64 = 64 << 20;
/// How often Ctrl-C is looked for.
const STEP: usize = 1 << 14;

thread_local! {
    static KNOWN: RefCell<Vec<Known>> = const { RefCell::new(Vec::new()) };
    /// How many of them there are when it is time to look at them.
    static LIMIT: Cell<usize> = const { Cell::new(FEW) };
    static DUE: Cell<bool> = const { Cell::new(false) };
    /// How many bytes the editor had at its highest when they were looked at last.
    static MEMORY: Cell<u64> = const { Cell::new(0) };
}

/// Look after a list or a dictionary from now on.
pub(crate) fn know(one: Known) {
    KNOWN.with_borrow_mut(|known| {
        known.push(one);
        if known.len() < LIMIT.get() {
            return;
        }
        // Most of them are gone soon, and then nothing has to be looked at.
        known.retain(Known::is_there);
        if known.len() > LIMIT.get() / 2 {
            DUE.set(true);
            LIMIT.set(known.len() * 2);
        }
    });
}
/// Look after a variable that a function takes along.
pub(crate) fn know_slot(slot: &Slot) {
    know(Known::Slot(Rc::downgrade(slot)));
}
/// The editor has this many bytes at its highest. What nobody can reach counts among these.
pub(crate) fn grew(bytes: u64) {
    let last = MEMORY.get();
    if last == 0 {
        MEMORY.set(bytes);
    } else if bytes >= last.saturating_add(MUCH) {
        MEMORY.set(bytes);
        DUE.set(true);
    }
}
/// Between two command lines: take what nobody can reach away if enough came since the last time.
pub(crate) fn tidy() {
    if DUE.get() {
        collect();
    }
}

/// Something that holds values.
#[derive(Debug)]
enum Node {
    List(Rc<List>),
    Dict(Rc<Dict>),
    Callee(Rc<Callee>),
    Function(Rc<Function>),
    Frame(Rc<Frame>),
    Object(Rc<Object>),
    Slot(Slot),
    Closure(Rc<Closure>),
    Outer(Rc<[Slot]>),
}
impl Node {
    fn of(value: &Value) -> Option<Self> {
        Some(match value {
            Value::List(list) => Node::List(list.clone()),
            Value::Dict(dict) => Node::Dict(dict.clone()),
            Value::Function(callee) => Node::Callee(callee.clone()),
            Value::Object(Some(object)) => Node::Object(object.clone()),
            _ => return None,
        })
    }
    fn place(&self) -> *const () {
        match self {
            Node::List(one) => Rc::as_ptr(one).cast(),
            Node::Dict(one) => Rc::as_ptr(one).cast(),
            Node::Callee(one) => Rc::as_ptr(one).cast(),
            Node::Function(one) => Rc::as_ptr(one).cast(),
            Node::Frame(one) => Rc::as_ptr(one).cast(),
            Node::Object(one) => Rc::as_ptr(one).cast(),
            Node::Slot(one) => Rc::as_ptr(one).cast(),
            Node::Closure(one) => Rc::as_ptr(one).cast(),
            Node::Outer(one) => Rc::as_ptr(one).cast(),
        }
    }
    fn holders(&self) -> usize {
        match self {
            Node::List(one) => Rc::strong_count(one),
            Node::Dict(one) => Rc::strong_count(one),
            Node::Callee(one) => Rc::strong_count(one),
            Node::Function(one) => Rc::strong_count(one),
            Node::Frame(one) => Rc::strong_count(one),
            Node::Object(one) => Rc::strong_count(one),
            Node::Slot(one) => Rc::strong_count(one),
            Node::Closure(one) => Rc::strong_count(one),
            Node::Outer(one) => Rc::strong_count(one),
        }
    }
    /// Hand over all that it holds, once for each time. What something changes right now says
    /// nothing, and so what it holds has one holder too many, and stays.
    fn each(&self, mut to: impl FnMut(Node)) {
        let mut values = |values: &mut dyn Iterator<Item = &Value>| {
            values.filter_map(Node::of).for_each(&mut to);
        };
        match self {
            Node::List(list) => {
                if let Ok(items) = list.items.try_borrow() {
                    values(&mut items.iter());
                }
            }
            Node::Dict(dict) => {
                if let Ok(items) = dict.items.try_borrow() {
                    values(&mut items.values());
                }
            }
            Node::Callee(callee) => {
                values(&mut callee.given.iter());
                callee.own.iter().cloned().map(Node::Dict).for_each(&mut to);
                let function = callee.function.iter().cloned();
                function.map(Node::Function).for_each(&mut to);
            }
            Node::Function(function) => {
                if let Body::Nine(closure) = &function.body {
                    to(Node::Closure(closure.clone()));
                }
                function.outer.iter().cloned().map(Node::Frame).for_each(to);
            }
            Node::Closure(closure) => {
                values(&mut closure.this.iter());
                if !closure.outer.is_empty() {
                    to(Node::Outer(closure.outer.clone()));
                }
            }
            Node::Outer(slots) => slots.iter().cloned().map(Node::Slot).for_each(to),
            Node::Slot(slot) => {
                if let Ok(value) = slot.try_borrow() {
                    values(&mut std::iter::once(&*value));
                }
            }
            Node::Object(object) => {
                if let Ok(fields) = object.fields.try_borrow() {
                    values(&mut fields.iter());
                }
            }
            Node::Frame(frame) => {
                if let Some((all, outer)) = frame.held() {
                    values(&mut all.iter());
                    outer.into_iter().cloned().map(Node::Frame).for_each(to);
                }
            }
        }
    }
}

/// The nodes that were found, each with how often the others hold it.
#[derive(Default)]
struct Found {
    nodes: Vec<Node>,
    inside: Vec<usize>,
    places: HashMap<*const (), usize>,
}
impl Found {
    /// Take one that has another holder among the nodes, or none.
    fn add(&mut self, node: Node, inside: usize) {
        match self.places.entry(node.place()) {
            std::collections::hash_map::Entry::Occupied(at) => self.inside[*at.get()] += inside,
            std::collections::hash_map::Entry::Vacant(place) => {
                place.insert(self.nodes.len());
                self.nodes.push(node);
                self.inside.push(inside);
            }
        }
    }
}

/// Take apart what holds itself and is held by nothing else. Returns how many lists and
/// dictionaries that were.
pub(crate) fn collect() -> usize {
    DUE.set(false);
    let start: Vec<_> = KNOWN.with_borrow_mut(|known| {
        known.retain(Known::is_there);
        known.iter().filter_map(Known::find).collect()
    });
    let mut found = Found::default();
    for node in start {
        found.add(node, 0);
    }
    let first = found.nodes.len();
    let mut at = 0;
    let mut next = Vec::new();
    while at < found.nodes.len() {
        if at % STEP == 0 && super::interrupted() {
            DUE.set(true);
            release(found.nodes);
            return 0;
        }
        found.nodes[at].each(|node| next.push(node));
        for node in next.drain(..) {
            found.add(node, 1);
        }
        at += 1;
    }

    // One holder is the list of the nodes.
    let Found {
        nodes,
        inside,
        places,
    } = found;
    let held = |(node, inside): (&Node, &usize)| node.holders() > inside + 1;
    let mut stays: Vec<_> = nodes.iter().zip(&inside).map(held).collect();
    let mut left: Vec<_> = (0..nodes.len()).filter(|&at| stays[at]).collect();
    while let Some(at) = left.pop() {
        nodes[at].each(|node| {
            if let Some(&at) = places.get(&node.place()) {
                if !std::mem::replace(&mut stays[at], true) {
                    left.push(at);
                }
            }
        });
    }
    // Looking costs as much as there is, and so there have to be more before the next time.
    let left = stays.iter().filter(|stays| **stays).count();
    let known = stays[..first].iter().filter(|stays| **stays).count();
    LIMIT.set(FEW.max(known * 2).max(left / 4));

    let mut apart = Vec::new();
    let mut count = 0;
    for node in nodes
        .iter()
        .zip(&stays)
        .filter_map(|(node, stays)| (!stays).then_some(node))
    {
        // Every way around has one of these, and so nothing is left of it after this.
        count += match node {
            Node::List(list) => list.empty(&mut apart),
            Node::Dict(dict) => dict.empty(&mut apart),
            Node::Object(object) => {
                apart.append(&mut object.fields.take());
                1
            }
            Node::Slot(slot) => {
                apart.push(slot.replace(Value::Number(0)));
                0
            }
            _ => 0,
        };
    }
    release(nodes);
    drop(List::new(apart));
    count
}
/// Let go of nodes, of which one can hold the next one a million deep.
fn release(nodes: Vec<Node>) {
    let mut values = Vec::new();
    for node in nodes {
        let mut around = match node {
            Node::List(list) => {
                values.push(Value::List(list));
                continue;
            }
            Node::Dict(dict) => {
                values.push(Value::Dict(dict));
                continue;
            }
            Node::Callee(callee) => {
                values.push(Value::Function(callee));
                continue;
            }
            Node::Object(object) => {
                values.push(Value::Object(Some(object)));
                continue;
            }
            Node::Slot(slot) => {
                values.extend(Rc::into_inner(slot).map(RefCell::into_inner));
                continue;
            }
            Node::Closure(closure) => {
                crate::vim9::end_closure(closure, &mut values);
                continue;
            }
            Node::Outer(mut slots) => {
                crate::vim9::end_slots(&mut slots, &mut values);
                continue;
            }
            Node::Function(function) => Rc::into_inner(function)
                .and_then(|function| function.outer)
                .and_then(Rc::into_inner),
            Node::Frame(frame) => Rc::into_inner(frame),
        };
        while let Some(frame) = around {
            around = frame.end(&mut values);
        }
    }
    drop(List::new(values));
}

#[cfg(test)]
pub(crate) fn known() -> usize {
    KNOWN.with_borrow_mut(|known| {
        known.retain(Known::is_there);
        known.len()
    })
}
