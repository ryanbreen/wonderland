//! From commands to the messages of one transaction. Everything that a command needs to know of
//! the ruleset comes from `State`, which each command changes for those after it.
use crate::ast::*;
use crate::elems::{self, lay_out, ranges, remember, spans, split, Interval, Item, Ranges, Shape, CATCH_ALL, END};
use crate::kernel::*;
use crate::kx::{self, Data, Goal, Kx};
use crate::link;
use crate::make::{Made, Maker, Step};
use crate::parse::timeout_states;
use crate::print::priorities;
use crate::proto::family_word;
use crate::wire::{message, Writer};
use bu_diag::file_error;
use std::collections::{HashMap, HashSet};

/// What a name in a message stands for, so that a message about it can offer another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Like {
    Nothing,
    Table,
    Chain,
    /// A step of a rule. The name is that of the chain it is in.
    Step,
    Set,
    Object,
    Flowtable,
    /// The hook of a chain.
    Hook,
}

/// Which bytes of a message come from which place of the source.
#[derive(Clone, Debug)]
struct Place {
    from: u32,
    to: u32,
    at: Span,
    like: Like,
    name: String,
}

/// What a message that makes a chain is about.
struct OfChain {
    kind: String,
    name: String,
    family: u8,
    table: String,
    /// Where its hook is written, if it has one.
    hook: Option<Span>,
    /// The chain was there before.
    is_known: bool,
}

struct Sent {
    whole: Span,
    places: Vec<Place>,
    /// The kind of a chain, for the message that says that there is none like it.
    chain: Option<OfChain>,
}

/// The messages of a transaction, in one datagram.
pub struct Batch {
    bytes: Vec<u8>,
    sent: Vec<Sent>,
    /// NLM_F_ECHO, where the answer shall say what was made.
    echo: u16,
}

/// The bytes that stand before the attributes of a message.
const HEAD: u32 = 20;
/// Elements go in messages of no more than this many bytes, because an attribute has a length of
/// sixteen bits.
const MOST: usize = 60000;
const REQUEST: u16 = 1;
const CREATE: u16 = 0x400;
const ONLY_NEW: u16 = 0x200;
const REPLACE: u16 = 0x100;
const APPEND: u16 = 0x800;

/// A message on its way: its attributes and their places.
#[derive(Default)]
struct Body {
    w: Writer,
    places: Vec<Place>,
}

impl Body {
    fn placed(&mut self, at: Span, like: Like, name: &str, write: impl FnOnce(&mut Writer)) {
        let from = self.w.0.len() as u32 + HEAD;
        write(&mut self.w);
        self.places.push(Place { from, to: self.w.0.len() as u32 + HEAD, at, like, name: name.into() });
    }
    fn name(&mut self, kind: u16, name: &Name, like: Like) {
        self.placed(name.at, like, &name.text, |w| w.text(kind, &name.text));
    }
}

fn comment(text: Option<&String>) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(text) = text {
        out.extend([0, (text.len() + 1) as u8]);
        out.extend(text.as_bytes());
        out.push(0);
    }
    out
}

impl Batch {
    pub fn new(echo: bool) -> Self {
        // The first message says which part of nfnetlink the transaction is for.
        let bytes = message(BEGIN, REQUEST, 0, 0, 10, &[]);
        Self { bytes, sent: Vec::new(), echo: if echo { 8 } else { 0 } }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn is_empty(&self) -> bool {
        self.sent.is_empty()
    }
    fn put(&mut self, kind: u16, flags: u16, family: u8, body: Body, whole: Span) {
        let sequence = self.sent.len() as u32 + 1;
        // Only what is made is told of, and not what goes or gets another name.
        let is_made = match kind {
            NEW_TABLE | NEW_RULE => true,
            NEW_CHAIN | NEW_SET | NEW_ELEMENTS | NEW_OBJECT | NEW_FLOWTABLE => flags & CREATE != 0,
            _ => false,
        };
        let echo = if is_made { self.echo } else { 0 };
        self.bytes.extend(message(TABLES | kind, flags | echo, sequence, family, 0, &body.w.0));
        self.sent.push(Sent { whole, places: body.places, chain: None });
    }

    /// Hand the transaction to the kernel. What it refuses comes back as mistakes in the source.
    /// `takes` gets the messages that tell what was made.
    pub fn send(mut self, state: &mut State, is_check: bool, takes: &mut dyn FnMut(&crate::wire::Message)) -> std::io::Result<Vec<Trouble>> {
        // A transaction without an end is looked at, and then forgotten.
        if !is_check {
            let sequence = self.sent.len() as u32 + 1;
            self.bytes.extend(message(FINISH, REQUEST, sequence, 0, 10, &[]));
        }
        if is_check && !crate::kernel::HAS_RULES && !crate::link::is_replay() {
            return Ok(Vec::new());
        }
        let channel = state.channel()?;
        if self.bytes.len() > 1 << 16 {
            channel.reserve(self.bytes.len() * 2);
        }
        channel.send(&self.bytes)?;
        let mut troubles = Vec::new();
        let mut answers = Vec::new();
        while let Some(datagram) = channel.waiting()? {
            for m in crate::wire::Messages(&datagram) {
                if m.kind == 2 {
                    let (code, _, offset) = kx::error(m.flags, m.body);
                    if code != 0 {
                        answers.push((m.sequence, code, offset));
                    }
                } else {
                    takes(&m);
                }
            }
        }
        for (sequence, code, offset) in answers {
            let sent = (sequence as usize).checked_sub(1).and_then(|n| self.sent.get(n));
            troubles.push(match sent {
                Some(sent) => sent.trouble(state, code, offset),
                // An answer to the whole transaction is told at its first command.
                None => Trouble::new(self.sent.first().map_or_else(Span::default, |s| s.whole), failed(code)),
            });
        }
        Ok(troubles)
    }
}

const BEGIN: u16 = 16;
const FINISH: u16 = 17;

fn failed(code: i32) -> String {
    format!("Could not process rule: {}", link::reason(code))
}

impl Sent {
    fn trouble(&self, state: &State, code: i32, offset: Option<u32>) -> Trouble {
        const ENOENT: i32 = 2;
        const EEXIST: i32 = 17;
        // The smallest thing that the kernel's offset is in.
        const EOPNOTSUPP: i32 = 95;
        let other = |c: &OfChain| {
            let family = family_word(c.family);
            format!("Chain \"{}\" already exists in table {family} '{}' with different declaration", c.name, c.table)
        };
        let unknown = |c: &OfChain| {
            format!("Chain of type \"{}\" is not supported, perhaps kernel support is missing?", c.kind)
        };
        if let (Some(chain), EOPNOTSUPP) = (&self.chain, code) {
            if let Some(at) = chain.hook {
                return Trouble::new(at, if chain.is_known { other(chain) } else { unknown(chain) });
            }
        }
        let holds = |p: &&Place| offset.is_some_and(|o| p.from <= o && o < p.to);
        let Some(place) = self.places.iter().filter(holds).min_by_key(|p| p.to - p.from) else {
            return Trouble::new(self.whole, failed(code));
        };
        if let (Some(chain), Like::Hook) = (&self.chain, place.like) {
            match (place.like, code) {
                (Like::Hook, EEXIST) => return Trouble::new(place.at, other(chain)),
                _ => {}
            }
        }
        let like = match place.like {
            _ if code != ENOENT => None,
            Like::Table => state.like_table(&place.name, 0),
            Like::Chain => state.like_chain(&place.name),
            Like::Step => state.other_chain(&place.name),
            Like::Set => state.like_set(&place.name),
            Like::Object => state.like_object(&place.name),
            Like::Flowtable => state.like_flowtable(&place.name),
            _ => None,
        };
        let what = if like.is_some() { missing(like) } else { failed(code) };
        Trouble::new(place.at, what)
    }
}

/// The ranges of a set as commands change them.
struct Held {
    ranges: Ranges,
}

pub struct Changer<'a> {
    pub state: &'a mut State,
    pub batch: Batch,
    pub troubles: Vec<Trouble>,
    /// Mistakes that are told only where there is no other.
    pub late: Vec<Trouble>,
    /// The numbers of the named sets that this transaction makes.
    made: HashMap<(u8, String, String), u32>,
    held: HashMap<(u8, String, String), Held>,
    /// The sets whose elements were read from the kernel.
    known: HashSet<(u8, String, String)>,
    /// The sets that rules of this transaction put elements in.
    pub filled: HashSet<(u8, String, String)>,
    rules: u32,
}

