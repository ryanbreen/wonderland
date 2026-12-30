//! The rules that the kernel has: asked for table by table, and kept as the commands of a run
//! change them.
use crate::ast::*;
use crate::elems::{Item, CATCH_ALL};
use crate::kx::{self, Kx};
use crate::make::World;
use crate::names::Names;
use crate::parse::distance;
use crate::print::Printer;
use crate::proto::family_word;
use crate::raise::{recall, Reader8};
use crate::types::{self, numbered, Shown, INVALID};
use crate::wire::{message, text, Message, Messages, Reader, Writer};
use crate::link::Link;
use bu_sys::netcfg::Netlink;
use std::cell::Cell;
use std::io::{Error, ErrorKind, Result};

/// Whether this system's kernel can have rules.
pub const HAS_RULES: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

/// The part of nfnetlink that has the tables, and the one that has the hooks.
pub const TABLES: u16 = 10 << 8;
pub const HOOKS: u16 = 12 << 8;

pub const NEW_TABLE: u16 = 0;
pub const GET_TABLE: u16 = 1;
pub const DELETE_TABLE: u16 = 2;
pub const NEW_CHAIN: u16 = 3;
pub const GET_CHAIN: u16 = 4;
pub const DELETE_CHAIN: u16 = 5;
pub const NEW_RULE: u16 = 6;
pub const GET_RULE: u16 = 7;
pub const DELETE_RULE: u16 = 8;
pub const NEW_SET: u16 = 9;
pub const GET_SET: u16 = 10;
pub const DELETE_SET: u16 = 11;
pub const NEW_ELEMENTS: u16 = 12;
pub const GET_ELEMENTS: u16 = 13;
pub const DELETE_ELEMENTS: u16 = 14;
pub const NEW_GENERATION: u16 = 15;
pub const GET_GENERATION: u16 = 16;
pub const TRACE: u16 = 17;
pub const NEW_OBJECT: u16 = 18;
pub const GET_OBJECT: u16 = 19;
pub const DELETE_OBJECT: u16 = 20;
pub const RESET_OBJECT: u16 = 21;
pub const NEW_FLOWTABLE: u16 = 22;
pub const GET_FLOWTABLE: u16 = 23;
pub const DELETE_FLOWTABLE: u16 = 24;
pub const RESET_RULE: u16 = 25;
pub const DESTROY_TABLE: u16 = 26;
pub const DESTROY_CHAIN: u16 = 27;
pub const DESTROY_RULE: u16 = 28;
pub const DESTROY_SET: u16 = 29;
pub const DESTROY_ELEMENTS: u16 = 30;
pub const DESTROY_OBJECT: u16 = 31;
pub const DESTROY_FLOWTABLE: u16 = 32;
pub const RESET_ELEMENTS: u16 = 33;

/// A request for every thing of a kind: NLM_F_REQUEST and NLM_F_DUMP.
const DUMP: u16 = 0x301;
/// A request for one thing, with a word at its end.
const ONE: u16 = 5;
const ERROR: u16 = 2;
const DONE: u16 = 3;
/// The rules changed while the kernel listed them.
const INTERRUPTED: u16 = 0x10;

/// Send one request, and take each message of its answer. True where the answer was cut into by a
/// change of the rules.
fn ask(channel: &mut Link, kind: u16, flags: u16, family: u8, body: &[u8], take: &mut dyn FnMut(u16, &[u8])) -> Result<bool> {
    channel.send(&message(kind, flags, 1, family, 0, body))?;
    let mut is_cut = false;
    loop {
        let datagram = channel.answer()?;
        for Message { kind, flags, body, .. } in Messages(&datagram) {
            is_cut |= flags & INTERRUPTED != 0;
            match kind {
                ERROR | DONE => {
                    let code = body.get(..4).and_then(|b| b.try_into().ok()).map_or(0, i32::from_ne_bytes);
                    if code < 0 {
                        return Err(Error::from_raw_os_error(-code));
                    }
                    return Ok(is_cut);
                }
                _ => take(kind & 0xff, body),
            }
        }
    }
}

