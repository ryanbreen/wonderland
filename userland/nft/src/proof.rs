//! Every rule of a listing is proven before it is shown: what is about to be printed is compiled
//! again, and the steps must be those that the kernel has. A listing may leave out what a rule
//! says in other words, and only this can tell whether nothing else went with it.
use crate::ast::*;
use crate::elems::{ranges, Item, CATCH_ALL};
use crate::import;
use crate::json::{Shaper, Val};
use crate::kx::{Bits, Data, Goal, Kx, Log, Verdict};
use crate::lex::Tok;
use crate::make::{Made, Maker, Step, World};
use crate::names::Names;
use crate::parse::{Parser, Source};
use crate::print::Printer;
use crate::raise::{self, Form, Reader8};
use crate::types::{most, value_of, Order, Shown};

/// What stands in a rule that no text says again.
pub const LOST: &str = "this rule cannot be written back";

/// A rule as text.
pub fn text(p: &Printer, table: &Table, raw: &Raw) -> String {
    rule(p, table, raw, |p, rule| p.rule(rule), |text| read(text))
}
/// A rule as JSON.
pub fn json(p: &Printer, table: &Table, chain: &str, raw: &Raw) -> Val {
    let write = |p: &Printer, rule: &Rule| Shaper { p, family: table.family }.rule(table, chain, raw, rule);
    rule(p, table, raw, write, |val| import::one_rule(&val.line()))
}

/// The rule in the first form that is read back as what the kernel has.
fn rule<T>(p: &Printer, table: &Table, raw: &Raw, write: impl Fn(&Printer, &Rule) -> T, read: impl Fn(&T) -> Option<Rule>) -> T {
    let numeric = Shown { numeric: true, numeric_protocol: true, nameless: true, ..p.how };
    let forms = [
        (Form::Short, p.how),
        (Form::Short, Shown { nameless: true, ..p.how }),
        (Form::Checked, p.how),
        (Form::Full, p.how),
        (Form::Full, numeric),
        (Form::Raw, numeric),
    ];
    for (form, how) in forms {
        let found = raise::rule(table, raw, form);
        // The names of hosts are for people. Another look at them may give another address.
        let out = write(&Printer { how: Shown { reverse: false, ..how }, ..*p }, &found);
        if read(&out).is_some_and(|again| is_same(p.names, table, raw, &again)) {
            return if how.reverse { write(&Printer { how, ..*p }, &found) } else { out };
        }
    }
    p.lost.set(p.lost.get() + 1);
    let mut found = raise::rule(table, raw, Form::Short);
    found.stmts.push(Stmt { act: Act::Foreign(LOST.into()), at: Span::default() });
    write(p, &found)
}

/// The rule that a text of a listing says.
pub fn read(text: &str) -> Option<Rule> {
    let mut parser = Parser::new(Vec::new());
    parser.add(Source { name: String::new(), text: text.as_bytes().to_vec(), from: None, is_command: false });
    let rule = parser.rule().ok()?;
    let is_all = matches!(parser.tok(), Tok::End) && parser.troubles.is_empty() && parser.late.is_empty();
    is_all.then_some(rule)
}

/// The table alone, as far as a rule asks for the rest of the ruleset.
struct Around<'a> {
    names: &'a Names,
    table: &'a Table,
}

impl World for Around<'_> {
    fn names(&self) -> &Names {
        self.names
    }
    fn set(&self, _: u8, _: &str, name: &str) -> Option<Set> {
        self.table.sets.iter().find(|s| s.name == name && s.flags & ANONYMOUS == 0).map(Set::head)
    }
    fn no_set(&self, _: u8, _: &str, name: &str) -> String {
        name.into()
    }
}

/// Whether a rule that was read makes the steps that the kernel has.
pub fn is_same(names: &Names, table: &Table, raw: &Raw, rule: &Rule) -> bool {
    let around = Around { names, table };
    let mut next = (0, 0);
    let mut maker = Maker::new(&around, table.family, &table.name, &mut next);
    let Ok(steps) = maker.rule(rule) else { return false };
    let made = std::mem::take(&mut maker.made);
    Pair { table, made: &made }.rules(raw, &steps, rule)
}

/// What the kernel has beside what was compiled.
struct Pair<'a> {
    table: &'a Table,
    made: &'a [Made],
}

/// An element: the keys that it stands for, and what stands beside them.
type Entry<'a> = (u128, u128, &'a Item);

