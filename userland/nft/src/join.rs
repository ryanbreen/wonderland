//! `-o`: rules of a chain that follow each other and ask for the same things become one rule with a
//! set or a map, which the kernel looks up in one step.
//!
//! Rules are joined only where the one rule does the same as the many. Each of them has to ask only
//! whether something has some value, and to ask it before it does anything. What a packet can meet in
//! two of them ends the group, except where both say the same and end the rules for the packet. So
//! does a rule after which the packet can come on with something else in what is asked for: one that
//! jumps to a chain, or that ends the tracking. The joined rule is compiled before it is taken, and
//! where that is not possible, the rules stay.
use crate::ast::*;
use crate::kernel::State;
use crate::kx::ACCEPT;
use crate::kx::DROP;
use crate::make::{constant, plain_type, wide_ends, Maker, World};
use crate::names::Names;
use crate::parse::Source;
use crate::report::Lines;
use crate::types::{self, Shown};
use std::collections::{BTreeMap, HashSet};

/// The most elements that lists in one rule may give together.
const MOST: usize = 4096;

/// What a value covers, for each part of a key.
type Ends = Vec<(u128, u128)>;

/// One element of the set to be: the values of a rule, and where they lead.
#[derive(Clone)]
struct Row {
    values: Vec<Expr>,
    ends: Ends,
    /// From a map of verdicts that the rule had.
    verdict: Option<Expr>,
    counter: Option<Stmt>,
}

/// How a rule ends.
#[derive(Clone, PartialEq)]
enum End {
    /// With this verdict, or with none.
    Verdict(Option<Expr>),
    /// Each element has its own.
    Verdicts,
    Nat(Translation, Target),
}

/// A rule that can be joined.
struct Shape {
    /// What it asks for, and the values that it takes.
    asks: Vec<Expr>,
    rows: Vec<Row>,
    /// What it does between the questions and its end.
    does: Vec<Stmt>,
    end: End,
}

fn is_counter(stmt: &Stmt) -> bool {
    matches!(stmt.act, Act::Counter { .. })
}
/// Whether two rules do the same. What counters have counted is added up later.
fn same_acts(a: &[Stmt], b: &[Stmt]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a == b || is_counter(a) && is_counter(b))
}
/// Whether no later rule sees a packet that met this one.
fn is_final(does: &[Stmt], end: &End) -> bool {
    match end {
        End::Verdict(Some(e)) => matches!(e.node, Node::Verdict(ACCEPT | DROP, _)),
        End::Verdict(None) => does.iter().any(|s| matches!(s.act, Act::Reject(_) | Act::Nat(..))),
        _ => false,
    }
}

/// A verdict with no rules of its own inside.
fn is_plain(verdict: &Expr) -> bool {
    match &verdict.node {
        Node::Verdict(_, None) => true,
        Node::Verdict(_, Some(goal)) => matches!(goal.node, Node::Symbol(_) | Node::Text(..)),
        _ => false,
    }
}

/// Whether the rules of another chain see the packet.
fn is_away(verdict: &Expr) -> bool {
    matches!(verdict.node, Node::Verdict(_, Some(_)))
}

/// What can be asked for in a set beside something else.
fn is_field(e: &Expr) -> bool {
    match &e.node {
        // It has another value each time.
        Node::Meta(key) if key.word == "random" => false,
        Node::Payload(_) | Node::Meta(_) | Node::Ct(..) | Node::Rt(_) | Node::Socket(..) => true,
        Node::Exthdr(x) => !x.present,
        Node::Fib { check, .. } => !check,
        _ => false,
    }
}
fn is_state(e: &Expr) -> bool {
    matches!(e.node, Node::Ct(key, None) if key.word == "state")
}

/// Whether a value is one state, which is asked for in the same way by itself and in a set.
fn is_one_state(ask: &Expr, ends: (u128, u128)) -> bool {
    is_state(ask) && ends.0 == ends.1 && ends.0.is_power_of_two()
}

/// A value, if it is one that a set can hold.
fn value(names: &Names, ask: &Expr, e: &Expr) -> Option<(u128, u128)> {
    let part = plain_type(&ask.node).0.first().copied()?;
    if matches!(&e.node, Node::Symbol(word) if word == "exists" || word == "missing") {
        return None;
    }
    let is_one = matches!(e.node, Node::Symbol(_) | Node::Number(_) | Node::Text(..) | Node::Prefix(..) | Node::Range(..));
    let read = constant(names, e, part).ok().filter(|_| is_one)?;
    wide_ends(&read, part)
}