/// Every message that answers a request.
fn all(channel: &mut Link, kind: u16, flags: u16, family: u8, body: &[u8]) -> Result<Vec<Vec<u8>>> {
    // What was counted is told once, so a request that sets it back is never repeated.
    let is_reset = matches!(kind & 0xff, RESET_RULE | RESET_OBJECT | RESET_ELEMENTS);
    loop {
        let mut out = Vec::new();
        if !ask(channel, kind, flags, family, body, &mut |_, b| out.push(b.to_vec()))? || is_reset {
            return Ok(out);
        }
    }
}

/// The family of a message and its attributes.
pub fn open(body: &[u8]) -> (u8, Reader<'_>) {
    (body.first().copied().unwrap_or(0), Reader(body.get(4..).unwrap_or(&[])))
}

pub fn table(body: &[u8]) -> Table {
    let (family, r) = open(body);
    Table {
        family,
        name: r.text(1).unwrap_or_default(),
        flags: r.u32(2).unwrap_or(0),
        comment: comment(r.find(6), 0),
        handle: r.u64(4).unwrap_or(0),
        owner: r.u32(7),
        ..Table::default()
    }
}
fn comment(user: Option<&[u8]>, kind: u8) -> Option<String> {
    Reader8(user?).find(kind).map(text)
}

/// The names of hooks, in the order of their numbers.
pub fn hook_words(family: u8) -> &'static [&'static str] {
    match family {
        3 => &["input", "output"],
        5 => &["ingress", "egress"],
        _ => &["prerouting", "input", "forward", "output", "postrouting", "ingress"],
    }
}

fn devices(r: Option<Reader>) -> Vec<String> {
    let mut all: Vec<_> = r.into_iter().flatten().filter(|a| a.0 == 1).map(|a| text(a.1)).collect();
    // The kernel's order says nothing.
    all.sort();
    all
}

/// The table that a chain is in, and the chain.
pub fn chain(body: &[u8]) -> (u8, String, Chain) {
    let (family, r) = open(body);
    let hook = r.nest(4).map(|h| {
        let number = h.u32(1).unwrap_or(0);
        let mut all = devices(h.nest(4));
        if all.is_empty() {
            all.extend(h.text(3));
        }
        Hook {
            kind: r.text(7).unwrap_or_default(),
            hook: hook_words(family).get(number as usize).map_or_else(|| number.to_string(), |w| (*w).into()),
            number,
            priority: h.u32(2).unwrap_or(0) as i32,
            devices: all,
            ..Hook::default()
        }
    });
    let chain = Chain {
        name: r.text(3).unwrap_or_default(),
        policy: r.u32(5),
        comment: comment(r.find(12), 0),
        flags: r.u32(10).unwrap_or(0),
        handle: r.u64(2).unwrap_or(0),
        hook,
        ..Chain::default()
    };
    (family, r.text(1).unwrap_or_default(), chain)
}

/// The family, the table, and the chain of a rule, and the rule.
pub fn rule(body: &[u8]) -> (u8, String, String, Raw) {
    let (family, r) = open(body);
    let raw = Raw {
        handle: r.u64(3).unwrap_or(0),
        steps: r.nest(4).map(kx::list).unwrap_or_default(),
        user: r.find(7).unwrap_or(&[]).to_vec(),
    };
    (family, r.text(1).unwrap_or_default(), r.text(2).unwrap_or_default(), raw)
}

/// A type from the kernel's number for it, which has six bits for each part.
fn type_of(id: u32, len: usize, parts: &[u32]) -> Ty {
    if id == 0xffff_ff00 {
        return Ty::one(&types::VERDICT, 0);
    }
    let mut ids = Vec::new();
    let mut rest = id;
    while rest != 0 {
        ids.insert(0, rest & 0x3f);
        rest >>= 6;
    }
    if ids.is_empty() {
        ids.push(0);
    }
    let is_one = ids.len() == 1;
    let part = |(at, id): (usize, &u32)| {
        let ty = numbered(*id).unwrap_or(&INVALID);
        let told = if is_one { Some(len.min(64) as u32 * 8) } else { parts.get(at).map(|n| n.min(&64) * 8) };
        // A number has the length that the set gives it.
        let bits = if ty.bits == 0 || ty.is_integer() || ty == &INVALID { told.unwrap_or(32) } else { ty.bits };
        Part { ty, bits }
    };
    Ty(ids.iter().enumerate().map(part).collect())
}

