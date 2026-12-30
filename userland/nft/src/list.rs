//! What `list`, `reset`, and `get` print.
use crate::ast::*;
use crate::elems::{ranges, split, Item, Shape, CATCH_ALL};
use crate::json::Shaper;
use crate::kernel::*;
use crate::lex::named;
use crate::make::Maker;
use crate::proto::family_word;
use crate::raise::Form;
use crate::types::{self, Order, Shown};
use bu_diag::file_error;
use std::fmt::Write as _;

/// The thing that a command names is not there. Alone, a command looks no further than the name.
fn absent(at: Span, like: Option<String>, is_alone: bool) -> Trouble {
    Trouble::new(at, missing(like.filter(|_| !is_alone)))
}

pub fn table<'a>(state: &'a State, path: &Path, is_alone: bool) -> Result<&'a Table> {
    state
        .table(path.family(), &path.table.text)
        .ok_or_else(|| absent(path.table.at, state.like_table(&path.table.text, path.family()), is_alone))
}

/// Check that what a command lists is there.
pub fn check(state: &State, task: &Task, whole: Span, is_alone: bool) -> Result<()> {
    match task {
        Task::One(Verb::List | Verb::Reset, What::Table, path) => table(state, path, is_alone).map(|_| ()),
        // What is not there has nothing to reset.
        Task::One(Verb::Reset, What::Object(_), path) => table(state, path, is_alone).map(|_| ()),
        Task::One(Verb::List | Verb::Reset, what, path) => {
            let t = table(state, path, is_alone)?;
            let name = &path.name.text;
            let set = t.sets.iter().find(|s| s.name == *name && s.flags & ANONYMOUS == 0);
            let (is_there, like) = match what {
                What::Chain | What::Rule => (t.chains.iter().any(|c| c.name == *name), state.like_chain(name)),
                What::Set => (set.is_some_and(|s| !s.is_map), state.like_set(name)),
                What::Map => (set.is_some_and(|s| s.is_map), state.like_set(name)),
                What::Meter => {
                    let is_there = set.is_some_and(|s| s.flags & DYNAMIC != 0);
                    if set.is_none() {
                        return Err(absent(path.name.at, state.like_set(name), false));
                    }
                    (is_there, None)
                }
                What::Object(kind) => {
                    (t.objects.iter().any(|o| o.name == *name && o.thing.kind() == *kind), state.like_object(name))
                }
                _ => (t.flowtables.iter().any(|f| f.name == *name), state.like_flowtable(name)),
            };
            if is_there { Ok(()) } else { Err(absent(path.name.at, like, is_alone)) }
        }
        Task::All(Verb::List | Verb::Reset, what, path) if !path.table.text.is_empty() => {
            if *what == What::Map && state.table(path.family(), &path.table.text).is_none() {
                return Err(Trouble::new(whole, format!("Could not process rule: {NOT_THERE}")));
            }
            let is_alone = is_alone && matches!(what, What::Object(_) | What::Rule);
            let t = table(state, path, is_alone)?;
            let has_chain = path.name.text.is_empty() || t.chains.iter().any(|c| c.name == path.name.text);
            if has_chain { Ok(()) } else { Err(absent(path.name.at, state.like_chain(&path.name.text), is_alone)) }
        }
        _ => Ok(()),
    }
}