fn row(names: &Names, asks: &[Expr], values: Vec<Expr>) -> Option<Row> {
    if asks.len() != values.len() {
        return None;
    }
    let ends = asks.iter().zip(&values).map(|(ask, e)| value(names, ask, e)).collect::<Option<_>>()?;
    Some(Row { values, ends, verdict: None, counter: None })
}

/// The rows of a set or a map in a rule.
fn rows(names: &Names, asks: &[Expr], elems: &[Elem], is_map: bool) -> Option<Vec<Row>> {
    let read = |elem: &Elem| {
        if elem.timeout.is_some() || elem.expires.is_some() || elem.comment.is_some() || elem.data.is_some() != is_map {
            return None;
        }
        let values = match &elem.key.node {
            Node::Concat(parts) => parts.clone(),
            _ => vec![elem.key.clone()],
        };
        let counter = match &elem.counters[..] {
            [] => None,
            [one] if is_map && is_counter(one) => Some(one.clone()),
            _ => return None,
        };
        let verdict = elem.data.clone();
        if verdict.as_ref().is_some_and(|v| !is_plain(v)) {
            return None;
        }
        Some(Row { verdict, counter, ..row(names, asks, values)? })
    };
    if elems.len() > MOST { None } else { elems.iter().map(read).collect() }
}

/// The parts of a key.
fn asks(e: &Expr) -> Option<Vec<Expr>> {
    let parts = match &e.node {
        Node::Concat(parts) => parts.clone(),
        _ => vec![e.clone()],
    };
    parts.iter().all(is_field).then_some(parts)
}

impl Shape {
    fn of(names: &Names, rule: &Rule) -> Option<Self> {
        let mut shape = Self { asks: Vec::new(), rows: Vec::new(), does: Vec::new(), end: End::Verdict(None) };
        let count = rule.stmts.len();
        for (n, stmt) in rule.stmts.iter().enumerate() {
            let is_last = n + 1 == count;
            match &stmt.act {
                Act::Match(rel @ (Rel::Implicit | Rel::Eq), left, right) if shape.does.is_empty() => {
                    shape.question(names, *rel, left, right)?;
                }
                Act::Verdict(Expr { node: Node::Map(key, to), .. }) if is_last && shape.does.is_empty() => {
                    let Node::Set(elems) = &to.node else { return None };
                    let asks = asks(key)?;
                    let more = rows(names, &asks, elems, true)?;
                    shape.with(asks, more)?;
                    shape.end = End::Verdicts;
                }
                Act::Verdict(e) if is_last && is_plain(e) => shape.end = End::Verdict(Some(e.clone())),
                Act::Nat(kind @ (Translation::Snat | Translation::Dnat), target) if is_last && target.addr.is_some() => {
                    shape.end = End::Nat(*kind, target.clone());
                }
                Act::Nat(kind @ Translation::Redirect, target) if is_last && target.port.is_some() => {
                    shape.end = End::Nat(*kind, target.clone());
                }
                Act::Counter { .. } | Act::Log(_, None) | Act::Reject(_) | Act::Notrack => shape.does.push(stmt.clone()),
                Act::Nat(Translation::Masquerade | Translation::Redirect, _) if is_last => shape.does.push(stmt.clone()),
                _ => return None,
            }
        }
        if let End::Nat(_, target) = &shape.end {
            let is_value = |e: &Option<Expr>| {
                e.as_ref().is_none_or(|e| matches!(e.node, Node::Symbol(_) | Node::Number(_) | Node::Text(..) | Node::Range(..)))
            };
            if !shape.does.is_empty() || !is_value(&target.addr) || !is_value(&target.port) {
                return None;
            }
        }
        // A question that is asked twice has two answers.
        let is_twice = shape.asks.iter().enumerate().any(|(n, a)| shape.asks[..n].contains(a));
        (!shape.rows.is_empty() && !is_twice).then_some(shape)
    }

