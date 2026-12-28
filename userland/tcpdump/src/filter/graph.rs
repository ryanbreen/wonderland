//! From conditions to a program. A filter is a tree of conditions; it becomes a graph of tests
//! that each lead on to one of two others, the graph is made smaller, and its tests are laid out
//! one after the other.
//!
//! What makes this simple is that every test loads all that it needs by itself, so a test is a
//! pure question about the packet: the graph can be changed without a thought for registers, and
//! what a register holds already is left out only at the very end.
use crate::bpf::{self, Insn, PLACES};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Size {
    Byte,
    Half,
    Word,
}
impl Size {
    fn code(self) -> u16 {
        match self {
            Size::Byte => bpf::B,
            Size::Half => bpf::H,
            Size::Word => bpf::W,
        }
    }
}

/// Where a register is loaded from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    At(Size, u32),
    /// From X on.
    Beyond(Size, u32),
    Length,
    Number(u32),
    Place(u8),
    /// Four times the low half of a byte: the length of an IPv4 header.
    HeaderAt(u32),
}

/// The arithmetic of the machine, by the numbers of its instructions.
pub type Sum = u16;
pub const ADD: Sum = 0x00;
pub const SUB: Sum = 0x10;
pub const MUL: Sum = 0x20;
pub const DIV: Sum = 0x30;
pub const OR: Sum = 0x40;
pub const AND: Sum = 0x50;
pub const SHL: Sum = 0x60;
pub const SHR: Sum = 0x70;
pub const MOD: Sum = 0x90;
pub const XOR: Sum = 0xa0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum With {
    Number(u32),
    X,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    A(Source),
    X(Source),
    Keep(u8),
    Sum(Sum, With),
    Negate,
    /// X becomes A.
    ToX,
    /// A becomes X.
    ToA,
    /// Within one step of `protochain`: a jump on by so many, or back.
    Jump(i32),
    /// The same if A is this number, or else on.
    JumpIf(u32, u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Is {
    Equal,
    Greater,
    AtLeast,
    /// At least one bit in common.
    Shares,
}

#[derive(Clone, Debug)]
pub enum Tree {
    Test(Vec<Op>, Is, With),
    Not(Box<Tree>),
    All(Vec<Tree>),
    Any(Vec<Tree>),
    Always(bool),
    /// Something to do on the way, for what comes later.
    Do(Vec<Op>),
    /// What `protochain` does, with a jump back in it.
    Loop(Vec<Op>, u32),
}
impl Tree {
    pub fn and(self, other: Tree) -> Tree {
        match (self, other) {
            (Tree::Always(true), t) | (t, Tree::Always(true)) => t,
            (Tree::All(mut list), t) => {
                list.push(t);
                Tree::All(list)
            }
            (a, b) => Tree::All(vec![a, b]),
        }
    }
    pub fn or(self, other: Tree) -> Tree {
        match (self, other) {
            (Tree::Always(false), t) | (t, Tree::Always(false)) => t,
            (Tree::Any(mut list), t) => {
                list.push(t);
                Tree::Any(list)
            }
            (a, b) => Tree::Any(vec![a, b]),
        }
    }
    pub fn not(self) -> Tree {
        match self {
            Tree::Not(t) => *t,
            Tree::Always(b) => Tree::Always(!b),
            t => Tree::Not(Box::new(t)),
        }
    }
}

type Id = usize;
const NO: Id = 0;
const YES: Id = 1;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Node {
    ops: Vec<Op>,
    is: Is,
    with: With,
    yes: Id,
    no: Id,
    /// It does something that others need.
    acts: bool,
}

pub struct Graph {
    nodes: Vec<Node>,
    root: Id,
    known: HashMap<Node, Id>,
    /// There is a jump back somewhere: nothing about registers can be told.
    loops: bool,
}

/// What a register holds, as a formula over the bytes of the packet. Equal numbers are equal
/// values, wherever in the program they are.
type Value = u32;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Formula {
    Load(Source, Value),
    Sum(Sum, Value, Value),
    Negate(Value),
    /// What a place holds when this node starts, and it depends on the way there.
    Mixed(Id, u8),
}
const NONE: Value = 0;

#[derive(Default)]
struct Values {
    all: Vec<Formula>,
    by: HashMap<Formula, Value>,
}
impl Values {
    fn number(&mut self, formula: Formula) -> Value {
        if let Some(&value) = self.by.get(&formula) {
            return value;
        }
        self.all.push(formula);
        let value = self.all.len() as Value;
        self.by.insert(formula, value);
        value
    }
    fn constant(&self, value: Value) -> Option<u32> {
        match self.all.get((value as usize).checked_sub(1)?)? {
            Formula::Load(Source::Number(k), _) => Some(*k),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Registers {
    a: Value,
    x: Value,
    places: [Value; PLACES],
}
impl Registers {
    fn empty() -> Self {
        Registers {
            a: NONE,
            x: NONE,
            places: [NONE; PLACES],
        }
    }
    /// How a program starts. Nothing is known of the places, but each holds the same until
    /// something is kept there.
    fn start(values: &mut Values) -> Self {
        let mut start = Self::empty();
        for (n, place) in start.places.iter_mut().enumerate() {
            *place = values.number(Formula::Mixed(NO, n as u8));
        }
        start
    }
    /// What an operation does to them.
    fn after(&mut self, op: Op, values: &mut Values) {
        let load =
            |from: Source, x: Value, places: &[Value; PLACES], values: &mut Values| match from {
                Source::Place(n) => places[usize::from(n) % PLACES],
                Source::Beyond(..) if x == NONE => NONE,
                Source::Beyond(..) => values.number(Formula::Load(from, x)),
                _ => values.number(Formula::Load(from, NONE)),
            };
        match op {
            Op::A(from) => self.a = load(from, self.x, &self.places, values),
            Op::X(from) => self.x = load(from, self.x, &self.places, values),
            Op::Keep(n) => self.places[usize::from(n) % PLACES] = self.a,
            Op::Sum(sum, with) => {
                let by = match with {
                    With::Number(k) => values.number(Formula::Load(Source::Number(k), NONE)),
                    With::X => self.x,
                };
                let folded = match (values.constant(self.a), values.constant(by)) {
                    (Some(a), Some(by)) => bpf::alu(sum, a, by),
                    _ => None,
                };
                let nothing = match values.constant(by) {
                    Some(0) => matches!(sum, ADD | SUB | OR | XOR | SHL | SHR),
                    Some(1) => matches!(sum, MUL | DIV),
                    _ => false,
                };
                self.a = match folded {
                    _ if nothing => self.a,
                    Some(k) => values.number(Formula::Load(Source::Number(k), NONE)),
                    None if self.a == NONE || by == NONE => NONE,
                    None => values.number(Formula::Sum(sum, self.a, by)),
                };
            }
            Op::Negate if self.a == NONE => {}
            Op::Negate => self.a = values.number(Formula::Negate(self.a)),
            Op::ToX => self.x = self.a,
            Op::ToA => self.a = self.x,
            Op::Jump(_) | Op::JumpIf(..) => {}
        }
    }
    /// What they hold at a node that is reached in two ways.
    fn meet(&mut self, other: &Registers, at: Id, values: &mut Values) {
        if self.a != other.a {
            self.a = NONE;
        }
        if self.x != other.x {
            self.x = NONE;
        }
        for (n, (a, b)) in self.places.iter_mut().zip(other.places).enumerate() {
            if *a != b {
                *a = values.number(Formula::Mixed(at, n as u8));
            }
        }
    }
}

/// Something that holds on every way to a node: how a question came out, or that a value is one of
/// a few.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Fact {
    Asked(Value, Is, Key),
    /// The numbers are a list in [`Facts`].
    OneOf(Value, u32),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Number(u32),
    Value(Value),
}

/// Facts are a list that branches: what a node knows is what the one before it knew, and more.
#[derive(Default)]
struct Facts {
    all: Vec<(u32, u32, Fact, bool)>,
    lists: Vec<Vec<u32>>,
}
type Known = u32;
impl Facts {
    fn add(&mut self, to: Known, fact: Fact, held: bool) -> Known {
        let depth = self.depth(to) + 1;
        self.all.push((to, depth, fact, held));
        self.all.len() as Known
    }
    fn depth(&self, known: Known) -> u32 {
        match known {
            0 => 0,
            n => self.all[n as usize - 1].1,
        }
    }
    fn walk(&self, mut known: Known) -> impl Iterator<Item = (Fact, bool)> + '_ {
        std::iter::from_fn(move || {
            let (before, _, fact, held) = *self.all.get((known as usize).checked_sub(1)?)?;
            known = before;
            Some((fact, held))
        })
    }
    fn has(&self, known: Known, fact: Fact) -> Option<bool> {
        self.walk(known)
            .find(|(f, _)| *f == fact)
            .map(|(_, held)| held)
    }
    /// The numbers that a value can still be, if that is known.
    fn numbers(&self, known: Known, value: Value) -> Option<Vec<u32>> {
        let mut asked = Vec::new();
        let list = self.walk(known).find_map(|(fact, held)| match fact {
            Fact::Asked(v, Is::Equal, Key::Number(k)) if held && v == value => Some(vec![k]),
            Fact::OneOf(v, list) if v == value => Some(self.lists[list as usize].clone()),
            Fact::Asked(v, is, Key::Number(k)) if v == value => {
                asked.push((is, k, held));
                None
            }
            _ => None,
        });
        let mut list = list?;
        list.retain(|n| asked.iter().all(|&(is, k, held)| holds(*n, is, k) == held));
        Some(list)
    }
    /// What both know.
    fn meet(&mut self, mut a: Known, mut b: Known) -> Known {
        let ends = [a, b];
        let (mut only_a, mut only_b) = (Vec::new(), HashSet::new());
        while a != b {
            if self.depth(a) >= self.depth(b) {
                let (before, _, fact, held) = self.all[a as usize - 1];
                only_a.push((fact, held));
                a = before;
            } else {
                let (before, _, fact, held) = self.all[b as usize - 1];
                only_b.insert((fact, held));
                b = before;
            }
        }
        let mut known = a;
        for (fact, held) in only_a.into_iter().rev() {
            if only_b.contains(&(fact, held)) {
                known = self.add(known, fact, held);
            }
        }
        // Where one knows this number and the other that one, it is one of the two.
        let mut values: Vec<Value> = only_b
            .iter()
            .filter_map(|(fact, held)| match fact {
                Fact::Asked(v, Is::Equal, Key::Number(_)) if *held => Some(*v),
                Fact::OneOf(v, _) => Some(*v),
                _ => None,
            })
            .collect();
        values.sort_unstable();
        values.dedup();
        for value in values {
            let [one, other] = ends.map(|end| self.numbers(end, value));
            if let (Some(mut list), Some(other)) = (one, other) {
                list.extend(other);
                list.sort_unstable();
                list.dedup();
                // The gain is in lists of protocols, and those are short.
                if list.len() <= 16 {
                    self.lists.push(list);
                    let list = self.lists.len() as u32 - 1;
                    known = self.add(known, Fact::OneOf(value, list), true);
                }
            }
        }
        known
    }
}

/// How a question about a value comes out, if that is known.
fn decide(
    facts: &Facts,
    values: &Values,
    known: Known,
    a: Value,
    is: Is,
    key: Key,
) -> Option<bool> {
    if a == NONE || key == Key::Value(NONE) {
        return None;
    }
    if let Key::Number(k) = key {
        if let Some(a) = values.constant(a) {
            return Some(holds(a, is, k));
        }
        if let Some(list) = facts.numbers(known, a) {
            let mut answers = list.iter().map(|a| holds(*a, is, k));
            let first = answers.next();
            if first.is_some() && answers.all(|answer| Some(answer) == first) {
                return first;
            }
        }
    }
    facts.has(known, Fact::Asked(a, is, key))
}
fn holds(a: u32, is: Is, k: u32) -> bool {
    match is {
        Is::Equal => a == k,
        Is::Greater => a > k,
        Is::AtLeast => a >= k,
        Is::Shares => a & k != 0,
    }
}

/// What is known where a node starts.
#[derive(Clone)]
struct Start {
    registers: Registers,
    known: Known,
}

/// The question that a node asks when it starts like this.
struct Question {
    a: Value,
    key: Key,
    after: Registers,
}

impl Graph {
    pub fn new(tree: &Tree) -> Graph {
        let leaf = |no| Node {
            ops: Vec::new(),
            is: Is::Equal,
            with: With::Number(no),
            yes: 0,
            no: 0,
            acts: true,
        };
        let mut graph = Graph {
            nodes: vec![leaf(0), leaf(1)],
            root: NO,
            known: HashMap::new(),
            loops: false,
        };
        graph.root = graph.lower(tree, YES, NO);
        graph
    }

    fn intern(&mut self, node: Node) -> Id {
        if let Some(&id) = self.known.get(&node) {
            return id;
        }
        self.nodes.push(node.clone());
        let id = self.nodes.len() - 1;
        self.known.insert(node, id);
        id
    }

    fn lower(&mut self, tree: &Tree, yes: Id, no: Id) -> Id {
        match tree {
            Tree::Always(true) => yes,
            Tree::Always(false) => no,
            Tree::Not(t) => self.lower(t, no, yes),
            Tree::All(list) => list.iter().rev().fold(yes, |yes, t| self.lower(t, yes, no)),
            Tree::Any(list) => list.iter().rev().fold(no, |no, t| self.lower(t, yes, no)),
            Tree::Test(ops, is, with) => self.intern(Node {
                ops: ops.clone(),
                is: *is,
                with: *with,
                yes,
                no,
                acts: false,
            }),
            Tree::Do(ops) => self.act(ops.clone(), yes),
            Tree::Loop(ops, wanted) => {
                self.loops = true;
                self.intern(Node {
                    ops: ops.clone(),
                    is: Is::Equal,
                    with: With::Number(*wanted),
                    yes,
                    no,
                    acts: true,
                })
            }
        }
    }
    /// A node that only does something: it asks a question with the same way on for both answers.
    fn act(&mut self, ops: Vec<Op>, next: Id) -> Id {
        self.intern(Node {
            ops,
            is: Is::Equal,
            with: With::Number(0),
            yes: next,
            no: next,
            acts: true,
        })
    }

    /// The nodes that can be reached, each before those that it leads to.
    fn order(&self) -> Vec<Id> {
        let mut order = Vec::new();
        let mut seen = vec![false; self.nodes.len()];
        let mut stack = vec![(self.root, 0)];
        while let Some((id, step)) = stack.pop() {
            if step == 0 {
                if id <= YES || std::mem::replace(&mut seen[id], true) {
                    continue;
                }
                stack.push((id, 1));
                stack.push((self.nodes[id].yes, 0));
                stack.push((self.nodes[id].no, 0));
            } else {
                order.push(id);
            }
        }
        order.reverse();
        order
    }

    fn question(&self, id: Id, registers: &Registers, values: &mut Values) -> Question {
        let node = &self.nodes[id];
        let mut after = registers.clone();
        // It loads what it needs, and counts on nothing in the two registers.
        after.a = NONE;
        after.x = NONE;
        for op in &node.ops {
            after.after(*op, values);
        }
        let key = match node.with {
            With::Number(k) => Key::Number(k),
            With::X => match values.constant(after.x) {
                Some(k) => Key::Number(k),
                None => Key::Value(after.x),
            },
        };
        Question {
            a: after.a,
            key,
            after,
        }
    }

    /// Lead every node past the questions whose answer is known by then, and put together what is
    /// the same.
    fn shorten(&mut self) -> bool {
        let mut values = Values::default();
        let mut facts = Facts::default();
        let mut starts: Vec<Option<Start>> = vec![None; self.nodes.len()];
        starts[self.root] = Some(Start {
            registers: Registers::start(&mut values),
            known: 0,
        });
        let mut changed = false;
        // The start too can be past a question.
        let start = starts[self.root].clone();
        if let Some(start) = &start {
            let to = self.past(self.root, start, &mut values, &facts);
            if to != self.root {
                self.root = to;
                return true;
            }
        }
        for id in self.order() {
            let Some(start) = starts[id].clone() else {
                continue;
            };
            let question = self.question(id, &start.registers, &mut values);
            let known = start.known;
            let mut ways = [self.nodes[id].yes, self.nodes[id].no];
            let one = self.nodes[id].acts && ways[0] == ways[1];
            for (way, to) in ways.iter_mut().enumerate() {
                let known = if one {
                    known
                } else {
                    let asked = Fact::Asked(question.a, self.nodes[id].is, question.key);
                    facts.add(known, asked, way == 0)
                };
                let end = Start {
                    registers: question.after.clone(),
                    known,
                };
                *to = self.past(*to, &end, &mut values, &facts);
                if *to > YES {
                    match &mut starts[*to] {
                        Some(start) => {
                            start.known = facts.meet(start.known, end.known);
                            start.registers.meet(&end.registers, *to, &mut values);
                        }
                        none => *none = Some(end),
                    }
                }
            }
            if ways != [self.nodes[id].yes, self.nodes[id].no] {
                self.nodes[id].yes = ways[0];
                self.nodes[id].no = ways[1];
                changed = true;
            }
        }
        self.merge() || changed
    }

    /// Where a way that starts at this node ends up, when what is known answers its question.
    fn past(&self, mut id: Id, start: &Start, values: &mut Values, facts: &Facts) -> Id {
        while id > YES && !self.nodes[id].acts {
            let question = self.question(id, &start.registers, values);
            let node = &self.nodes[id];
            let answer = if node.yes == node.no {
                Some(true)
            } else {
                decide(
                    facts,
                    values,
                    start.known,
                    question.a,
                    node.is,
                    question.key,
                )
            };
            match answer {
                Some(yes) => id = if yes { node.yes } else { node.no },
                None => break,
            }
        }
        id
    }

    /// Nodes that ask the same and go on the same are one.
    fn merge(&mut self) -> bool {
        self.known.clear();
        let mut to: HashMap<Id, Id> = HashMap::new();
        let mut changed = false;
        for id in self.order().into_iter().rev() {
            let of = |id: Id| to.get(&id).copied().unwrap_or(id);
            let (yes, no) = (of(self.nodes[id].yes), of(self.nodes[id].no));
            self.nodes[id].yes = yes;
            self.nodes[id].no = no;
            let node = self.nodes[id].clone();
            match self.known.get(&node) {
                Some(&other) => {
                    to.insert(id, other);
                    changed = true;
                }
                None => {
                    self.known.insert(node, id);
                }
            }
        }
        if let Some(&other) = to.get(&self.root) {
            self.root = other;
        }
        changed
    }

    /// In a row of questions where each answer but the last ends the row at the same place, ask
    /// all that are about one value together, so that it is loaded once.
    fn gather(&mut self) -> bool {
        let mut values = Values::default();
        let order = self.order();
        let mut comes = vec![0u32; self.nodes.len()];
        for &id in &order {
            comes[self.nodes[id].yes] += 1;
            comes[self.nodes[id].no] += 1;
        }
        let mut changed = false;
        let mut done = HashSet::new();
        for &first in &order {
            let node = &self.nodes[first];
            if node.acts || done.contains(&first) {
                continue;
            }
            for end in [node.yes, node.no] {
                // Whether the row goes on with `no`, where the answer ends it with `yes`.
                let with_no = |id: Id| {
                    let node = &self.nodes[id];
                    match (node.yes == end, node.no == end) {
                        _ if node.acts => None,
                        (true, false) => Some(true),
                        (false, true) => Some(false),
                        _ => None,
                    }
                };
                let mut row = Vec::new();
                let mut at = first;
                while let Some(with_no) = with_no(at) {
                    row.push((at, with_no));
                    let node = &self.nodes[at];
                    at = if with_no { node.no } else { node.yes };
                    if at <= YES || comes[at] != 1 {
                        break;
                    }
                }
                if row.len() < 3 {
                    continue;
                }
                let mut sorted: Vec<Vec<(Id, bool)>> = Vec::new();
                let mut place: HashMap<Value, usize> = HashMap::new();
                for &one in &row {
                    let a = self.question(one.0, &Registers::empty(), &mut values).a;
                    let at = *place.entry(a).or_insert_with(|| {
                        sorted.push(Vec::new());
                        sorted.len() - 1
                    });
                    sorted[at].push(one);
                }
                let sorted: Vec<(Id, bool)> = sorted.concat();
                done.extend(row.iter().map(|(id, _)| *id));
                if sorted == row {
                    continue;
                }
                changed = true;
                let content: Vec<_> = sorted
                    .iter()
                    .map(|&(id, with_no)| {
                        let n = &self.nodes[id];
                        (n.ops.clone(), n.is, n.with, with_no)
                    })
                    .collect();
                let on: Vec<Id> = row
                    .iter()
                    .map(|&(id, with_no)| {
                        let n = &self.nodes[id];
                        if with_no {
                            n.no
                        } else {
                            n.yes
                        }
                    })
                    .collect();
                for ((&(id, _), on), (ops, is, with, with_no)) in row.iter().zip(on).zip(content) {
                    let (yes, no) = if with_no { (end, on) } else { (on, end) };
                    self.nodes[id] = Node {
                        ops,
                        is,
                        with,
                        yes,
                        no,
                        acts: false,
                    };
                }
                break;
            }
        }
        changed
    }

    pub fn optimize(&mut self) {
        if self.loops {
            return;
        }
        // Each round makes it smaller or puts it in order, so this ends by itself; the limit is
        // for a filter of thousands of parts, where the last few are not worth the time.
        for _ in 0..30 {
            let shorter = self.shorten();
            if !shorter && !self.gather() {
                break;
            }
        }
        for _ in 0..10 {
            self.leave_out();
            if !self.merge() {
                break;
            }
        }
    }

    /// Leave out what loads a register with what it holds, and then what nobody looks at.
    fn leave_out(&mut self) {
        let mut values = Values::default();
        let order = self.order();
        let mut starts: Vec<Option<Registers>> = vec![None; self.nodes.len()];
        starts[self.root] = Some(Registers::start(&mut values));
        for &id in &order {
            let Some(mut registers) = starts[id].clone() else {
                continue;
            };
            // The whole of it may be there already from an earlier question.
            let node = &self.nodes[id];
            let question = self.question(id, &registers, &mut values);
            let keeps = node.ops.iter().any(|op| matches!(op, Op::Keep(_)));
            let there = question.a != NONE
                && question.a == registers.a
                && (node.with != With::X || question.after.x == registers.x);
            if there && !keeps {
                self.nodes[id].ops.clear();
            }
            let mut ops = Vec::new();
            for &op in &self.nodes[id].ops {
                let before = registers.clone();
                registers.after(op, &mut values);
                let same = match op {
                    Op::A(_) | Op::Sum(..) | Op::Negate | Op::ToA => registers.a != NONE,
                    Op::X(_) | Op::ToX => registers.x != NONE,
                    _ => false,
                };
                if !(same && registers == before) {
                    ops.push(op);
                }
            }
            self.nodes[id].ops = ops;
            for to in [self.nodes[id].yes, self.nodes[id].no] {
                match &mut starts[to] {
                    Some(start) => start.meet(&registers, to, &mut values),
                    none => *none = Some(registers.clone()),
                }
            }
        }
        // From the end back: which registers and places are looked at later.
        let mut wanted = vec![0u32; self.nodes.len()];
        const A: u32 = 1 << 16;
        const X: u32 = 1 << 17;
        for &id in order.iter().rev() {
            let node = &self.nodes[id];
            let mut live = wanted[node.yes] | wanted[node.no];
            if node.yes != node.no {
                live |= A;
                if node.with == With::X {
                    live |= X;
                }
            }
            let mut ops = Vec::new();
            for &op in node.ops.iter().rev() {
                let (makes, needs) = match op {
                    Op::A(Source::Beyond(..)) => (A, X),
                    Op::A(Source::Place(n)) => (A, 1 << n),
                    Op::A(_) => (A, 0),
                    Op::X(Source::Place(n)) => (X, 1 << n),
                    Op::X(_) => (X, 0),
                    Op::Keep(n) => (1 << n, A),
                    Op::Sum(_, With::X) => (A, A | X),
                    Op::Sum(..) | Op::Negate => (A, A),
                    Op::ToX => (X, A),
                    Op::ToA => (A, X),
                    Op::Jump(_) | Op::JumpIf(..) => (0, A),
                };
                if live & makes != 0 {
                    live = live & !makes | needs;
                    ops.push(op);
                }
            }
            ops.reverse();
            wanted[id] = live;
            self.nodes[id].ops = ops;
        }
    }

    /// `true` if no packet can match.
    pub fn is_empty(&self) -> bool {
        self.root == NO
    }

    /// The program. `take` is what it returns for a packet that matches.
    pub fn program(&self, take: u32) -> Vec<Insn> {
        // Each node stands before those it leads to, with the one for `yes` nearest.
        let mut order = Vec::new();
        let mut seen = vec![false; self.nodes.len()];
        let mut stack = vec![(self.root, false)];
        while let Some((id, done)) = stack.pop() {
            if done {
                order.push(id);
                continue;
            }
            if std::mem::replace(&mut seen[id], true) {
                continue;
            }
            stack.push((id, true));
            if id > YES {
                stack.push((self.nodes[id].yes, false));
                stack.push((self.nodes[id].no, false));
            }
        }
        // Built from its end, where every place to go to is known already.
        let mut back: Vec<Insn> = Vec::new();
        let mut place = vec![0usize; self.nodes.len()];
        for id in order {
            if id <= YES {
                back.push(Insn::new(bpf::RET, if id == YES { take } else { 0 }));
                place[id] = back.len();
                continue;
            }
            let node = &self.nodes[id];
            let (yes, no) = (place[node.yes], place[node.no]);
            if yes == no {
                if yes != back.len() {
                    back.push(Insn::new(bpf::JMP | bpf::JA, (back.len() - yes) as u32));
                }
            } else {
                // A jump on a condition reaches 255 instructions; a plain one all.
                let mut near = |to: usize, spare: usize| {
                    if back.len() + spare - to > 255 {
                        back.push(Insn::new(bpf::JMP | bpf::JA, (back.len() - to) as u32));
                        back.len()
                    } else {
                        to
                    }
                };
                let no = near(no, 1);
                let yes = near(yes, 0);
                let code = match node.is {
                    Is::Equal => bpf::JEQ,
                    Is::Greater => bpf::JGT,
                    Is::AtLeast => bpf::JGE,
                    Is::Shares => bpf::JSET,
                };
                let (x, k) = match node.with {
                    With::Number(k) => (0, k),
                    With::X => (bpf::X, 0),
                };
                back.push(Insn {
                    code: bpf::JMP | code | x,
                    jt: (back.len() - yes) as u8,
                    jf: (back.len() - no) as u8,
                    k,
                });
            }
            back.extend(node.ops.iter().rev().map(|op| instruction(*op)));
            place[id] = back.len();
        }
        back.reverse();
        back
    }
}

fn instruction(op: Op) -> Insn {
    let load = |class: u16, from: Source| match from {
        Source::At(size, k) => Insn::new(class | size.code() | bpf::ABS, k),
        Source::Beyond(size, k) => Insn::new(class | size.code() | bpf::IND, k),
        Source::Length => Insn::new(class | bpf::LEN, 0),
        Source::Number(k) => Insn::new(class | bpf::IMM, k),
        Source::Place(n) => Insn::new(class | bpf::MEM, n.into()),
        Source::HeaderAt(k) => Insn::new(class | bpf::B | bpf::MSH, k),
    };
    match op {
        Op::A(from) => load(bpf::LD, from),
        Op::X(from) => load(bpf::LDX, from),
        Op::Keep(n) => Insn::new(bpf::ST, n.into()),
        Op::Sum(sum, With::Number(k)) => Insn::new(bpf::ALU | sum, k),
        Op::Sum(sum, With::X) => Insn::new(bpf::ALU | sum | bpf::X, 0),
        Op::Negate => Insn::new(bpf::ALU | bpf::NEG, 0),
        Op::ToX => Insn::new(bpf::MISC | bpf::TAX, 0),
        Op::ToA => Insn::new(bpf::MISC | bpf::TXA, 0),
        Op::Jump(by) => Insn::new(bpf::JMP | bpf::JA, by as u32),
        Op::JumpIf(k, by) => Insn {
            code: bpf::JMP | bpf::JEQ,
            jt: by,
            jf: 0,
            k,
        },
    }
}