pub fn set(body: &[u8]) -> (u8, String, Set) {
    let (family, r) = open(body);
    let user = Reader8(r.find(13).unwrap_or(&[]));
    let flags = r.u32(3).unwrap_or(0);
    let desc = r.nest(9);
    let lens: Vec<u32> = desc
        .and_then(|d| d.nest(2))
        .into_iter()
        .flatten()
        .filter_map(|(_, one)| Reader(one).u32(1))
        .collect();
    let key_len = r.u32(5).unwrap_or(0) as usize;
    let key_of = user.find(3).and_then(recall);
    let data_of = user.find(4).and_then(recall);
    let fits = |e: &Expr, len: usize| e.ty.len() == len;
    let key_of = key_of.filter(|e| fits(e, key_len));
    let key = || ordered(type_of(r.u32(4).unwrap_or(0), key_len, &lens), user.u32(0));
    let key = key_of.as_ref().map_or_else(key, |e| e.ty.clone());
    let data_ranges = user.u32(6).unwrap_or(0) != 0;
    let is_map = flags & (MAP | OBJECTS) != 0;
    let data = (flags & MAP != 0).then(|| {
        let len = r.u32(7).unwrap_or(0) as usize / if data_ranges { 2 } else { 1 };
        ordered(type_of(r.u32(6).unwrap_or(0), len, &[]), user.u32(1))
    });
    let data_of = data_of.filter(|e| data.as_ref().is_some_and(|d| fits(e, d.len()) || d.len() == 0));
    let data = data_of.as_ref().map(|e| e.ty.clone()).or(data);
    let with = match (r.nest(17), r.nest(18)) {
        (Some(one), _) => vec![Kx::read(one)],
        (_, Some(many)) => kx::list(many),
        _ => Vec::new(),
    };
    let set = Set {
        name: r.text(2).unwrap_or_default(),
        is_map,
        flags,
        key,
        key_of,
        data,
        data_of,
        data_ranges,
        object: r.u32(15).unwrap_or(0),
        timeout: r.u64(11).filter(|t| *t != 0),
        gc: r.u32(12).filter(|t| *t != 0).map(u64::from),
        size: desc.and_then(|d| d.u32(1)),
        policy: r.u32(8),
        merge: user.u32(2).unwrap_or(0) != 0,
        comment: user.find(7).map(text),
        with: crate::raise::uncounts(&with),
        handle: r.u64(16).unwrap_or(0),
        ..Set::default()
    };
    (family, r.text(1).unwrap_or_default(), set)
}

/// A plain number in the order that the program that made the set has left with it.
fn ordered(ty: Ty, order: Option<u32>) -> Ty {
    match &ty.0[..] {
        [one] if one.ty.is_integer() && order == Some(1) => Ty::one(&crate::types::HOST_INTEGER, one.bits),
        _ => ty,
    }
}

/// The family, the table, and the set of a message of elements, and the elements.
pub fn elements(body: &[u8]) -> (u8, String, String, Vec<Item>) {
    let (family, r) = open(body);
    let items = r.nest(3).into_iter().flatten().map(|(_, e)| item(Reader(e))).collect();
    (family, r.text(1).unwrap_or_default(), r.text(2).unwrap_or_default(), items)
}
fn item(r: Reader) -> Item {
    let value = |kind| r.nest(kind).and_then(|k| k.find(1)).map(<[u8]>::to_vec);
    let key = value(1);
    let flags = r.u32(3).unwrap_or(0) | if key.is_none() { CATCH_ALL } else { 0 };
    Item {
        key: key.unwrap_or_default(),
        end: value(10),
        flags,
        data: r.nest(2).and_then(kx::read_data),
        object: r.text(9),
        timeout: r.u64(4).filter(|t| *t != 0),
        expires: r.u64(5),
        exprs: match (r.nest(7), r.nest(11)) {
            (Some(one), _) => vec![Kx::read(one)],
            (_, Some(many)) => kx::list(many),
            _ => Vec::new(),
        },
        user: r.find(6).unwrap_or(&[]).to_vec(),
        at: Span::default(),
    }
}