    fn question(&mut self, names: &Names, rel: Rel, left: &Expr, right: &Expr) -> Option<()> {
        // A mask makes one key, and has no place beside others.
        let asks = match &left.node {
            Node::Binary(Op::And, of, by) if rel == Rel::Eq && is_field(of) && by.is_constant() => vec![left.clone()],
            _ => asks(left)?,
        };
        // Some of the bits, which is not one value. A connection has only one state.
        let is_bits = rel == Rel::Implicit && asks.iter().any(|a| plain_type(&a.node).first().ty.is_mask() && !is_state(a));
        let values = match &right.node {
            Node::Set(elems) => rows(names, &asks, elems, false)?,
            _ if is_bits => return None,
            Node::List(items) if rel == Rel::Implicit && is_state(left) => {
                items.iter().map(|i| row(names, &asks, vec![i.clone()])).collect::<Option<_>>()?
            }
            _ => vec![row(names, &asks, vec![right.clone()])?],
        };
        let is_odd = |ask: &Expr, ends| is_state(ask) && !is_one_state(ask, ends);
        if rel == Rel::Implicit && values.iter().any(|r| asks.iter().zip(&r.ends).any(|(a, e)| is_odd(a, *e))) {
            return None;
        }
        self.with(asks, values)
    }

    /// Whether what is asked for can be another thing when a later rule asks.
    fn changes(&self) -> bool {
        let is_away = match &self.end {
            End::Verdict(verdict) => verdict.as_ref().is_some_and(is_away),
            End::Verdicts => self.rows.iter().filter_map(|r| r.verdict.as_ref()).any(is_away),
            End::Nat(..) => false,
        };
        is_away || self.does.iter().any(|s| s.act == Act::Notrack) && !is_final(&self.does, &self.end)
    }

    /// Ask for more: each of the new values beside each of those that are there.
    fn with(&mut self, asks: Vec<Expr>, more: Vec<Row>) -> Option<()> {
        self.asks.extend(asks);
        let is_masked = self.asks.len() > 1 && self.asks.iter().any(|a| !is_field(a));
        if is_masked || more.is_empty() || self.rows.len().max(1) * more.len() > MOST {
            return None;
        }
        if self.rows.is_empty() {
            self.rows = more;
            return Some(());
        }
        let pair = |a: &Row, b: &Row| {
            let mut one = b.clone();
            one.values.splice(..0, a.values.iter().cloned());
            one.ends.splice(..0, a.ends.iter().copied());
            one
        };
        self.rows = self.rows.iter().flat_map(|a| more.iter().map(move |b| pair(a, b))).collect();
        Some(())
    }

    /// Put the questions in the order of another rule, if it asks the same.
    fn order(&mut self, as_in: &[Expr]) -> Option<()> {
        if self.asks == as_in {
            return Some(());
        }
        let places = as_in.iter().map(|a| self.asks.iter().position(|b| a == b)).collect::<Option<Vec<_>>>()?;
        if places.len() != self.asks.len() {
            return None;
        }
        for row in &mut self.rows {
            row.values = places.iter().map(|p| row.values[*p].clone()).collect();
            row.ends = places.iter().map(|p| row.ends[*p]).collect();
        }
        self.asks = as_in.to_vec();
        Some(())
    }

    /// Give each element its verdict, and its counter, which then counts for it alone.
    fn spread(&mut self) -> Option<()> {
        if self.end == End::Verdicts {
            return Some(());
        }
        let End::Verdict(Some(verdict)) = &self.end else { return None };
        let counter = match &self.does[..] {
            [] => None,
            [one] if matches!(one.act, Act::Counter { packets: 0, bytes: 0 }) || is_counter(one) && self.rows.len() == 1 => Some(one.clone()),
            _ => return None,
        };
        for row in &mut self.rows {
            (row.verdict, row.counter) = (Some(verdict.clone()), counter.clone());
        }
        self.does.clear();
        self.end = End::Verdicts;
        Some(())
    }
}

/// What the elements of a group cover, to find two that a packet could both meet.
#[derive(Default)]
struct Covered {
    /// For a key of one part, the last value of each element by its first.
    one: BTreeMap<u128, u128>,
    /// For a longer key, those of single values, and the others.
    exact: HashSet<Vec<u128>>,
    wide: Vec<Ends>,
}