/// The text of a listing, from what the kernel had when the run began and what the commands before
/// this one did to it.
pub fn show(state: &State, how: Shown, verb: Verb, what: What, path: &Path) -> String {
    let p = state.printer(how);
    let mut out = String::new();
    let family = path.family.unwrap_or(0);
    let is_named = !path.name.text.is_empty();
    let tables = state.tables.iter().filter(|t| {
        let is_family = if path.table.text.is_empty() { family == 0 || t.family == family } else { t.family == path.family() };
        is_family && (path.table.text.is_empty() || t.name == path.table.text)
    });
    for t in tables {
        let plain = |s: &&Set| s.flags & ANONYMOUS == 0 && (!is_named || s.name == path.name.text);
        let blocks: Vec<String> = match what {
            What::Table if path.table.text.is_empty() => {
                let _ = writeln!(out, "table {} {}", family_word(t.family), named(&t.name));
                continue;
            }
            What::Table | What::Ruleset => {
                out += &p.whole_table(t);
                continue;
            }
            What::Rule if verb == Verb::Reset && !is_named => {
                out += &p.whole_table(t);
                continue;
            }
            What::Rule if path.handle.is_none() => {
                let chains = t.chains.iter().filter(|c| c.name == path.name.text);
                chains.map(|c| p.chain(t, c)).collect()
            }
            What::Rule => {
                // One rule is shown in its chain, with all that the table has but other chains.
                let chains = t.chains.iter().filter(|c| c.name == path.name.text || c.flags & 4 != 0).cloned();
                let only = |r: &Raw| path.handle.is_none_or(|h| h.0 == r.handle);
                let chains = chains.map(|c| if c.flags & 4 != 0 { c } else {
                    Chain { raw: c.raw.iter().filter(|r| only(r)).cloned().collect(), ..c }
                });
                out += &p.whole_table(&Table { chains: chains.collect(), ..t.clone() });
                continue;
            }
            What::Chain if is_named => {
                let chains = t.chains.iter().filter(|c| c.name == path.name.text);
                chains.map(|c| p.chain(t, c)).collect()
            }
            What::Chain => {
                let chains = t.chains.iter().filter(|c| c.flags & 4 == 0);
                chains.map(|c| p.chain(t, &Chain { raw: Vec::new(), ..c.clone() })).collect()
            }
            What::Set => t.sets.iter().filter(plain).filter(|s| !s.is_map).map(|s| p.set(t, s)).collect(),
            What::Map => t.sets.iter().filter(plain).filter(|s| s.is_map).map(|s| p.set(t, s)).collect(),
            What::Meter => {
                let meters = t.sets.iter().filter(plain).filter(|s| s.flags & DYNAMIC != 0);
                vec![meters.map(|s| p.set(t, s)).collect()]
            }
            What::Object(kind) => {
                let objects = t.objects.iter().filter(|o| o.thing.kind() == kind && (!is_named || o.name == path.name.text));
                let blocks: Vec<_> = objects.map(|o| p.object(o)).collect();
                // A table without one is left out, as it is not for the other kinds.
                let is_shown = kind == EXPECTATION && !path.table.text.is_empty() && !t.objects.is_empty();
                if blocks.is_empty() && !is_shown {
                    continue;
                }
                blocks
            }
            What::Flowtable => {
                let some = t.flowtables.iter().filter(|f| !is_named || f.name == path.name.text);
                some.map(|f| p.flowtable(t, f)).collect()
            }
            _ => Vec::new(),
        };
        out += &p.some(t, blocks);
    }
    out
}

/// The same as JSON, where each thing stands alone and says what table it is in.
pub fn json(state: &State, how: Shown, verb: Verb, what: What, path: &Path) -> String {
    let p = state.printer(how);
    let mut out = Vec::new();
    let family = path.family.unwrap_or(0);
    let is_named = !path.name.text.is_empty();
    for t in &state.tables {
        let s = Shaper { p: &p, family: t.family };
        let is_family = if path.table.text.is_empty() { family == 0 || t.family == family } else { t.family == path.family() };
        if !is_family || !(path.table.text.is_empty() || t.name == path.table.text) {
            continue;
        }
        let is_wanted = |name: &String| !is_named || *name == path.name.text;
        let sets = t.sets.iter().filter(|s| s.flags & ANONYMOUS == 0 && is_wanted(&s.name));
        let chains = t.chains.iter().filter(|c| c.flags & 4 == 0 && is_wanted(&c.name));
        match what {
            What::Table if path.table.text.is_empty() => out.push(s.table(t)),
            What::Table | What::Ruleset => out.extend(s.whole_table(t)),
            What::Rule if verb == Verb::Reset && !is_named => out.extend(s.whole_table(t)),
            What::Rule if path.handle.is_some() => {
                let only = |r: &&Raw| path.handle.is_some_and(|h| h.0 == r.handle);
                out.extend(chains.flat_map(|c| c.raw.iter().filter(only).map(|r| crate::proof::json(&p, t, &c.name, r))));
            }
            What::Chain if !is_named => out.extend(chains.map(|c| s.chain(t, c))),
            What::Rule | What::Chain => {
                for c in chains {
                    out.push(s.chain(t, c));
                    out.extend(s.rules(t, c));
                }
            }
            What::Set => out.extend(sets.filter(|s| !s.is_map).map(|set| s.whole_set(t, set))),
            What::Map => out.extend(sets.filter(|s| s.is_map).map(|set| s.whole_set(t, set))),
            What::Meter => {
                out.extend(sets.filter(|s| s.flags & DYNAMIC != 0).map(|set| s.whole_set(t, set)));
            }
            What::Object(kind) => {
                let objects = t.objects.iter().filter(|o| o.thing.kind() == kind && is_wanted(&o.name));
                out.extend(objects.map(|o| s.object(t, o)));
            }
            What::Flowtable => {
                out.extend(t.flowtables.iter().filter(|f| is_wanted(&f.name)).map(|f| s.flowtable(t, f)));
            }
            _ => {}
        }
    }
    crate::json::listing(out)
}