pub fn object(body: &[u8]) -> (u8, String, Object) {
    let (family, r) = open(body);
    let kind = r.u32(3).unwrap_or(0);
    let data = r.nest(4).unwrap_or(Reader(&[]));
    let thing = match kind {
        COUNTER => Thing::Counter { packets: data.u64(2).unwrap_or(0), bytes: data.u64(1).unwrap_or(0) },
        QUOTA => Thing::Quota(kx::read_quota(data).unwrap_or_default()),
        LIMIT => Thing::Limit(kx::read_limit(data).unwrap_or_default()),
        HELPER => Thing::Helper {
            kind: data.text(1).unwrap_or_default(),
            family: data.u16(2).unwrap_or(0),
            protocol: data.u8(3).unwrap_or(0),
        },
        CT_TIMEOUT => Thing::Timeout {
            family: data.u16(1).unwrap_or(0),
            protocol: data.u8(2).unwrap_or(0),
            policy: data
                .nest(3)
                .into_iter()
                .flatten()
                .filter_map(|(at, v)| Some((at.checked_sub(1)?, crate::wire::be32(v)?)))
                .collect(),
        },
        SECMARK => Thing::Secmark(data.text(1).unwrap_or_default()),
        EXPECTATION => Thing::Expectation {
            family: data.u16(1).unwrap_or(0),
            protocol: data.u8(2).unwrap_or(0),
            port: data.u16(3).unwrap_or(0),
            timeout: data.find(4).and_then(|v| v.try_into().ok()).map_or(0, u32::from_ne_bytes),
            size: data.u8(5).unwrap_or(0),
        },
        SYNPROXY => {
            let (mss, wscale, flags) = kx::read_synproxy(data);
            Thing::Synproxy { mss, wscale, flags }
        }
        other => Thing::Unknown(other),
    };
    let object = Object {
        name: r.text(2).unwrap_or_default(),
        at: Span::default(),
        thing,
        comment: comment(r.find(8), 0),
        handle: r.u64(6).unwrap_or(0),
    };
    (family, r.text(1).unwrap_or_default(), object)
}

pub fn flowtable(body: &[u8]) -> (u8, String, Flowtable) {
    let (family, r) = open(body);
    let hook = r.nest(3).map(|h| Hook {
        hook: "ingress".into(),
        number: h.u32(1).unwrap_or(0),
        priority: h.u32(2).unwrap_or(0) as i32,
        devices: devices(h.nest(3)),
        ..Hook::default()
    });
    let table = Flowtable {
        name: r.text(2).unwrap_or_default(),
        hook,
        flags: r.u32(7).unwrap_or(0),
        handle: r.u64(5).unwrap_or(0),
        ..Flowtable::default()
    };
    (family, r.text(1).unwrap_or_default(), table)
}

/// The function of a hook, its module, and the chain that it runs.
pub struct Hooked {
    pub priority: i32,
    pub function: String,
    pub module: Option<String>,
    pub chain: Option<(u8, String, String)>,
}

/// What of the ruleset a run asks for.
#[derive(Clone, Debug, Default)]
pub struct Want {
    /// Only this family, or 0 for all.
    pub family: u8,
    pub rules: bool,
    pub elements: bool,
}

pub struct State {
    pub names: Names,
    pub tables: Vec<Table>,
    channel: Option<Link>,
    /// The kernel is only asked, and nothing may change.
    only_looks: bool,
    /// The numbers of the sets and the chains that a run has made.
    pub next: (u32, u32),
    /// The number that the kernel gives a ruleset, which changes with it.
    pub generation: u32,
    /// How many rules were shown that no text can say again.
    pub lost: Cell<usize>,
}