impl Covered {
    /// Whether something in it has a value of these too.
    fn meets(&self, ends: &Ends) -> bool {
        if let [(low, high)] = ends[..] {
            return self.one.range(..=high).next_back().is_some_and(|(_, last)| *last >= low);
        }
        let touches = |a: &Ends| a.iter().zip(ends).all(|(a, b)| a.0 <= b.1 && b.0 <= a.1);
        if self.wide.iter().any(touches) {
            return true;
        }
        if ends.iter().all(|e| e.0 == e.1) {
            return self.exact.contains(&ends.iter().map(|e| e.0).collect::<Vec<_>>());
        }
        self.exact.iter().any(|a| a.iter().zip(ends).all(|(n, b)| b.0 <= *n && *n <= b.1))
    }
    /// Whether a value of one part is all in it.
    fn holds(&self, ends: &Ends) -> bool {
        self.one.range(..=ends[0].0).next_back().is_some_and(|(_, last)| *last >= ends[0].1)
    }
    fn add(&mut self, ends: &Ends) {
        if let [(low, high)] = ends[..] {
            // What touches something that is there makes one with it.
            let (mut first, mut last) = (low, high);
            while let Some((a, b)) = self.one.range(..=high).next_back().filter(|(_, b)| **b >= low).map(|(a, b)| (*a, *b)) {
                self.one.remove(&a);
                (first, last) = (first.min(a), last.max(b));
            }
            self.one.insert(first, last);
        } else if ends.iter().all(|e| e.0 == e.1) {
            self.exact.insert(ends.iter().map(|e| e.0).collect());
        } else {
            self.wide.push(ends.clone());
        }
    }
}

/// Rules that become one.
struct Group {
    shape: Shape,
    covered: Covered,
    /// How many rules it holds.
    count: usize,
    /// The ends of its translations, one for each row.
    targets: Vec<Target>,
    /// The last rule changes things for those after it.
    is_last: bool,
}

impl Group {
    fn new(shape: Shape) -> Option<Self> {
        let is_last = shape.changes();
        let mut group = Self { covered: Covered::default(), count: 1, targets: Vec::new(), shape, is_last };
        let is_final = is_final(&group.shape.does, &group.shape.end) && group.shape.asks.len() == 1;
        for row in &group.shape.rows {
            if group.covered.meets(&row.ends) && !is_final {
                return None;
            }
            group.covered.add(&row.ends);
        }
        if let End::Nat(_, target) = &group.shape.end {
            group.targets = vec![target.clone(); group.shape.rows.len()];
        }
        Some(group)
    }

    /// Take one more rule, or give it back.
    fn take(&mut self, mut next: Shape) -> std::result::Result<(), Shape> {
        if self.is_last || next.order(&self.shape.asks).is_none() {
            return Err(next);
        }
        let is_last = next.changes();
        let ours = &mut self.shape;
        let is_same = match (&ours.end, &next.end) {
            (End::Nat(a, x), End::Nat(b, y)) => {
                let is_alike = a == b && x.family == y.family && x.flags == y.flags && x.addr.is_some() == y.addr.is_some() && x.port.is_some() == y.port.is_some();
                if !is_alike {
                    return Err(next);
                }
                true
            }
            (a, b) => a == b && *a != End::Verdicts && same_acts(&ours.does, &next.does),
        };
        let may_meet = is_same && is_final(&ours.does, &ours.end) && ours.asks.len() == 1;
        if !may_meet && next.rows.iter().any(|r| self.covered.meets(&r.ends)) {
            return Err(next);
        }
        // Two values in the rule itself that meet each other.
        let mut own = Covered::default();
        for row in &next.rows {
            if own.meets(&row.ends) && !may_meet {
                return Err(next);
            }
            own.add(&row.ends);
        }
        if !is_same {
            let (mut a, mut b) = (ours.clone_ends(), next.clone_ends());
            let is_possible = a.spread().is_some() && b.spread().is_some();
            // Either every element counts, or none does.
            let counts = |s: &Shape| s.rows.iter().filter(|r| r.counter.is_some()).count();
            let (n, all) = (counts(&a) + counts(&b), a.rows.len() + b.rows.len());
            if !is_possible || n != 0 && n != all {
                return Err(next);
            }
            (*ours, next) = (a, b);
        } else {
            for (a, b) in ours.does.iter_mut().zip(&next.does) {
                if let (Act::Counter { packets, bytes }, Act::Counter { packets: p, bytes: b }) = (&mut a.act, &b.act) {
                    (*packets, *bytes) = (packets.saturating_add(*p), bytes.saturating_add(*b));
                }
            }
        }
        if let End::Nat(_, target) = &next.end {
            self.targets.extend(std::iter::repeat_n(target.clone(), next.rows.len()));
        }
        for row in next.rows {
            // No packet comes as far as a value that was there before.
            if !may_meet || !self.covered.holds(&row.ends) {
                self.covered.add(&row.ends);
                ours.rows.push(row);
            }
        }
        (self.count, self.is_last) = (self.count + 1, is_last);
        Ok(())
    }