impl Pair<'_> {
    fn rules(&self, raw: &Raw, steps: &[Step], rule: &Rule) -> bool {
        let comment = Reader8(&raw.user).find(0).map(|c| c.strip_suffix(&[0]).unwrap_or(c));
        comment == rule.comment.as_ref().map(String::as_bytes)
            && self.all(&raw.steps, steps.iter().map(|s| &s.kx))
    }
    fn step(&self, held: &Kx, ours: &Kx) -> bool {
        // An unnamed set of one element is that element.
        if let (Kx::Lookup { set, reg, dreg: None, not, .. }, Kx::Cmp { .. } | Kx::Range { .. }) = (held, ours) {
            return self.only(set).is_some_and(|(low, high)| match ours {
                Kx::Cmp { reg: r, op, value } => reg == r && *op == u32::from(*not) && low == *value && high == *value,
                Kx::Range { reg: r, not: n, from, to } => (reg, not) == (r, n) && low == *from && high == *to,
                _ => false,
            });
        }
        // A range of one value has its register once or twice.
        let ends = |a: &(Option<u32>, Option<u32>)| (a.0, a.1.filter(|b| Some(*b) != a.0));
        // The kernel says in the flags, too, that an address or a port is given.
        let flags = |flags: u32, addr: Option<u32>, port: Option<u32>| flags | u32::from(addr.is_some()) | u32::from(port.is_some()) << 1;
        match (held, ours) {
            (Kx::Lookup { set, reg, dreg, not, .. }, Kx::Lookup { set: s, set_id, reg: r, dreg: d, not: n }) => {
                (reg, dreg, not) == (r, d, n) && self.set(set, s, *set_id)
            }
            (Kx::ObjectMap { set, reg, .. }, Kx::ObjectMap { set: s, set_id, reg: r }) => reg == r && self.set(set, s, *set_id),
            (Kx::Immediate(a, Data::Verdict(v)), Kx::Immediate(b, Data::Verdict(w))) => a == b && self.verdict(v, w),
            // What was counted is no part of the rule.
            (Kx::Counter { .. }, Kx::Counter { .. }) | (Kx::Last(_), Kx::Last(_)) => true,
            (Kx::Quota(a), Kx::Quota(b)) => (a.bytes, a.over) == (b.bytes, b.over),
            (Kx::Dynset(a), Kx::Dynset(b)) => {
                (&a.set, a.op, a.key, a.data, a.timeout) == (&b.set, b.op, b.key, b.data, b.timeout) && self.all(&a.exprs, b.exprs.iter())
            }
            (Kx::Nat(a), Kx::Nat(b)) => {
                (a.source, a.family, flags(a.flags, a.addr.0, a.port.0)) == (b.source, b.family, flags(b.flags, b.addr.0, b.port.0))
                    && ends(&a.addr) == ends(&b.addr)
                    && ends(&a.port) == ends(&b.port)
            }
            (Kx::Masq { port, flags: held }, Kx::Masq { port: p, flags: f }) | (Kx::Redir { port, flags: held }, Kx::Redir { port: p, flags: f }) => {
                flags(*held, None, port.0) == flags(*f, None, p.0) && ends(port) == ends(p)
            }
            (Kx::Log(a), Kx::Log(b)) => told(a) == told(b),
            _ => held == ours,
        }
    }
    fn all<'k>(&self, held: &[Kx], ours: impl Iterator<Item = &'k Kx>) -> bool {
        let mut ours = ours.filter(|k| !is_idle(k));
        held.iter().filter(|k| !is_idle(k)).all(|a| ours.next().is_some_and(|b| self.step(a, b))) && ours.next().is_none()
    }
    fn verdict(&self, held: &Verdict, ours: &Verdict) -> bool {
        held.0 == ours.0
            && match (&held.1, &ours.1) {
                (Goal::Name(name), Goal::Id(id)) => {
                    let Some(chain) = self.table.chains.iter().find(|c| c.name == *name && c.flags & 4 != 0) else { return false };
                    let inside: Vec<_> = self.made.iter().filter_map(|m| match m {
                        Made::Rule(of, steps, rule) if of == id => Some((steps, rule)),
                        _ => None,
                    }).collect();
                    chain.raw.len() == inside.len() && chain.raw.iter().zip(inside).all(|(raw, (steps, rule))| self.rules(raw, steps, rule))
                }
                (a, b) => a == b,
            }
    }

    /// The one element of an unnamed set, from its first key to its last.
    fn only(&self, name: &str) -> Option<(Vec<u8>, Vec<u8>)> {
        let set = self.table.sets.iter().find(|s| s.name == name && s.flags & ANONYMOUS != 0)?;
        let mut hold = Vec::new();
        let all = self.entries(set, &set.items, &mut hold);
        let [(low, high, item)] = all[..] else { return None };
        let (len, top) = (item.key.len(), most(set.key.first().bits));
        let key = |n: u128| n.to_be_bytes()[16_usize.saturating_sub(len)..].to_vec();
        let is_plain = item.timeout.is_none() && item.exprs.is_empty() && note(item).is_none() && len <= 16;
        (is_plain && set.items.iter().all(|i| i.flags & CATCH_ALL == 0)).then(|| (key(low), key(high.min(top))))
    }

    /// Whether two sets give the same answer for every key.
    fn set(&self, held: &str, ours: &str, id: u32) -> bool {
        let made = self.made.iter().find_map(|m| match m {
            Made::Set(set, number, items) if *number == id => Some((set, items)),
            _ => None,
        });
        let Some((ours, items)) = made else { return held == ours };
        let Some(held) = self.table.sets.iter().find(|s| s.name == held && s.flags & ANONYMOUS != 0) else { return false };
        let kind = |s: &Set| (s.is_map, s.object, s.data_ranges, s.key.0.len() > 1, s.data_len());
        if kind(held) != kind(ours) {
            return false;
        }
        if held.key.0.len() > 1 {
            let mut a: Vec<&Item> = held.items.iter().collect();
            let mut b: Vec<&Item> = items.iter().collect();
            let ends = |i: &&Item| (i.key.clone(), i.end.clone());
            a.sort_by_key(ends);
            b.sort_by_key(ends);
            let end = |i: &Item| i.end.clone().unwrap_or_else(|| i.key.clone());
            return a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (&a.key, end(a)) == (&b.key, end(b)) && self.item(a, b));
        }
        let (mut a, mut b) = (Vec::new(), Vec::new());
        let a = self.entries(held, &held.items, &mut a);
        let b = self.entries(ours, items, &mut b);
        let any = |items: &'_ [Item]| items.iter().find(|i| i.flags & CATCH_ALL != 0).cloned();
        let is_any = match (any(&held.items), any(items)) {
            (Some(a), Some(b)) => self.item(&a, &b),
            (a, b) => a.is_none() && b.is_none(),
        };
        is_any && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0, a.1, a.2.key.len()) == (b.0, b.1, b.2.key.len()) && self.item(a.2, b.2))
    }
    /// The elements in order, where those that touch and say the same are one.
    fn entries<'b>(&self, set: &Set, items: &'b [Item], hold: &'b mut Vec<(u128, u128, Item)>) -> Vec<Entry<'b>> {
        if set.flags & INTERVAL != 0 {
            hold.extend(ranges(items).into_iter().map(|(low, (high, item))| (low, high, item)));
        } else {
            let one = |i: &Item| (value_of(&i.key, Order::Big), i.clone());
            hold.extend(items.iter().filter(|i| i.flags & CATCH_ALL == 0).map(one).map(|(n, i)| (n, n, i)));
            hold.sort_by_key(|e| e.0);
        }
        let mut out: Vec<Entry> = Vec::new();
        for (low, high, item) in hold.iter() {
            match out.last_mut() {
                Some(last) if last.1.checked_add(1) == Some(*low) && self.item_alike(last.2, item) => last.1 = *high,
                _ => out.push((*low, *high, item)),
            }
        }
        out
    }
    /// What two elements of one set say beside their keys.
    fn item_alike(&self, a: &Item, b: &Item) -> bool {
        (&a.data, &a.object, a.timeout, &a.exprs, note(a)) == (&b.data, &b.object, b.timeout, &b.exprs, note(b))
    }
    fn item(&self, held: &Item, ours: &Item) -> bool {
        let is_data = match (&held.data, &ours.data) {
            (Some(Data::Verdict(a)), Some(Data::Verdict(b))) => self.verdict(a, b),
            (a, b) => a == b,
        };
        is_data && (&held.object, held.timeout, note(held)) == (&ours.object, ours.timeout, note(ours)) && self.all(&held.exprs, ours.exprs.iter())
    }
}

/// A mask that covers the whole register changes nothing.
fn is_idle(step: &Kx) -> bool {
    match step {
        Kx::Bitwise { sreg, dreg, bits: Bits::Mask(and, xor), .. } => sreg == dreg && and.iter().all(|b| *b == 255) && xor.iter().all(|b| *b == 0),
        _ => false,
    }
}

/// What a `log` does, with what the kernel takes where nothing is said.
fn told(log: &Log) -> (Option<&str>, Option<(u16, u32, u16)>, u32, u32) {
    let group = log.group.map(|g| (g, log.snaplen.unwrap_or(0), log.threshold.unwrap_or(0)));
    let level = if group.is_some() { 0 } else { log.level.unwrap_or(4) };
    (log.prefix.as_deref().filter(|p| !p.is_empty()), group, level, log.flags)
}

/// The comment of an element.
fn note(item: &Item) -> Option<&[u8]> {
    Reader8(&item.user).find(0)
}