impl State {
    pub fn new() -> Self {
        Self { names: Names::default(), tables: Vec::new(), channel: None, only_looks: false, next: (0, 0), generation: 0, lost: Cell::new(0) }
    }
    pub fn printer(&self, how: Shown) -> Printer<'_> {
        Printer { names: &self.names, how, lost: &self.lost }
    }
    /// Whether nothing may be changed from now on.
    pub fn only_look(&mut self, only: bool) {
        self.only_looks = only;
        if let Some(channel) = &mut self.channel {
            channel.only_looks = only;
        }
    }

    pub fn channel(&mut self) -> Result<&mut Link> {
        if self.channel.is_none() {
            let mut channel = Link::open(Netlink::Netfilter)?;
            channel.only_looks = self.only_looks;
            channel.reserve(1 << 22);
            self.channel = Some(channel);
        }
        self.channel.as_mut().ok_or_else(|| ErrorKind::NotConnected.into())
    }
    fn dump(&mut self, kind: u16, family: u8, body: &[u8]) -> Result<Vec<Vec<u8>>> {
        all(self.channel()?, TABLES | kind, DUMP, family, body)
    }
    /// Things that a kernel may not have at all.
    fn dump_some(&mut self, kind: u16, family: u8) -> Result<Vec<Vec<u8>>> {
        const EINVAL: i32 = 22;
        const EOPNOTSUPP: i32 = 95;
        match self.dump(kind, family, &[]) {
            Err(e) if matches!(e.raw_os_error(), Some(EINVAL | EOPNOTSUPP)) => Ok(Vec::new()),
            other => other,
        }
    }

    pub fn table(&self, family: u8, name: &str) -> Option<&Table> {
        self.tables.iter().find(|t| t.family == family && t.name == name)
    }
    pub fn table_mut(&mut self, family: u8, name: &str) -> Option<&mut Table> {
        self.tables.iter_mut().find(|t| t.family == family && t.name == name)
    }

    /// Read the ruleset, and again where it changed meanwhile. A mixture of two rulesets is never
    /// given out.
    pub fn read(&mut self, want: &Want) -> Result<()> {
        for _ in 0..100 {
            let before = self.read_generation()?;
            self.read_once(want)?;
            if self.read_generation()? == before {
                return Ok(());
            }
        }
        self.tables.clear();
        Err(Error::other("the rules changed each time while they were read"))
    }
    fn read_generation(&mut self) -> Result<u32> {
        let found = all(self.channel()?, TABLES | GET_GENERATION, ONE, 0, &[])?;
        self.generation = found.first().and_then(|b| open(b).1.u32(1)).unwrap_or(0);
        Ok(self.generation)
    }
    fn read_once(&mut self, want: &Want) -> Result<()> {
        let family = want.family;
        self.tables = self.dump(GET_TABLE, family, &[])?.iter().map(|b| table(b)).collect();
        if self.tables.is_empty() {
            return Ok(());
        }
        for body in self.dump(GET_CHAIN, family, &[])? {
            let (family, name, chain) = chain(&body);
            if let Some(t) = self.table_mut(family, &name) {
                t.chains.push(chain);
            }
        }
        for body in self.dump(GET_SET, family, &[])? {
            let (family, name, set) = set(&body);
            if let Some(t) = self.table_mut(family, &name) {
                t.sets.push(set);
            }
        }
        for body in self.dump_some(GET_OBJECT, family)? {
            let (family, name, object) = object(&body);
            if let Some(t) = self.table_mut(family, &name) {
                t.objects.push(object);
            }
        }
        for body in self.dump_some(GET_FLOWTABLE, family)? {
            let (family, name, flowtable) = flowtable(&body);
            if let Some(t) = self.table_mut(family, &name) {
                t.flowtables.push(flowtable);
            }
        }
        if want.elements {
            for at in 0..self.tables.len() {
                for n in 0..self.tables[at].sets.len() {
                    self.read_elements(at, n, GET_ELEMENTS)?;
                }
            }
        }
        if want.rules {
            for body in self.dump(GET_RULE, family, &[])? {
                self.put_rule(&body);
            }
        }
        Ok(())
    }
    pub fn put_rule(&mut self, body: &[u8]) {
        let (family, table, name, raw) = rule(body);
        let chain = self.table_mut(family, &table).and_then(|t| t.chains.iter_mut().find(|c| c.name == name));
        if let Some(chain) = chain {
            chain.raw.push(raw);
        }
    }
    /// Read the elements of a set again, by its place. The request may also reset them.
    pub fn read_elements(&mut self, table: usize, set: usize, request: u16) -> Result<()> {
        const ENOENT: i32 = 2;
        let t = &self.tables[table];
        let (family, name) = (t.family, t.name.clone());
        let mut w = Writer::default();
        w.text(2, &t.sets[set].name);
        w.text(1, &name);
        let found = match self.dump(request, family, &w.0) {
            // The set went away since the list of sets was read.
            Err(e) if e.raw_os_error() == Some(ENOENT) => Vec::new(),
            other => other?,
        };
        self.tables[table].sets[set].items = found.iter().flat_map(|b| elements(b).3).collect();
        Ok(())
    }

    /// One element of a set as the kernel has it, for each that is asked for.
    pub fn some_elements(&mut self, family: u8, table: &str, set: &str, items: &[Item], request: u16) -> Result<Vec<Item>> {
        let mut out = Vec::new();
        for some in items.chunks(256) {
            let mut w = Writer::default();
            w.text(2, set);
            w.text(1, table);
            w.nest(3, |w| some.iter().for_each(|i| i.write(w)));
            let found = all(self.channel()?, TABLES | request, ONE, family, &w.0)?;
            out.extend(found.iter().flat_map(|b| elements(b).3));
        }
        Ok(out)
    }
    /// Forget the rules of every chain that has a name.
    pub fn clear_rules(&mut self) {
        let chains = self.tables.iter_mut().flat_map(|t| &mut t.chains);
        chains.filter(|c| c.flags & 4 == 0).for_each(|c| c.raw.clear());
    }
    /// The rules of a table, a chain, or one rule, whose counters begin again.
    pub fn reset_rules(&mut self, family: u8, table: &str, chain: &str, handle: Option<u64>) -> Result<()> {
        let mut w = Writer::default();
        if !table.is_empty() {
            w.text(1, table);
        }
        if !chain.is_empty() {
            w.text(2, chain);
        }
        if let Some(handle) = handle {
            w.u64(3, handle);
        }
        let flags = if handle.is_some() { ONE } else { DUMP };
        let found = all(self.channel()?, TABLES | RESET_RULE, flags, family, &w.0)?;
        self.clear_rules();
        for body in &found {
            let (family, table, chain, raw) = rule(body);
            let chain = self.table_mut(family, &table).and_then(|t| t.chains.iter_mut().find(|c| c.name == chain));
            if let Some(chain) = chain.filter(|c| c.flags & 4 == 0) {
                chain.raw.push(raw);
            }
        }
        Ok(())
    }
    /// The counters or quotas of a table, or one of them, which begin again.
    pub fn reset_objects(&mut self, family: u8, table: &str, name: &str, kind: u32) -> Result<()> {
        let mut w = Writer::default();
        if !table.is_empty() {
            w.text(1, table);
        }
        if !name.is_empty() {
            w.text(2, name);
        }
        w.u32(3, kind);
        let flags = if name.is_empty() { DUMP } else { ONE };
        for body in all(self.channel()?, TABLES | RESET_OBJECT, flags, family, &w.0)? {
            let (family, table, object) = object(&body);
            let Some(t) = self.table_mut(family, &table) else { continue };
            if let Some(known) = t.objects.iter_mut().find(|o| o.name == object.name && o.thing.kind() == kind) {
                *known = object;
            }
        }
        Ok(())
    }
    /// What runs at a hook.
    pub fn hooks(&mut self, family: u8, number: u32, device: Option<&str>) -> Result<Vec<Hooked>> {
        let mut w = Writer::default();
        if let Some(device) = device {
            w.text(3, device);
        }
        w.u32(1, number);
        let found = all(self.channel()?, HOOKS, DUMP, family, &w.0)?;
        Ok(found
            .iter()
            .map(|body| {
                let r = open(body).1;
                let chain = r.nest(6).and_then(|info| {
                    let c = info.nest(1)?;
                    Some((c.u8(2)?, c.text(1)?, c.text(3)?))
                });
                Hooked {
                    priority: r.u32(2).unwrap_or(0) as i32,
                    function: r.text(4).unwrap_or_default(),
                    module: r.text(5),
                    chain,
                }
            })
            .collect())
    }

    /// The name closest to one that is not there. Only one close enough to be a slip of the hand
    /// is offered.
    fn closest<'a, T>(name: &str, all: impl Iterator<Item = (&'a str, T)>) -> Option<T> {
        let mut best: Option<(usize, T)> = None;
        for (other, what) in all {
            let far = distance(name, other);
            let most = name.len().max(other.len()) / 2;
            let is_letter = name.len() == 1 && other.len() == 1;
            if !is_letter && far <= most.max(2) && best.as_ref().is_none_or(|b| far < b.0) {
                best = Some((far, what));
            }
        }
        best.map(|b| b.1)
    }
    pub fn like_table(&self, name: &str, family: u8) -> Option<String> {
        let all = self.tables.iter().filter(|t| t.name != name || t.family != family).map(|t| (&t.name[..], (&t.name, t.family)));
        let (name, family) = Self::closest(name, all)?;
        Some(format!("did you mean table '{name}' in family {}?", family_word(family)))
    }
    pub fn like_chain(&self, name: &str) -> Option<String> {
        let all = self.tables.iter().flat_map(|t| t.chains.iter().map(move |c| (&c.name[..], (&c.name, t))));
        let (name, t) = Self::closest(name, all)?;
        Some(format!("did you mean chain '{name}' in table {} '{}'?", family_word(t.family), t.name))
    }
    /// What a rule may have meant where it asks for something that is not there: another chain.
    pub fn other_chain(&self, name: &str) -> Option<String> {
        let all = self.tables.iter().flat_map(|t| t.chains.iter().filter(|c| c.flags & 4 == 0 && c.handle != 0).map(move |c| (c, t)));
        let all = all.filter(|(c, _)| c.name != name && (c.name.len() > 1 || name.len() > 1));
        let (chain, t) = all.min_by_key(|(c, _)| distance(name, &c.name))?;
        Some(format!("did you mean chain '{}' in table {} '{}'?", chain.name, family_word(t.family), t.name))
    }
    pub fn like_set(&self, name: &str) -> Option<String> {
        let named = |s: &&Set| s.flags & ANONYMOUS == 0;
        let all = self.tables.iter().flat_map(|t| t.sets.iter().filter(named).map(move |s| (&s.name[..], (s, t))));
        let (set, t) = Self::closest(name, all)?;
        let word = if set.is_map { "map" } else { "set" };
        Some(format!("did you mean {word} '{}' in table {} '{}'?", set.name, family_word(t.family), t.name))
    }
    pub fn like_object(&self, name: &str) -> Option<String> {
        let all = self.tables.iter().flat_map(|t| t.objects.iter().map(move |o| (&o.name[..], (&o.name, t))));
        let (name, t) = Self::closest(name, all)?;
        Some(format!("did you mean obj '{name}' in table {} '{}'?", family_word(t.family), t.name))
    }
    pub fn like_flowtable(&self, name: &str) -> Option<String> {
        let all = self.tables.iter().flat_map(|t| t.flowtables.iter().map(move |f| (&f.name[..], (&f.name, t))));
        let (name, t) = Self::closest(name, all)?;
        Some(format!("did you mean flowtable '{name}' in table {} '{}'?", family_word(t.family), t.name))
    }
}

pub const NOT_THERE: &str = "No such file or directory";

/// The words for a thing that is not there, with the one that may have been meant.
pub fn missing(like: Option<String>) -> String {
    match like {
        Some(like) => format!("{NOT_THERE}; {like}"),
        None => NOT_THERE.into(),
    }
}

impl World for State {
    fn names(&self) -> &Names {
        &self.names
    }
    fn set(&self, family: u8, table: &str, name: &str) -> Option<Set> {
        let set = self.table(family, table)?.sets.iter().find(|s| s.name == name)?;
        // What a rule asks for is its kind, and never its elements.
        Some(set.head())
    }
    fn no_set(&self, _: u8, _: &str, name: &str) -> String {
        missing(self.like_set(name))
    }
}