    /// The one rule for all.
    fn rule(&self, at: Span) -> Rule {
        let Shape { asks, rows, does, end } = &self.shape;
        let one = |mut all: Vec<Expr>| match all.len() {
            1 => all.remove(0),
            _ => {
                let span = all.iter().fold(all[0].at, |a, b| a.to(b.at));
                Expr::new(Node::Concat(all), span)
            }
        };
        let elem = |n: usize, row: &Row| {
            let mut elem = Elem::new(one(row.values.clone()));
            elem.data = match end {
                End::Verdict(_) => None,
                End::Verdicts => row.verdict.clone(),
                End::Nat(..) => {
                    let target = &self.targets[n];
                    Some(one([&target.addr, &target.port].into_iter().flatten().cloned().collect()))
                }
            };
            elem.counters = row.counter.iter().cloned().collect();
            elem
        };
        let key = one(asks.clone());
        let is_set = rows.len() > 1 || !matches!(end, End::Verdict(_)) || asks.len() > 1;
        let elems = rows.iter().enumerate().map(|(n, row)| elem(n, row)).collect();
        let place = rows.iter().flat_map(|r| &r.values).fold(Span::default(), |a, e| if a.line == 0 { e.at } else { a });
        let elems = Expr::new(Node::Set(elems), place);
        let stmt = |act: Act| Stmt { act, at };
        let mut stmts = Vec::new();
        match end {
            End::Verdict(verdict) => {
                // One value of several bits is all of them, as it is in a set.
                let is_exact = !is_set && plain_type(&key.node).first().ty.is_mask() && !is_one_state(&key, rows[0].ends[0]);
                let rel = if !is_exact && (is_field(&key) || asks.len() > 1) { Rel::Implicit } else { Rel::Eq };
                // One value that covers all others needs no set.
                let right = if is_set { elems } else { rows[0].values[0].clone() };
                stmts.push(stmt(Act::Match(rel, key, right)));
                stmts.extend(does.iter().cloned());
                stmts.extend(verdict.iter().map(|v| stmt(Act::Verdict(v.clone()))));
            }
            End::Verdicts => {
                let mut map = Expr::new(Node::Map(Box::new(key), Box::new(elems)), place);
                map.ty = Ty::one(&types::VERDICT, 0);
                stmts.push(stmt(Act::Verdict(map)));
            }
            End::Nat(kind, target) => {
                let family = target.family.or_else(|| asks.iter().find_map(family_of));
                let map = Some(Expr::new(Node::Map(Box::new(key), Box::new(elems)), place));
                let is_addr = target.addr.is_some();
                let target = Target { family, addr: map.clone().filter(|_| is_addr), port: map.filter(|_| !is_addr), flags: target.flags };
                stmts.push(stmt(Act::Nat(*kind, target)));
            }
        }
        Rule { at, stmts, comment: None, handle: None }
    }
}

impl Shape {
    fn clone_ends(&self) -> Self {
        let Self { asks, rows, does, end } = self;
        Self { asks: asks.clone(), rows: rows.clone(), does: does.clone(), end: end.clone() }
    }
}

/// The family of the address that a key has.
fn family_of(e: &Expr) -> Option<u8> {
    let Node::Payload(p) = &e.node else { return None };
    match p.header.filter(|_| p.tunnel.is_none())?.0.name {
        "ip" => Some(2),
        "ip6" => Some(10),
        _ => None,
    }
}

/// A place to compile in where no set has a name.
struct Alone<'a>(&'a Names);

impl World for Alone<'_> {
    fn names(&self) -> &Names {
        self.0
    }
    fn set(&self, _: u8, _: &str, _: &str) -> Option<Set> {
        None
    }
    fn no_set(&self, _: u8, _: &str, _: &str) -> String {
        String::new()
    }
}

fn is_possible(names: &Names, family: u8, table: &str, rule: &Rule) -> bool {
    Maker::new(&Alone(names), family, table, &mut (0, 0)).rule(rule).is_ok()
}

/// The lines of some rules, and the one rule for all of them.
#[derive(Debug)]
pub struct Joined {
    pub from: String,
    pub rule: String,
}