/// The elements that hold the keys that a command asks for.
pub fn elements(state: &mut State, how: Shown, verb: Verb, path: &Path, elems: &[Elem], whole: Span) -> Result<String> {
    let family = path.family();
    let find = |state: &State| {
        let t = state.table(family, &path.table.text)?;
        t.sets.iter().find(|s| s.name == path.name.text).cloned()
    };
    let Some(set) = find(state) else { return Err(Trouble::new(path.name.at, NOT_THERE)) };
    let bare: Vec<Elem> = elems.iter().map(|e| Elem::new(e.key.clone())).collect();
    let keys = Set { is_map: false, object: 0, ..set.head() };
    let mut next = (0, 0);
    let mut maker = Maker::new(&*state, family, &path.table.text, &mut next);
    let (intervals, others) = split(&mut maker, &Shape { set: &keys, created: false }, &bare)?;
    let len = set.key_len();
    let wanted: Vec<Item> = intervals
        .iter()
        .map(|i| Item { key: types::bytes(i.low, len, Order::Big), at: i.at, ..Item::default() })
        .chain(others)
        .collect();
    let request = if verb == Verb::Reset { RESET_ELEMENTS } else { GET_ELEMENTS };
    let found = state
        .some_elements(family, &path.table.text, &path.name.text, &wanted, request)
        .map_err(|e| Trouble::new(whole, format!("Could not process rule: {}", file_error(&e))))?;
    let mut shown = Set { with: Vec::new(), comment: None, items: found, ..set.head() };
    let known = ranges(&set.items);
    let mut out = Vec::new();
    // The kernel names the element where a range begins. Where it ends, the listing knows.
    if set.flags & INTERVAL != 0 && set.key.0.len() == 1 {
        for (item, interval) in shown.items.iter().zip(&intervals) {
            let low = types::value_of(&item.key, Order::Big);
            let end = known.get(&low).map(|k| k.0);
            if item.flags & CATCH_ALL == 0 && end.is_none_or(|end| end < interval.high) {
                return Err(Trouble::new(whole, format!("Could not process rule: {NOT_THERE}")));
            }
            let mut one = vec![item.clone()];
            if let Some(end) = end.filter(|e| *e < types::most(len as u32 * 8)) {
                one.push(Item { key: types::bytes(end + 1, len, Order::Big), flags: crate::elems::END, ..Item::default() });
            }
            let alone = Set { items: one, ..shown.head() };
            let t = state.table(family, &path.table.text).cloned().unwrap_or_default();
            out.extend(crate::raise::elements(&t, &alone, None, 0, Form::Full));
        }
    } else {
        let t = state.table(family, &path.table.text).cloned().unwrap_or_default();
        out = crate::raise::elements(&t, &shown, None, 0, Form::Full);
    }
    shown.items.clear();
    let p = state.printer(how);
    let t = state.table(family, &path.table.text).cloned().unwrap_or_default();
    Ok(p.some(&t, vec![p.set_with(&shown, &out)]))
}

/// The functions at each hook, in the order that they run in.
pub fn hooks(state: &mut State, path: &Path) -> std::io::Result<String> {
    let only = path.family.unwrap_or(0);
    let mut out = String::new();
    let device = Some(&path.name.text).filter(|d| !d.is_empty()).cloned();
    let families: &[u8] = match only {
        0 => &[3, 2, 10, 7, 5],
        1 => &[2, 10],
        _ => &[only],
    };
    for &family in families {
        let mut blocks = String::new();
        let mut names = vec![None];
        if family == 5 {
            names = match &device {
                Some(device) => vec![Some(device.clone())],
                None => state.names.interface_names().into_iter().map(Some).collect(),
            };
        }
        for name in names {
            let words = if family == 5 { hook_words(5) } else if family == 3 { hook_words(3) } else { &hook_words(1)[..5] };
            for (number, word) in words.iter().enumerate() {
                let found = match state.hooks(family, number as u32, name.as_deref()) {
                    Ok(found) => found,
                    // A kernel without a family has nothing at its hooks.
                    Err(e) if matches!(e.raw_os_error(), Some(95 | 22 | 2)) => Vec::new(),
                    Err(e) => return Err(e),
                };
                if found.is_empty() {
                    continue;
                }
                let device = name.as_ref().map(|d| format!(" device {}", named(d))).unwrap_or_default();
                let _ = writeln!(blocks, "\thook {word}{device} {{");
                for hook in found {
                    let n = hook.priority;
                    let sign = if n < 0 { '-' } else if n > 0 { '+' } else { ' ' };
                    let what = match &hook.chain {
                        Some((family, table, chain)) => format!("chain {} {} {}", family_word(*family), named(table), named(chain)),
                        None => hook.function.clone(),
                    };
                    let module = hook.module.map(|m| format!(" [{m}]")).unwrap_or_default();
                    let _ = writeln!(blocks, "\t\t{sign}{:010} {what}{module}", n.unsigned_abs());
                }
                blocks += "\t}\n";
            }
        }
        if !blocks.is_empty() {
            let _ = write!(out, "family {} {{\n{blocks}}}\n", family_word(family));
        }
    }
    Ok(out)
}