impl<'a> Changer<'a> {
    pub fn new(state: &'a mut State, echo: bool, has_elements: bool) -> Self {
        let mut known = HashSet::new();
        if has_elements {
            for t in &state.tables {
                known.extend(t.sets.iter().map(|s| (t.family, t.name.clone(), s.name.clone())));
            }
        }
        Self {
            state,
            batch: Batch::new(echo),
            troubles: Vec::new(),
            late: Vec::new(),
            made: HashMap::new(),
            held: HashMap::new(),
            known,
            filled: HashSet::new(),
            rules: 0,
        }
    }
    /// Look for the sets that the rules of these commands put elements in.
    pub fn look(&mut self, commands: &[Command]) {
        for command in commands {
            let (path, rules) = match &command.task {
                Task::Table(_, path, table) => (path, table.chains.iter().flat_map(|c| &c.rules).collect::<Vec<_>>()),
                Task::Chain(_, path, chain) => (path, chain.rules.iter().collect()),
                Task::Rule(_, path, rule) => (path, vec![rule]),
                _ => continue,
            };
            let mut rules = rules;
            while let Some(rule) = rules.pop() {
                for stmt in &rule.stmts {
                    match &stmt.act {
                        Act::Dynset { set: Expr { node: Node::Named(name), .. }, .. } => {
                            self.filled.insert((path.family(), path.table.text.clone(), name.clone()));
                        }
                        Act::Verdict(Expr { node: Node::Verdict(_, Some(to)), .. }) => {
                            if let Node::Block(inner) = &to.node {
                                rules.extend(inner);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Do what a command asks of the ruleset. Mistakes are kept, so that all are found.
    pub fn command(&mut self, command: &Command) {
        let at = command.at;
        let done = match &command.task {
            Task::Table(verb, path, table) => self.table(*verb, path, table, at),
            Task::Chain(Verb::Delete | Verb::Destroy, path, chain) => self.devices(DELETE_CHAIN, path, chain, at),
            Task::Chain(verb, path, chain) => self.chain_task(*verb, path, chain, at),
            Task::Rule(Verb::Delete | Verb::Destroy, path, _) => self.delete_rule(&command.task, path, at),
            Task::Rule(verb, path, rule) => self.rule_task(*verb, path, rule, at),
            Task::Set(verb, path, set) => self.set_task(*verb, path, set, at),
            Task::Elements(verb, path, elems) => self.elements_task(*verb, path, elems, at),
            Task::Object(verb, path, object) => {
                self.needs_table(path).and_then(|()| self.object(*verb, path, object, at))
            }
            Task::Flowtable(Verb::Delete | Verb::Destroy, path, flowtable) => self.flowtable_devices(path, flowtable, at),
            Task::Flowtable(verb, path, flowtable) => {
                self.needs_table(path).and_then(|()| self.flowtable(*verb, path, flowtable, at))
            }
            Task::One(verb @ (Verb::Delete | Verb::Destroy), what, path) => self.delete(*verb, *what, path, at),
            Task::One(Verb::Flush, what, path) => self.flush(*what, path, at),
            Task::All(Verb::Flush, _, path) => {
                let family = path.family.unwrap_or(0);
                self.batch.put(DELETE_TABLE, REQUEST, family, Body::default(), at);
                self.state.tables.retain(|t| family != 0 && t.family != family);
                self.held.clear();
                Ok(())
            }
            Task::Rename(path, to) => self.rename(path, to, at),
            _ => Ok(()),
        };
        if let Err(trouble) = done {
            self.troubles.push(trouble);
        }
    }

    fn key(path: &Path) -> (u8, String, String) {
        (path.family(), path.table.text.clone(), path.name.text.clone())
    }
    fn needs_table(&self, path: &Path) -> Result<()> {
        if self.state.table(path.family(), &path.table.text).is_some() {
            return Ok(());
        }
        Err(Trouble::new(path.table.at, missing(self.state.like_table(&path.table.text, path.family()))))
    }

    // Tables.

    fn table(&mut self, verb: Verb, path: &Path, table: &Table, whole: Span) -> Result<()> {
        let family = path.family();
        let mut body = Body::default();
        body.name(1, &path.table, Like::Table);
        body.w.u32(2, table.flags);
        let user = comment(table.comment.as_ref());
        if !user.is_empty() {
            body.w.bytes(6, &user);
        }
        let only_new = if verb == Verb::Create { ONLY_NEW } else { 0 };
        self.batch.put(NEW_TABLE, REQUEST | only_new, family, body, whole);
        if self.state.table(family, &path.table.text).is_none() {
            self.state.tables.push(Table {
                family,
                name: path.table.text.clone(),
                flags: table.flags,
                comment: table.comment.clone(),
                ..Table::default()
            });
        }
        let inner = |name: &str, at: Span| Path {
            family: Some(family),
            table: path.table.clone(),
            name: Name { text: name.into(), at },
            ..Path::default()
        };
        for chain in &table.chains {
            let done = self.chain(Verb::Add, &inner(&chain.name, chain.at), chain, chain.at);
            self.note(done);
        }
        for object in &table.objects {
            let done = self.object(Verb::Add, &inner(&object.name, object.at), object, object.at);
            self.note(done);
        }
        for set in &table.sets {
            let done = self.set(Verb::Add, &inner(&set.name, set.at), set, set.at);
            self.note(done);
        }
        for flowtable in &table.flowtables {
            let done = self.flowtable(Verb::Add, &inner(&flowtable.name, flowtable.at), flowtable, flowtable.at);
            self.note(done);
        }
        for chain in &table.chains {
            self.rules_of(&inner(&chain.name, chain.at), chain);
        }
        Ok(())
    }
    fn note(&mut self, done: Result<()>) {
        if let Err(trouble) = done {
            self.troubles.push(trouble);
        }
    }

    // Chains.

    fn chain_task(&mut self, verb: Verb, path: &Path, chain: &Chain, whole: Span) -> Result<()> {
        self.needs_table(path)?;
        self.chain(verb, path, chain, whole)?;
        self.rules_of(path, chain);
        Ok(())
    }
    /// A priority as a number, from the name that it was written with.
    fn priority(family: u8, hook: &Hook) -> Result<i32> {
        let Some((word, more)) = &hook.symbol else { return Ok(hook.priority) };
        let known = priorities(family, &hook.hook);
        let found = known.iter().find(|p| p.0 == word).map(|p| p.1);
        found
            .map(|n| n.saturating_add(*more))
            .ok_or_else(|| Trouble::new(hook.priority_at, "invalid priority expression value in this context."))
    }
    fn hook_number(family: u8, hook: &Hook) -> Result<u32> {
        let words: &[&str] = match family {
            1 | 5 => hook_words(family),
            _ => &hook_words(1)[..5],
        };
        let found = match (family, &hook.hook[..]) {
            (3, "input") => Some(0),
            (3, "output") => Some(1),
            // The kernel says itself that it has no such hook.
            (3, "forward") => Some(2),
            (3, "prerouting" | "postrouting") => None,
            (_, word) => words.iter().position(|w| *w == word).map(|n| n as u32),
        };
        found.ok_or_else(|| {
            let what = format!("The {} family does not support this hook", family_word(family));
            Trouble::new(hook.name_at, what)
        })
    }
    fn put_devices(w: &mut Writer, devices: &[String], is_chain: bool) {
        let mut names: Vec<&String> = devices.iter().collect();
        names.sort();
        names.dedup();
        match &names[..] {
            [] => {}
            [one] if is_chain => w.text(3, one),
            many => w.nest(if is_chain { 4 } else { 3 }, |w| many.iter().for_each(|n| w.text(1, n))),
        }
    }

    fn chain(&mut self, verb: Verb, path: &Path, chain: &Chain, whole: Span) -> Result<()> {
        let family = path.family();
        let mut body = Body::default();
        body.name(1, &path.table, Like::Nothing);
        body.name(3, &path.name, Like::Nothing);
        if let Some(policy) = chain.policy {
            body.placed(chain.policy_at, Like::Nothing, "", |w| w.u32(5, policy));
        }
        let user = comment(chain.comment.as_ref());
        let mut kept = None;
        if let Some(hook) = &chain.hook {
            let has_devices = !hook.devices.is_empty();
            let number = if hook.kind.is_empty() { 0 } else { Self::hook_number(family, hook)? };
            if has_devices && (family != 5 && !(family == 1 && hook.hook == "ingress")) {
                return Err(Trouble::new(hook.device_at, "This chain type cannot be bound to device"));
            }
            if hook.kind.is_empty() {
                body.w.nest(4, |w| Self::put_devices(w, &hook.devices, true));
            } else {
                let priority = Self::priority(family, hook)?;
                if hook.kind == "nat" && family != 7 && priority <= -200 {
                    let what = "Chains of type \"nat\" must have a priority value above -200";
                    self.late.push(Trouble::new(hook.priority_at, what));
                }
                body.placed(if hook.kind_at.line == 0 { hook.at } else { hook.kind_at }, Like::Nothing, "", |w| w.text(7, &hook.kind));
                let from = body.w.0.len() as u32 + HEAD;
                let start = body.w.open(4);
                body.w.u32(1, number);
                body.w.u32(2, priority as u32);
                if has_devices {
                    body.placed(hook.device_at, Like::Nothing, "", |w| Self::put_devices(w, &hook.devices, true));
                }
                body.w.close(start);
                let to = body.w.0.len() as u32 + HEAD;
                body.places.push(Place { from, to, at: hook.at, like: Like::Hook, name: String::new() });
                kept = Some(Hook { number, priority, symbol: None, ..hook.clone() });
            }
        }
        if chain.flags != 0 {
            body.w.u32(10, chain.flags);
        }
        if !user.is_empty() {
            body.w.bytes(12, &user);
        }
        let only_new = if verb == Verb::Create { ONLY_NEW } else { 0 };
        self.batch.put(NEW_CHAIN, REQUEST | CREATE | only_new, family, body, whole);
        if let Some(sent) = self.batch.sent.last_mut() {
            let kind = chain.hook.as_ref().map(|h| h.kind.clone()).unwrap_or_default();
            let hook = chain.hook.as_ref().filter(|h| !h.kind.is_empty()).map(|h| h.at);
            let table = self.state.table(family, &path.table.text);
            let is_known = table.is_some_and(|t| t.chains.iter().any(|c| c.name == path.name.text));
            sent.chain = Some(OfChain {
                kind,
                name: path.name.text.clone(),
                family,
                table: path.table.text.clone(),
                hook,
                is_known,
            });
        }
        let Some(table) = self.state.table_mut(family, &path.table.text) else { return Ok(()) };
        match table.chains.iter_mut().find(|c| c.name == path.name.text) {
            Some(known) => known.policy = chain.policy.or(known.policy),
            None => table.chains.push(Chain {
                name: path.name.text.clone(),
                hook: kept,
                policy: chain.policy,
                comment: chain.comment.clone(),
                flags: chain.flags,
                ..Chain::default()
            }),
        }
        Ok(())
    }
    fn rules_of(&mut self, path: &Path, chain: &Chain) {
        for rule in &chain.rules {
            let done = self.rule(REQUEST | CREATE | APPEND, path, rule, rule.at, None);
            self.note(done);
        }
    }
    /// Take devices away from a chain.
    fn devices(&mut self, kind: u16, path: &Path, chain: &Chain, whole: Span) -> Result<()> {
        let mut body = Body::default();
        body.name(1, &path.table, Like::Nothing);
        body.name(3, &path.name, Like::Chain);
        if let Some(hook) = &chain.hook {
            body.placed(hook.device_at, Like::Nothing, "", |w| {
                w.nest(4, |w| Self::put_devices(w, &hook.devices, true));
            });
        }
        self.batch.put(kind, REQUEST, path.family(), body, whole);
        Ok(())
    }
    fn rename(&mut self, path: &Path, to: &Name, whole: Span) -> Result<()> {
        self.needs_table(path)?;
        let family = path.family();
        let like = self.state.like_chain(&path.name.text);
        let table = self.state.table_mut(family, &path.table.text);
        let chain = table.and_then(|t| t.chains.iter_mut().find(|c| c.name == path.name.text));
        let Some(chain) = chain else { return Err(Trouble::new(path.name.at, missing(like))) };
        let mut body = Body::default();
        body.w.text(1, &path.table.text);
        body.w.text(3, &to.text);
        body.w.u64(2, chain.handle);
        chain.name.clone_from(&to.text);
        self.batch.put(NEW_CHAIN, REQUEST, family, body, whole);
        Ok(())
    }

    // Rules.

    fn rule_task(&mut self, verb: Verb, path: &Path, rule: &Rule, whole: Span) -> Result<()> {
        let flags = match verb {
            Verb::Replace => REQUEST | REPLACE,
            Verb::Insert => REQUEST | CREATE,
            _ => REQUEST | CREATE | APPEND,
        };
        let mut rule = rule.clone();
        rule.at = whole;
        self.rule(flags, path, &rule, whole, Some(verb))
    }

    fn delete_rule(&mut self, task: &Task, path: &Path, whole: Span) -> Result<()> {
        let destroys = matches!(task, Task::Rule(Verb::Destroy, ..));
        let mut body = Body::default();
        body.name(1, &path.table, Like::Table);
        body.name(2, &path.name, Like::Chain);
        if let Some((handle, at)) = path.handle {
            body.placed(at, Like::Nothing, "", |w| w.u64(3, handle));
            if let Some(t) = self.state.table_mut(path.family(), &path.table.text) {
                for c in t.chains.iter_mut().filter(|c| c.name == path.name.text) {
                    c.raw.retain(|r| r.handle != handle);
                }
            }
        }
        let kind = if destroys { DESTROY_RULE } else { DELETE_RULE };
        self.batch.put(kind, REQUEST, path.family(), body, whole);
        Ok(())
    }

    /// The steps of a rule as the listing of this run shall show them.
    fn own_names(steps: &mut [Kx]) {
        for step in steps {
            match step {
                Kx::Lookup { set, set_id, .. } | Kx::ObjectMap { set, set_id, .. } if set.contains("%d") => {
                    *set = format!("{set}:{set_id}");
                }
                Kx::Immediate(_, Data::Verdict(v)) => {
                    if let Goal::Id(id) = v.1 {
                        v.1 = Goal::Name(format!("chain:{id}"));
                    }
                }
                _ => {}
            }
        }
    }

    fn rule(&mut self, flags: u16, path: &Path, rule: &Rule, whole: Span, verb: Option<Verb>) -> Result<()> {
        let family = path.family();
        let table = path.table.text.clone();
        let mut next = self.state.next;
        let mut maker = Maker::new(&*self.state, family, &table, &mut next);
        let steps = maker.rule(rule);
        let made = std::mem::take(&mut maker.made);
        self.state.next = next;
        let steps = steps.map_err(|t| self.no_table_for(t, path))?;
        if made.iter().any(|m| matches!(m, Made::Set(set, ..) if set.flags & ANONYMOUS == 0)) {
            self.needs_table(path)?;
        }
        for one in made {
            self.made(one, path, whole);
        }
        let mut position = None;
        let mut mark = None;
        if let Some((n, at)) = path.index {
            let table = self.state.table(family, &table);
            let chain = table.and_then(|t| t.chains.iter().find(|c| c.name == path.name.text));
            let Some(chain) = chain else {
                let table = self.state.table(family, &path.table.text).is_some();
                let place = if table { path.name.at } else { path.table.at };
                return Err(Trouble::new(place, failed(2)));
            };
            let Some(raw) = chain.raw.get(n as usize) else {
                return Err(Trouble::new(at, failed(2)));
            };
            position = Some(raw.handle);
        }
        // A rule without a handle is one of this transaction, which has a number for it.
        if let Some(handle) = position.filter(|h| *h >= OWN) {
            mark = Some((handle - OWN) as u32);
            position = None;
        }
        let mut body = Body::default();
        body.name(1, &path.table, Like::Table);
        body.name(2, &path.name, Like::Chain);
        if verb == Some(Verb::Replace) {
            if let Some((handle, at)) = path.handle {
                body.placed(at, Like::Nothing, "", |w| w.u64(3, handle));
            }
        } else {
            position = position.or(path.handle.map(|h| h.0));
        }
        self.steps(&mut body, &path.name.text, &steps, verb.is_none());
        let user = comment(rule.comment.as_ref());
        if !user.is_empty() {
            body.w.bytes(7, &user);
        }
        if let Some(position) = position {
            body.w.u64(6, position);
        }
        self.rules += 1;
        let number = self.rules;
        body.w.u32(9, number);
        if let Some(mark) = mark {
            body.w.u32(10, mark);
        }
        self.batch.put(NEW_RULE, flags, family, body, whole);
        let mut kept: Vec<Kx> = steps.into_iter().map(|s| s.kx).collect();
        Self::own_names(&mut kept);
        let raw = Raw { handle: OWN + u64::from(number), steps: kept, user };
        let chain = self.state.table_mut(family, &table).and_then(|t| t.chains.iter_mut().find(|c| c.name == path.name.text));
        if let Some(chain) = chain {
            let wanted = position.or(mark.map(|m| OWN + u64::from(m)));
            let found = wanted.and_then(|w| chain.raw.iter().position(|r| r.handle == w));
            match verb {
                Some(Verb::Replace) => {
                    let old = path.handle.map(|h| h.0);
                    if let Some(old) = chain.raw.iter_mut().find(|r| Some(r.handle) == old) {
                        *old = raw;
                    }
                }
                Some(Verb::Insert) => chain.raw.insert(found.unwrap_or(0), raw),
                _ => chain.raw.insert(found.map_or(chain.raw.len(), |n| n + 1), raw),
            }
        }
        Ok(())
    }
    /// A set that is not there because its table is not is a mistake in the name of the table.
    fn no_table_for(&self, trouble: Trouble, path: &Path) -> Trouble {
        let is_missing = trouble.what.starts_with(NOT_THERE);
        if is_missing && self.state.table(path.family(), &path.table.text).is_none() {
            let like = self.state.like_table(&path.table.text, path.family());
            return Trouble::new(path.table.at, missing(like));
        }
        trouble
    }
    fn steps(&self, body: &mut Body, chain: &str, steps: &[Step], is_block: bool) {
        let start = body.w.open(4);
        for step in steps {
            // Only a jump names a chain that could be missing. The names of the others are at hand
            // where whole tables are given.
            let like = if is_block && matches!(step.kx, Kx::Immediate(_, Data::Verdict(..))) { Like::Step } else { Like::Nothing };
            body.placed(step.at, like, chain, |w| step.kx.write(w, 1));
        }
        body.w.close(start);
    }
    /// A set or a chain that a rule brings with it.
    fn made(&mut self, made: Made, path: &Path, whole: Span) {
        let family = path.family();
        match made {
            Made::Set(set, id, items) => {
                let mut set = *set;
                let whole = if set.at.line == 0 { whole } else { set.at };
                let named = Path { name: Name { text: set.name.clone(), at: Span::default() }, ..path.clone() };
                self.put_set(REQUEST | CREATE, &named, &set, id, whole);
                self.put_elements(NEW_ELEMENTS, REQUEST | CREATE, &named, Some(id), &items, whole);
                if set.name.contains("%d") {
                    set.name = format!("{}:{id}", set.name);
                }
                set.items = items;
                if let Some(t) = self.state.table_mut(family, &path.table.text) {
                    t.sets.push(set);
                }
            }
            Made::Chain(id) => {
                let mut body = Body::default();
                body.w.text(1, &path.table.text);
                body.w.u32(11, id);
                body.w.u32(10, 4);
                self.batch.put(NEW_CHAIN, REQUEST | CREATE, family, body, Span::default());
                if let Some(t) = self.state.table_mut(family, &path.table.text) {
                    t.chains.push(Chain { name: format!("chain:{id}"), flags: 4, ..Chain::default() });
                }
            }
            Made::Rule(id, steps, rule) => {
                let mut body = Body::default();
                body.name(1, &path.table, Like::Nothing);
                body.w.u32(11, id);
                self.steps(&mut body, &path.name.text, &steps, false);
                let user = comment(rule.comment.as_ref());
                if !user.is_empty() {
                    body.w.bytes(7, &user);
                }
                self.batch.put(NEW_RULE, REQUEST | CREATE | APPEND, family, body, rule.at);
                let mut kept: Vec<Kx> = steps.into_iter().map(|s| s.kx).collect();
                Self::own_names(&mut kept);
                let name = format!("chain:{id}");
                let table = self.state.table_mut(family, &path.table.text);
                if let Some(c) = table.and_then(|t| t.chains.iter_mut().find(|c| c.name == name)) {
                    c.raw.push(Raw { handle: 0, steps: kept, user });
                }
            }
        }
    }

    // Sets.

    fn set_task(&mut self, verb: Verb, path: &Path, set: &Set, whole: Span) -> Result<()> {
        self.needs_table(path)?;
        self.set(verb, path, set, whole)
    }
    /// The types of an expression after `typeof`. Each part stands for itself, so parts of two
    /// protocols may stand together.
    fn typed(&self, path: &Path, e: &Expr) -> Result<Expr> {
        let mut next = (0, 0);
        let one = |e: &Expr, next: &mut (u32, u32)| {
            let mut maker = Maker::new(&*self.state, path.family(), &path.table.text, next);
            maker.is_free = true;
            maker.field(e)
        };
        let Node::Concat(parts) = &e.node else { return one(e, &mut next) };
        let parts = parts.iter().map(|p| one(p, &mut next)).collect::<Result<Vec<_>>>()?;
        let ty = Ty(parts.iter().map(Expr::part).collect());
        let mut bits = 0;
        for part in &parts {
            bits += part.part().room() as u32 * 8;
            if bits > 512 {
                let what = format!("Concatenation of size {bits} exceeds maximum size of 512");
                return Err(Trouble::new(part.at, what));
            }
        }
        Ok(Expr { node: Node::Concat(parts), at: e.at, ty })
    }
    /// A declaration with its types worked out.
    fn whole_set(&self, path: &Path, set: &Set) -> Result<Set> {
        let mut set = set.clone();
        set.name.clone_from(&path.name.text);
        if let Some(e) = &set.key_of {
            let e = self.typed(path, e)?;
            set.key = e.ty.clone();
            set.key_of = Some(e);
        }
        if let Some(e) = &set.data_of {
            let e = self.typed(path, e)?;
            set.data = Some(e.ty.clone());
            set.data_of = Some(e);
        }
        let is_plain = |ty: &Ty| ty.0.iter().find(|p| matches!(p.ty.name, "verdict" | "integer" | "string")).map(|p| p.ty.name);
        if let Some(name) = is_plain(&set.key).filter(|_| set.key_of.is_none()) {
            let what = format!(
                "unqualified type {name} specified in {} definition. Try \"typeof expression\" instead of \"type datatype\".",
                if set.is_map { "map" } else { "set" }
            );
            return Err(Trouble::new(set.body_at, what));
        }
        if set.merge && set.flags & INTERVAL == 0 {
            return Err(Trouble::new(set.body_at, "auto-merge only works with interval sets"));
        }
        if set.flags & INTERVAL != 0 && set.key.0.len() > 1 {
            set.flags |= CONCAT;
            set.merge = false;
        }
        Ok(set)
    }
    fn set(&mut self, verb: Verb, path: &Path, set: &Set, whole: Span) -> Result<()> {
        let mut set = self.whole_set(path, set)?;
        let known = self.state.table(path.family(), &path.table.text).and_then(|t| t.sets.iter().find(|s| s.name == set.name));
        let is_filled = known.map_or_else(|| self.filled.contains(&Self::key(path)), |s| s.flags & DYNAMIC != 0);
        if !set.is_map && is_filled {
            set.flags |= DYNAMIC;
        }
        self.state.next.0 += 1;
        let id = self.state.next.0;
        let elems = set.elems.take().unwrap_or_default();
        let mut next = self.state.next;
        let mut maker = Maker::new(&*self.state, path.family(), &path.table.text, &mut next);
        let shape = Shape { set: &set, created: true };
        self.needs_counters(&set, &elems)?;
        let only_new = if verb == Verb::Create { ONLY_NEW } else { 0 };
        let key = Self::key(path);
        let table = self.state.table(path.family(), &path.table.text);
        let is_known = table.is_some_and(|t| t.sets.iter().any(|s| s.name == set.name));
        if is_known && set.flags & INTERVAL != 0 && set.key.0.len() == 1 && !elems.is_empty() {
            // Ranges join, or run into, those that the set has already.
            drop(maker);
            self.put_set(REQUEST | CREATE | only_new, path, &set, id, whole);
            self.made.insert(key, id);
            return self.elements_task(Verb::Add, path, &elems, set.elems_at);
        }
        let items = elems::items(&mut maker, &shape, &elems);
        let made = std::mem::take(&mut maker.made);
        self.state.next = next;
        for one in made {
            self.made(one, path, whole);
        }
        // A set whose elements are wrong is there for what follows.
        let items = items.unwrap_or_else(|trouble| {
            self.troubles.push(trouble);
            Vec::new()
        });
        self.put_set(REQUEST | CREATE | only_new, path, &set, id, whole);
        let mut inside = path.clone();
        inside.name.at = set.body_at;
        inside.table.at = path.name.at;
        self.put_elements(NEW_ELEMENTS, REQUEST | CREATE, &inside, Some(id), &items, set.elems_at);
        self.made.insert(key.clone(), id);
        self.settle(&key);
        let Some(table) = self.state.table_mut(path.family(), &path.table.text) else { return Ok(()) };
        match table.sets.iter_mut().find(|s| s.name == set.name) {
            Some(known) => known.items.extend(items),
            None => {
                set.items = items;
                table.sets.push(set);
                self.known.insert(key);
            }
        }
        Ok(())
    }
    /// The counters that elements are given belong to the declaration first.
    fn needs_counters(&self, set: &Set, elems: &[Elem]) -> Result<()> {
        let with = elems.iter().flat_map(|e| &e.counters).next();
        match with {
            Some(stmt) if set.with.is_empty() => {
                let word = if set.is_map { "map" } else { "set" };
                Err(Trouble::new(stmt.at, format!("missing statement in {word} declaration")))
            }
            _ => Ok(()),
        }
    }

    fn put_set(&mut self, flags: u16, path: &Path, set: &Set, id: u32, whole: Span) {
        let mut body = Body::default();
        body.name(1, &path.table, Like::Table);
        body.name(2, &path.name, Like::Nothing);
        let w = &mut body.w;
        let many = if set.with.len() > 1 { EXPRESSIONS } else { 0 };
        w.u32(3, set.flags | many);
        w.u32(4, set.key.id());
        w.u32(5, set.key_len() as u32);
        if set.object != 0 {
            w.u32(15, set.object);
        } else if let Some(data) = &set.data {
            w.u32(6, data.id());
            w.u32(7, set.data_len() as u32);
        }
        w.u32(10, id);
        // A set that never changes needs no word on how it is to grow.
        let grows = set.flags & CONSTANT == 0;
        if let Some(policy) = set.policy.filter(|p| *p != 0 && grows) {
            w.u32(8, policy);
        }
        let is_wide = set.flags & CONCAT != 0;
        let size = set.size.filter(|_| grows);
        if size.is_some() || is_wide {
            w.nest(9, |w| {
                if let Some(size) = size {
                    w.u32(1, size);
                }
                if is_wide {
                    w.nest(2, |w| {
                        for part in &set.key.0 {
                            w.nest(1, |w| w.u32(1, part.len() as u32));
                        }
                    });
                }
            });
        }
        if let Some(ms) = set.timeout {
            w.u64(11, ms);
        }
        if let Some(ms) = set.gc {
            w.u32(12, ms as u32);
        }
        w.bytes(13, &remember(set));
        let with: Vec<Kx> = set.with.iter().filter_map(|s| crate::make::counting(&s.act)).collect();
        match &with[..] {
            [] => {}
            [one] => one.write(w, 17),
            many => w.nest(18, |w| many.iter().for_each(|e| e.write(w, 1))),
        }
        self.batch.put(NEW_SET, flags, path.family(), body, whole);
    }

    fn put_elements(&mut self, kind: u16, flags: u16, path: &Path, id: Option<u32>, items: &[Item], whole: Span) {
        let mut items = items.iter().peekable();
        while items.peek().is_some() {
            let mut body = Body::default();
            body.name(1, &path.table, Like::Nothing);
            body.name(2, &path.name, Like::Set);
            if let Some(id) = id {
                body.w.u32(4, id);
            }
            let start = body.w.open(3);
            while let Some(item) = items.next() {
                body.placed(item.at, Like::Nothing, "", |w| item.write(w));
                if body.w.0.len() > MOST {
                    break;
                }
            }
            body.w.close(start);
            // An element without a place of its own is the end of a range, and belongs to all.
            let mut last = whole;
            for place in &mut body.places {
                if place.at.line == 0 {
                    place.at = last;
                }
                last = place.at;
            }
            self.batch.put(kind, flags, path.family(), body, whole);
        }
    }

    /// The elements of a set that the kernel has, read when a command first needs them.
    fn learn(&mut self, path: &Path) -> Result<()> {
        let key = Self::key(path);
        if !self.known.insert(key) {
            return Ok(());
        }
        let family = path.family();
        let at = self.state.tables.iter().position(|t| t.family == family && t.name == path.table.text);
        let Some(at) = at else { return Ok(()) };
        let n = self.state.tables[at].sets.iter().position(|s| s.name == path.name.text);
        let Some(n) = n else { return Ok(()) };
        self.state.read_elements(at, n, GET_ELEMENTS).map_err(|e| Trouble::new(path.name.at, file_error(&e)))
    }
    /// Put the ranges that commands changed back into their set.
    fn settle(&mut self, key: &(u8, String, String)) {
        let Some(held) = self.held.remove(key) else { return };
        let Some(table) = self.state.table_mut(key.0, &key.1) else { return };
        let Some(set) = table.sets.iter_mut().find(|s| s.name == key.2) else { return };
        let mut items = Vec::new();
        let len = set.key_len();
        let all = held.ranges.into_iter().map(|(low, (high, item))| Interval { low, high, at: Span::default(), item });
        lay_out(set, all.collect(), len, false, &mut items);
        items.extend(set.items.iter().filter(|i| i.flags & elems::CATCH_ALL != 0).cloned());
        set.items = items;
    }
    pub fn settle_all(&mut self) {
        let keys: Vec<_> = self.held.keys().cloned().collect();
        for key in keys {
            self.settle(&key);
        }
    }

    /// The set that elements are for. Its name and its table are looked up here.
    fn find_set(&self, path: &Path) -> Result<Set> {
        self.needs_table(path)?;
        let table = self.state.table(path.family(), &path.table.text);
        let set = table.and_then(|t| t.sets.iter().find(|s| s.name == path.name.text && s.flags & ANONYMOUS == 0));
        match set {
            Some(set) => Ok(set.head()),
            None => Err(Trouble::new(path.name.at, missing(self.state.like_set(&path.name.text)))),
        }
    }
    /// The elements of a command, as ranges and as elements that are none.
    fn read_items(&mut self, path: &Path, set: &Set, elems: &[Elem], created: bool, whole: Span) -> Result<(Vec<Interval>, Vec<Item>)> {
        let mut next = self.state.next;
        let mut maker = Maker::new(&*self.state, path.family(), &path.table.text, &mut next);
        let shape = Shape { set, created };
        let found = split(&mut maker, &shape, elems);
        let made = std::mem::take(&mut maker.made);
        self.state.next = next;
        for one in made {
            self.made(one, path, whole);
        }
        found
    }

    fn elements_task(&mut self, verb: Verb, path: &Path, elems: &[Elem], whole: Span) -> Result<()> {
        if matches!(verb, Verb::Get | Verb::Reset) {
            self.find_set(path)?;
            return Ok(());
        }
        let set = self.find_set(path)?;
        let adds = matches!(verb, Verb::Add | Verb::Create);
        if adds {
            self.needs_counters(&set, elems)?;
        }
        // What is deleted is found by its key alone.
        let bare: Vec<Elem>;
        let (set, elems) = if adds {
            (set, elems)
        } else {
            bare = elems.iter().map(|e| Elem::new(e.key.clone())).collect();
            (Set { is_map: false, object: 0, ..set }, &bare[..])
        };
        let (kind, flags) = match verb {
            Verb::Add => (NEW_ELEMENTS, REQUEST | CREATE),
            Verb::Create => (NEW_ELEMENTS, REQUEST | CREATE | ONLY_NEW),
            Verb::Destroy => (DESTROY_ELEMENTS, REQUEST),
            _ => (DELETE_ELEMENTS, REQUEST),
        };
        let id = self.made.get(&Self::key(path)).copied().filter(|_| adds);
        let is_ranges = set.flags & INTERVAL != 0 && set.key.0.len() == 1;
        let (intervals, others) = self.read_items(path, &set, elems, false, whole)?;
        if !is_ranges {
            self.put_elements(kind, flags, path, id, &others, whole);
            let table = self.state.table_mut(path.family(), &path.table.text);
            if let Some(set) = table.and_then(|t| t.sets.iter_mut().find(|s| s.name == path.name.text)) {
                if adds {
                    set.items.extend(others);
                } else {
                    set.items.retain(|i| !others.iter().any(|o| o.key == i.key && o.end == i.end));
                }
            }
            return Ok(());
        }
        self.learn(path)?;
        let key = Self::key(path);
        if !self.held.contains_key(&key) {
            let table = self.state.table(path.family(), &path.table.text);
            let items = table.and_then(|t| t.sets.iter().find(|s| s.name == path.name.text)).map(|s| ranges(&s.items));
            self.held.insert(key.clone(), Held { ranges: items.unwrap_or_default() });
        }
        let table = self.state.table_mut(path.family(), &path.table.text);
        if let Some(known) = table.and_then(|t| t.sets.iter_mut().find(|s| s.name == path.name.text)) {
            // What stands for all other keys is in no range.
            for one in others.iter().filter(|i| i.flags & CATCH_ALL != 0) {
                let is_there = known.items.iter().any(|i| i.flags & CATCH_ALL != 0);
                match adds {
                    true if !is_there => known.items.push(one.clone()),
                    false if !is_there => return Err(Trouble::new(one.at, "element does not exist")),
                    false => known.items.retain(|i| i.flags & CATCH_ALL == 0),
                    _ => {}
                }
            }
        }
        let Some(held) = self.held.get_mut(&key) else { return Ok(()) };
        let created = held.ranges.is_empty();
        let len = set.key_len();
        let mut gone = Vec::new();
        let mut fresh = Vec::new();
        if adds {
            for next in spans(&set, intervals)? {
                held.add(&set, next, &mut gone, &mut fresh)?;
            }
        } else {
            for next in intervals {
                held.take(&set, &next, &mut gone, &mut fresh)?;
            }
        }
        let lay = |list: Vec<Interval>, created: bool, set: &Set| {
            let mut out = Vec::new();
            // Each range that goes is named by itself, in the order of the command.
            if created || adds {
                lay_out(set, list, len, created, &mut out);
            } else {
                list.into_iter().for_each(|one| lay_out(set, vec![one], len, false, &mut out));
            }
            out
        };
        let gone = {
            let mut out = Vec::new();
            for one in gone {
                lay_out(&set, vec![one], len, false, &mut out);
            }
            out
        };
        fresh.sort_by_key(|i: &Interval| i.low);
        let mut fresh = lay(fresh, created && adds, &set);
        if adds {
            fresh.extend(others);
            self.put_elements(DELETE_ELEMENTS, REQUEST, path, None, &gone, whole);
            self.put_elements(kind, flags, path, id, &fresh, whole);
        } else {
            self.put_elements(kind, flags, path, None, &[gone, others].concat(), whole);
            self.put_elements(NEW_ELEMENTS, REQUEST | CREATE, path, None, &fresh, whole);
        }
        Ok(())
    }

    // Objects and flowtables.

    fn object(&mut self, verb: Verb, path: &Path, object: &Object, whole: Span) -> Result<()> {
        let family = path.family();
        let mut body = Body::default();
        body.w.text(1, &path.table.text);
        body.name(2, &path.name, Like::Nothing);
        body.w.u32(3, object.thing.kind());
        let user = comment(object.comment.as_ref());
        if !user.is_empty() {
            body.w.bytes(8, &user);
        }
        body.w.nest(4, |w| Self::thing(w, &object.thing, family));
        let only_new = if verb == Verb::Create { ONLY_NEW } else { 0 };
        self.batch.put(NEW_OBJECT, REQUEST | CREATE | only_new, family, body, whole);
        let mut kept = object.clone();
        kept.name.clone_from(&path.name.text);
        if let Thing::Helper { family: f, .. } | Thing::Timeout { family: f, .. } | Thing::Expectation { family: f, .. } = &mut kept.thing {
            *f = if *f == 0 { family.into() } else { *f };
        }
        if let Some(t) = self.state.table_mut(family, &path.table.text) {
            if !t.objects.iter().any(|o| o.name == kept.name && o.thing.kind() == kept.thing.kind()) {
                t.objects.push(kept);
            }
        }
        Ok(())
    }
    fn thing(w: &mut Writer, thing: &Thing, family: u8) {
        match thing {
            Thing::Counter { packets, bytes } => {
                w.u64(1, *bytes);
                w.u64(2, *packets);
            }
            Thing::Quota(quota) => kx::quota(w, quota),
            Thing::Limit(limit) => kx::limit(w, limit),
            Thing::Helper { kind, protocol, family: of } => {
                w.text(1, kind);
                if *of != 0 {
                    w.u16(2, *of);
                }
                w.u8(3, *protocol);
            }
            Thing::Timeout { protocol, family: of, policy } => {
                if *of != 0 {
                    w.u16(1, *of);
                }
                w.u8(2, *protocol);
                w.nest(3, |w| {
                    for (at, (_, usual)) in timeout_states(*protocol).iter().enumerate() {
                        let given = policy.iter().rev().find(|p| usize::from(p.0) == at);
                        w.u32(at as u16 + 1, given.map_or(*usual, |p| p.1));
                    }
                });
            }
            Thing::Secmark(text) => w.text(1, text),
            Thing::Expectation { protocol, family: of, port, timeout, size } => {
                if *of != 0 {
                    w.u16(1, *of);
                }
                w.u8(2, *protocol);
                w.u16(3, *port);
                w.bytes(4, &timeout.to_ne_bytes());
                w.u8(5, *size);
            }
            Thing::Synproxy { mss, wscale, flags } => kx::synproxy(w, *mss, *wscale, *flags),
            Thing::Unknown(_) => {}
        }
        let _ = family;
    }

    fn flowtable(&mut self, verb: Verb, path: &Path, flowtable: &Flowtable, whole: Span) -> Result<()> {
        let family = path.family();
        let mut body = Body::default();
        body.w.text(1, &path.table.text);
        body.name(2, &path.name, Like::Nothing);
        body.w.u32(7, flowtable.flags);
        let mut kept = flowtable.clone();
        if let Some(hook) = &flowtable.hook {
            if !hook.hook.is_empty() && hook.hook != "ingress" {
                return Err(Trouble::new(hook.at, format!("invalid hook {}", hook.hook)));
            }
            let priority = Self::priority(family, hook)?;
            body.placed(hook.device_at, Like::Nothing, "", |w| {
                w.nest(3, |w| {
                    if !hook.hook.is_empty() {
                        w.u32(1, 0);
                        w.u32(2, priority as u32);
                    }
                    Self::put_devices(w, &hook.devices, false);
                });
            });
            kept.hook = Some(Hook { priority, symbol: None, ..hook.clone() });
        }
        let only_new = if verb == Verb::Create { ONLY_NEW } else { 0 };
        self.batch.put(NEW_FLOWTABLE, REQUEST | CREATE | only_new, family, body, whole);
        kept.name.clone_from(&path.name.text);
        if let Some(t) = self.state.table_mut(family, &path.table.text) {
            if !t.flowtables.iter().any(|f| f.name == kept.name) {
                t.flowtables.push(kept);
            }
        }
        Ok(())
    }
    fn flowtable_devices(&mut self, path: &Path, flowtable: &Flowtable, whole: Span) -> Result<()> {
        let mut body = Body::default();
        body.w.text(1, &path.table.text);
        body.name(2, &path.name, Like::Flowtable);
        let devices = flowtable.hook.as_ref().map(|h| h.devices.clone()).unwrap_or_default();
        body.w.nest(3, |w| Self::put_devices(w, &devices, false));
        self.batch.put(DELETE_FLOWTABLE, REQUEST, path.family(), body, whole);
        Ok(())
    }

    // What goes away.

    fn delete(&mut self, verb: Verb, what: What, path: &Path, whole: Span) -> Result<()> {
        let family = path.family();
        let destroys = verb == Verb::Destroy;
        let either = |a: u16, b: u16| if destroys { b } else { a };
        let mut body = Body::default();
        // The kind of the message, the attribute with the handle, what to offer for a name of a
        // table that is not there, and for the name itself.
        let (kind, handle, of_table, like) = match what {
            What::Table => (either(DELETE_TABLE, DESTROY_TABLE), 4, Like::Table, Like::Table),
            What::Chain => {
                let of_table = if destroys { Like::Table } else { Like::Nothing };
                (either(DELETE_CHAIN, DESTROY_CHAIN), 2, of_table, Like::Chain)
            }
            What::Set | What::Map => (either(DELETE_SET, DESTROY_SET), 16, Like::Table, Like::Set),
            What::Object(_) => {
                let of_table = if destroys { Like::Nothing } else { Like::Table };
                (either(DELETE_OBJECT, DESTROY_OBJECT), 6, of_table, Like::Object)
            }
            _ => {
                let of_table = if destroys { Like::Table } else { Like::Nothing };
                (either(DELETE_FLOWTABLE, DESTROY_FLOWTABLE), 5, of_table, Like::Flowtable)
            }
        };
        if !path.table.text.is_empty() {
            body.name(1, &path.table, of_table);
        }
        if !path.name.text.is_empty() {
            body.name(if what == What::Chain { 3 } else { 2 }, &path.name, like);
        }
        if let Some((n, at)) = path.handle {
            body.placed(at, Like::Nothing, "", |w| w.u64(handle, n));
        }
        if let What::Object(kind) = what {
            body.w.u32(3, kind);
            body.w.nest(4, |_| {});
        }
        self.batch.put(kind, REQUEST, family, body, whole);
        self.forget(what, path);
        Ok(())
    }
    fn forget(&mut self, what: What, path: &Path) {
        let family = path.family();
        let name = &path.name.text;
        let handle = path.handle.map(|h| h.0);
        let is = |other: &str, n: u64| if handle.is_some() { Some(n) == handle } else { other == name };
        if what == What::Table {
            let table = &path.table.text;
            self.state.tables.retain(|t| t.family != family || !(t.name == *table || handle == Some(t.handle)));
            self.held.retain(|k, _| k.0 != family || k.1 != *table);
            self.made.retain(|k, _| k.0 != family || k.1 != *table);
            return;
        }
        let Some(t) = self.state.table_mut(family, &path.table.text) else { return };
        match what {
            What::Chain => t.chains.retain(|c| !is(&c.name, c.handle)),
            What::Set | What::Map => {
                t.sets.retain(|s| !is(&s.name, s.handle));
                let key = Self::key(path);
                self.held.remove(&key);
                self.made.remove(&key);
            }
            What::Object(kind) => t.objects.retain(|o| o.thing.kind() != kind || !is(&o.name, o.handle)),
            _ => t.flowtables.retain(|f| !is(&f.name, f.handle)),
        }
    }

    fn flush(&mut self, what: What, path: &Path, whole: Span) -> Result<()> {
        let family = path.family();
        let mut body = Body::default();
        match what {
            What::Table | What::Chain => {
                body.name(1, &path.table, Like::Nothing);
                if what == What::Chain {
                    body.name(2, &path.name, Like::Chain);
                }
                if let Some(t) = self.state.table_mut(family, &path.table.text) {
                    let is = |c: &&mut Chain| what == What::Table || c.name == path.name.text;
                    t.chains.iter_mut().filter(is).for_each(|c| c.raw.clear());
                }
                self.batch.put(DELETE_RULE, REQUEST, family, body, whole);
            }
            _ => {
                let set = self.find_set(path)?;
                let is_wrong = match what {
                    What::Set => set.is_map || set.flags & DYNAMIC != 0 && false,
                    What::Map => !set.is_map,
                    _ => set.flags & DYNAMIC == 0,
                };
                if is_wrong {
                    return Err(Trouble::new(path.name.at, NOT_THERE));
                }
                body.name(2, &path.name, Like::Set);
                body.name(1, &path.table, Like::Table);
                self.batch.put(DELETE_ELEMENTS, REQUEST, family, body, whole);
                let key = Self::key(path);
                self.held.remove(&key);
                self.known.insert(key);
                if let Some(t) = self.state.table_mut(family, &path.table.text) {
                    t.sets.iter_mut().filter(|s| s.name == path.name.text).for_each(|s| s.items.clear());
                }
            }
        }
        Ok(())
    }
}

/// A rule of this transaction has its number above this in place of a handle.
const OWN: u64 = 1 << 48;

impl Held {
    /// The ranges that share a number with one, or that touch it where `touches` is.
    fn near(&self, low: u128, high: u128, touches: bool) -> Vec<u128> {
        let (from, to) = if touches { (low.saturating_sub(1), high.saturating_add(1)) } else { (low, high) };
        let mut out: Vec<u128> = Vec::new();
        for (start, (end, _)) in self.ranges.range(..=to).rev() {
            if *end < from {
                break;
            }
            out.push(*start);
        }
        out.reverse();
        out
    }
    fn add(&mut self, set: &Set, mut next: Interval, gone: &mut Vec<Interval>, fresh: &mut Vec<Interval>) -> Result<()> {
        let joins = set.merge && !set.is_map;
        let near = self.near(next.low, next.high, joins);
        if !joins {
            if let Some((high, _)) = near.first().and_then(|n| self.ranges.get(n)) {
                let is_same = near[..] == [next.low] && *high == next.high;
                let known = near.first().and_then(|n| self.ranges.get(n)).map(|r| r.1.at).filter(|at| at.line != 0);
                if let (false, Some(known)) = (is_same, known) {
                    let (later, earlier) = if near[0] > next.low { (known, next.at) } else { (next.at, known) };
                    return Err(Trouble::with(later, earlier, "conflicting intervals specified"));
                }
                if !is_same {
                    return Err(Trouble::new(next.at, "interval overlaps with an existing one"));
                }
            }
        } else if let [one] = near[..] {
            // What is there already has room for it.
            if one <= next.low && self.ranges.get(&one).is_some_and(|r| r.0 >= next.high) {
                return Ok(());
            }
        }
        if joins {
            for low in near {
                let Some((high, item)) = self.ranges.remove(&low) else { continue };
                next.low = next.low.min(low);
                next.high = next.high.max(high);
                let old = Interval { low, high, item, at: next.at };
                match fresh.iter().position(|f| f.low == low) {
                    Some(at) => {
                        fresh.remove(at);
                    }
                    None => gone.push(old),
                }
            }
        }
        self.ranges.insert(next.low, (next.high, next.item.clone()));
        fresh.push(next);
        Ok(())
    }
    fn take(&mut self, set: &Set, next: &Interval, gone: &mut Vec<Interval>, fresh: &mut Vec<Interval>) -> Result<()> {
        let near = self.near(next.low, next.high, false);
        let missing = || Trouble::new(next.at, "element does not exist");
        let [low] = near[..] else { return Err(missing()) };
        let Some((high, item)) = self.ranges.get(&low).cloned() else { return Err(missing()) };
        let is_same = low == next.low && high == next.high;
        let is_inside = low <= next.low && high >= next.high;
        if !is_same && !(set.merge && is_inside) {
            return Err(missing());
        }
        self.ranges.remove(&low);
        match fresh.iter().position(|f| f.low == low) {
            Some(at) => {
                fresh.remove(at);
            }
            None => {
                let item = Item { flags: item.flags & !END, data: None, ..item.clone() };
                gone.push(Interval { low, high, item, at: next.at });
            }
        }
        let mut keep = |low: u128, high: u128| {
            self.ranges.insert(low, (high, item.clone()));
            fresh.push(Interval { low, high, item: item.clone(), at: next.at });
        };
        if low < next.low {
            keep(low, next.low - 1);
        }
        if high > next.high {
            keep(next.high + 1, high);
        }
        Ok(())
    }
}