/// Join what can be joined in the chains that the commands bring. The answer says what was done.
pub fn join(state: &State, sources: &[Source], commands: &mut [Command]) -> Vec<Joined> {
    let mut told = Vec::new();
    let lines = Lines::of(sources);
    let printer = state.printer(Shown { stateless: true, ..Shown::default() });
    for command in commands {
        let Task::Table(_, path, table) = &mut command.task else { continue };
        for chain in &mut table.chains {
            let mut out: Vec<Rule> = Vec::new();
            let mut close = |held: Vec<Rule>, group: Option<Group>| {
                let joined = group.filter(|g| g.count > 1).map(|g| g.rule(held[0].at));
                let joined = joined.filter(|r| is_possible(&state.names, path.family(), &path.table.text, r));
                let Some(rule) = joined else { return out.extend(held) };
                told.push(Joined { from: held.iter().map(|r| lines.show(r.at)).collect(), rule: printer.rule(&rule) });
                out.push(rule);
            };
            let mut group: Option<Group> = None;
            let mut held: Vec<Rule> = Vec::new();
            for rule in std::mem::take(&mut chain.rules) {
                let shape = Shape::of(&state.names, &rule);
                let shape = match (&mut group, shape) {
                    (Some(group), Some(shape)) => match group.take(shape) {
                        Ok(()) => {
                            held.push(rule);
                            continue;
                        }
                        Err(shape) => Some(shape),
                    },
                    (_, shape) => shape,
                };
                close(std::mem::take(&mut held), group.take());
                group = shape.and_then(Group::new);
                held.push(rule);
            }
            close(held, group);
            chain.rules = out;
        }
    }
    told
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::next;
    use crate::parse::Parser;
    use crate::trips::made;
    use std::fmt::Write as _;

    const ASKS: &[&str] = &[
        "tcp dport 1", "tcp dport 2", "tcp dport 3", "tcp dport { 4, 5 }", "tcp dport 1-3", "tcp dport { 2-4, 6 }", "tcp dport != 2", "tcp sport 1", "tcp sport 2", "tcp sport { 1, 3 }",
        "ip saddr 10.0.0.1", "ip saddr 10.0.0.2", "ip saddr 10.0.0.0/30", "ip saddr { 10.0.0.3, 10.0.0.4/31 }", "ip daddr 10.0.0.1", "ip daddr 10.0.0.2", "ct state new", "ct state established,related", "ct state invalid",
        "ct state == new", "ct state { new, untracked }", "ct state untracked", "ct state 3", "ct state == 9",
        "meta mark 0", "meta mark 1", "meta mark 2", "meta mark { 1, 3 }", "meta mark 1-2", "meta mark != 1", "meta mark & 1 == 1", "meta mark & 1 == 0", "meta mark & 1 == { 0, 1 }",
        "tcp flags & (syn | ack) == syn", "tcp flags & (syn | ack) == ack", "tcp flags & (syn | ack) == { ack, 0 }", "ip saddr . tcp dport { 10.0.0.1 . 1, 10.0.0.2 . 2-4 }", "tcp flags syn", "tcp flags ack",
        "tcp flags == syn", "tcp flags { syn }", "tcp flags == ack", "tcp flags { syn, ack }", "tcp flags != syn", "tcp flags == 18", "tcp flags syn,ack",
        "ct status assured", "ct status == assured", "ct status { assured }", "ct status == snat", "ct status 20",
        "iifname \"e*\"", "iifname \"e1\"", "iifname f",
    ];
    const DOES: &[&str] = &["", "", "", "counter", "log prefix \"a\"", "meta mark set 5", "limit rate 1/second", "counter log", "notrack", "counter notrack"];
    const ENDS: &[&str] = &[
        "accept", "accept", "accept", "drop", "drop", "jump d", "jump d", "goto d", "return", "continue", "", "reject with tcp reset", "tcp dport vmap { 1 : accept, 2 : drop }", "tcp dport vmap { 3 : accept, 6 counter : jump d }",
        "meta mark vmap { 0 : jump d, 3 : drop }", "dnat to 10.0.0.9", "dnat to 10.0.0.8", "dnat to 10.0.0.8:80", "dnat to 10.0.0.9:81", "redirect to :80", "redirect to :81", "masquerade", "dnat to 10.0.0.5-10.0.0.7",
    ];
    /// Chains to begin with, and what is in the one that they lead to. Each of them has rules that
    /// can be joined, beside one that changes what the next one asks for.
    const KNOWN: &[(&str, &str)] = &[
        ("counter", "tcp flags == syn accept; tcp flags { syn } accept"),
        ("meta mark set 2", "meta mark 3 accept; meta mark 0 jump d; meta mark 1 accept; meta mark 2 drop"),
        ("counter", "ct state invalid counter notrack; ct state new counter notrack; ct state untracked counter notrack"),
    ];
    /// The rules of the chain that some of the others lead to.
    const AWAY: &[&str] = &["", "counter", "meta mark set 1", "meta mark set 2 return", "meta mark 0 meta mark set 1", "meta mark 1 accept", "tcp dport 1-2 meta mark set 3 drop", "notrack"];

    fn read(text: &str) -> (Vec<Source>, Vec<Command>) {
        let mut parser = Parser::new(Vec::new());
        parser.add(Source { name: "x".into(), text: text.as_bytes().to_vec(), from: None, is_command: false });
        parser.run();
        assert!(parser.troubles.is_empty(), "{:?}", parser.troubles[0]);
        (parser.sources, parser.commands)
    }
    fn chains(commands: &[Command]) -> &[Chain] {
        let Task::Table(_, _, table) = &commands[0].task else { panic!() };
        &table.chains
    }
    fn rules(commands: &[Command]) -> &[Rule] {
        &chains(commands).last().unwrap().rules
    }

    /// A packet, by the names of what rules ask for.
    #[derive(Clone, Debug)]
    struct Fields(Vec<(&'static str, u128)>);
    impl Fields {
        fn has(&self, state: &State, e: &Expr) -> u128 {
            if let Node::Binary(Op::And, of, by) = &e.node {
                return self.has(state, of) & constant(&state.names, by, plain_type(&of.node).first()).unwrap().number().unwrap();
            }
            let word = state.printer(Shown::default()).expr(e);
            self.0.iter().find(|p| p.0 == word).unwrap_or_else(|| panic!("{word}")).1
        }
        fn set(&mut self, name: &str, value: u128) {
            self.0.iter_mut().find(|p| p.0 == name).unwrap().1 = value;
        }
    }
    /// Whether a value is there. `any` asks for any of its bits, which a set never does.
    fn is_in(packet: &Fields, state: &State, left: &Expr, right: &Expr, any: bool) -> bool {
        let parts = |e: &Expr| if let Node::Concat(parts) = &e.node { parts.clone() } else { vec![e.clone()] };
        parts(left).iter().zip(parts(right)).all(|(ask, e)| {
            let n = packet.has(state, ask);
            let part = plain_type(&ask.node).first();
            let (low, high) = wide_ends(&constant(&state.names, &e, part).unwrap(), part).unwrap();
            if any && part.ty.is_mask() && is_field(ask) { n & low != 0 } else { low <= n && n <= high }
        })
    }
    fn find<'a>(packet: &Fields, state: &State, left: &Expr, right: &'a Expr) -> Option<&'a Elem> {
        let Node::Set(elems) = &right.node else { panic!() };
        elems.iter().find(|e| is_in(packet, state, left, &e.key, false))
    }

    /// All that a chain does with a packet, without its place in the rules. True when no rule
    /// after it sees the packet.
    fn walk(packet: &mut Fields, state: &State, chains: &[Chain], name: &str, out: &mut Vec<String>) -> bool {
        let show = |e: &Expr| state.printer(Shown::default()).expr(e);
        'rules: for rule in &chains.iter().find(|c| c.name == name).unwrap().rules {
            for stmt in &rule.stmts {
                let end = match &stmt.act {
                    Act::Match(rel, left, right) => {
                        let any = *rel == Rel::Implicit;
                        let is_there = match &right.node {
                            Node::Set(_) => find(packet, state, left, right).is_some(),
                            Node::List(items) => items.iter().any(|i| is_in(packet, state, left, i, any)),
                            _ => is_in(packet, state, left, right, any),
                        };
                        if is_there == (*rel == Rel::Ne) {
                            continue 'rules;
                        }
                        continue;
                    }
                    Act::Verdict(Expr { node: Node::Map(key, to), .. }) => {
                        let Some(elem) = find(packet, state, key, to) else { continue 'rules };
                        out.extend(elem.counters.iter().map(|_| "counter".to_string()));
                        show(elem.data.as_ref().unwrap())
                    }
                    Act::Verdict(e) => show(e),
                    Act::Counter { .. } => {
                        out.push("counter".into());
                        continue;
                    }
                    Act::Set(to, value) => {
                        packet.set("meta mark", constant(&state.names, value, plain_type(&to.node).first()).unwrap().number().unwrap());
                        continue;
                    }
                    Act::Notrack => {
                        packet.set("ct state", 64);
                        continue;
                    }
                    Act::Nat(kind, target) => {
                        let given = target.addr.as_ref().or(target.port.as_ref());
                        let to = match given.map(|e| &e.node) {
                            Some(Node::Map(key, to)) => {
                                let Some(elem) = find(packet, state, key, to) else { continue 'rules };
                                show(elem.data.as_ref().unwrap())
                            }
                            _ => [&target.addr, &target.port].into_iter().flatten().map(show).collect::<Vec<_>>().join(" . "),
                        };
                        format!("{kind:?} {to}")
                    }
                    _ => state.printer(Shown::default()).stmt(stmt),
                };
                match &end[..] {
                    "continue" => {}
                    "return" => return false,
                    "jump d" => {
                        if walk(packet, state, chains, "d", out) {
                            return true;
                        }
                    }
                    "goto d" => return walk(packet, state, chains, "d", out),
                    _ => out.push(end.clone()),
                }
                if ["accept", "drop"].contains(&&end[..]) || matches!(stmt.act, Act::Nat(..) | Act::Reject(_)) {
                    return true;
                }
            }
        }
        false
    }

    #[test]
    fn a_joined_rule_does_what_the_rules_did() {
        let mut seed = 0x510e_527f_ade6_82d1;
        let state = State::new();
        let (mut joined, mut pairs) = (0, 0);
        for n in 0..12_000 {
            // Few things to choose from make rules that can be joined.
            let mut few = |from: &[&'static str], n: usize| -> Vec<&'static str> { (0..n).map(|_| from[next(&mut seed) % from.len()]).collect() };
            let (does, ends, away) = (few(DOES, 1), few(ENDS, 2), few(AWAY, 2));
            let from = next(&mut seed) % (ASKS.len() - 3);
            let (asks, seconds) = (&ASKS[from..from + 4], &ASKS[next(&mut seed) % ASKS.len()..][..1]);
            let has_second = next(&mut seed) % 3 == 0;
            let mut text = format!("table ip t {{\n\tchain d {{\n\t\t{}\n\t\t{}\n\t}}\n\tchain c {{\n\t\ttype nat hook prerouting priority 0;\n", away[0], away[1]);
            for _ in 0..next(&mut seed) % 5 + 2 {
                let of = |seed: &mut u64, from: &[&'static str]| from[next(seed) % from.len()];
                let second = if has_second { of(&mut seed, seconds) } else { "" };
                let _ = writeln!(text, "\t\t{} {second} {} {}", of(&mut seed, asks), of(&mut seed, &does), of(&mut seed, &ends));
            }
            if let Some((away, rules)) = KNOWN.get(n) {
                text = format!("table ip t {{\n\tchain d {{ {away}; }}\n\tchain c {{\n\t\ttype nat hook prerouting priority 0;\n{}\n", rules.replace("; ", "\n"));
            }
            text += "\t}\n}\n";
            let (sources, before) = read(&text);
            let mut after = before.clone();
            let told = join(&state, &sources, &mut after);
            if told.is_empty() || made(&before).is_none() {
                continue;
            }
            joined += 1;
            assert!(made(&after).is_some(), "{text}\n{told:?}");
            for _ in 0..60 {
                let mut n = |most: usize| (next(&mut seed) % most) as u128;
                let name = |word: &str| u128::from_be_bytes(std::array::from_fn(|i| word.as_bytes().get(i).copied().unwrap_or(0)));
                let packet = Fields(vec![
                    ("tcp dport", n(8)), ("tcp sport", n(5)), ("ip saddr", 0x0a00_0000 + n(7)), ("ip daddr", 0x0a00_0000 + n(4)), ("ct state", [1, 2, 4, 8, 64][n(5) as usize]),
                    ("tcp flags", [0, 2, 3, 16, 18, 20][n(6) as usize]), ("iifname", name(["e1", "e2", "f", "g"][n(4) as usize])), ("meta mark", n(5)), ("ct status", [0, 4, 16, 20][n(4) as usize]),
                ]);
                let done = |rules: &[Command]| {
                    let (mut own, mut out) = (packet.clone(), Vec::new());
                    let is_over = walk(&mut own, &state, chains(rules), "c", &mut out);
                    (out, is_over, own.0)
                };
                assert_eq!(done(&before), done(&after), "{packet:?}\n{text}\n{told:?}");
                pairs += 1;
            }
        }
        assert!(pairs > 100_000, "{pairs} packets for {joined} chains with joined rules");
    }

    #[test]
    fn many_rules_are_joined_quickly() {
        let mut text = String::from("table ip t { chain c {\n");
        for n in 0..30_000u32 {
            let _ = writeln!(text, "ip saddr 10.{}.{}.{} tcp dport {} accept", n >> 16, n >> 8 & 255, n & 255, n % 100);
        }
        let (sources, mut commands) = read(&(text + "}\n}\n"));
        let begun = std::time::Instant::now();
        join(&State::new(), &sources, &mut commands);
        assert_eq!(rules(&commands).len(), 1);
        assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
    }
}
