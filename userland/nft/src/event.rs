//! What the kernel tells of changes and of packets, a line for each: for `monitor`, and for what a
//! command itself made with `--echo`.
use crate::ast::*;
use crate::elems::Item;
use crate::json::{self, Shaper, Val};
use crate::kernel::{self, *};
use crate::kx;
use crate::lex::named;
use crate::print::Printer;
use crate::proto::{self, family_word, Header};
use crate::proof;
use crate::raise::{self, Form};
use crate::types::{self, show, Shown};
use crate::wire::Message;
use std::fmt::Write as _;

/// The multicast groups of nfnetlink(7) that tell of changes, and of packets that are traced.
pub const CHANGES: u32 = 7;
pub const PACKETS: u32 = 9;

/// The message gives the end of its chain to the rule: NLM_F_APPEND.
const APPEND: u16 = 0x800;
/// It may not be there yet: NLM_F_EXCL.
const EXCLUSIVE: u16 = 0x200;

#[derive(Clone, Copy, PartialEq)]
enum Did {
    Add,
    Create,
    Insert,
    Delete,
}

impl Did {
    fn word(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Create => "create",
            Self::Insert => "insert",
            Self::Delete => "delete",
        }
    }
}

/// Elements that wait for the rest of their intervals.
struct Held {
    did: Did,
    family: u8,
    table: String,
    set: String,
    items: Vec<Item>,
}

pub struct Teller<'a> {
    pub state: &'a mut State,
    pub how: Shown,
    /// Only what was made, as `--echo` shows it.
    pub echo: bool,
    /// `new` or `destroy`, and the kind of things, where only some are asked for.
    pub event: Option<String>,
    pub what: Option<String>,
    is_json: bool,
    held: Option<Held>,
    /// Sets without a name whose rule may still have to be told.
    gone: Vec<(u8, String, String)>,
    text: String,
    pub values: Vec<Val>,
}

impl<'a> Teller<'a> {
    pub fn new(state: &'a mut State, how: Shown, echo: bool, is_json: bool) -> Self {
        Self {
            state,
            how,
            echo,
            event: None,
            what: None,
            is_json,
            held: None,
            gone: Vec::new(),
            text: String::new(),
            values: Vec::new(),
        }
    }
    /// The lines since the last call.
    pub fn take_text(&mut self) -> String {
        let values = if self.echo { Vec::new() } else { std::mem::take(&mut self.values) };
        values.iter().for_each(|v| self.text += &v.line());
        std::mem::take(&mut self.text)
    }
    /// The values of everything that was made, on one line.
    pub fn echoed(&mut self) -> String {
        if self.values.is_empty() {
            return std::mem::take(&mut self.text);
        }
        json::one("nftables", Val::List(std::mem::take(&mut self.values))).line()
    }

    fn shows(&self, did: Did, kind: &str) -> bool {
        let is_new = did != Did::Delete;
        if self.echo {
            return is_new;
        }
        let event = match self.event.as_deref() {
            Some("new") => is_new,
            Some(_) => !is_new,
            None => true,
        };
        event
            && match self.what.as_deref() {
                None => true,
                Some("ruleset") => kind != "flowtables",
                Some(what) => what == kind,
            }
    }

    /// Tell of one thing, in the form that was asked for.
    fn tell(&mut self, did: Did, kind: &str, table: &Table, line: impl Fn(&Printer) -> String, value: impl Fn(&Shaper) -> Val) {
        if !self.shows(did, kind) {
            return;
        }
        let p = self.state.printer(self.how);
        if self.is_json {
            let word = if did == Did::Create { "add" } else { did.word() };
            let value = value(&Shaper { p: &p, family: table.family });
            self.values.push(json::one(word, value));
        } else {
            let line = line(&p);
            let _ = writeln!(self.text, "{} {line}", did.word());
        }
    }

    pub fn take(&mut self, m: &Message) {
        let is_elements = matches!(m.kind & 0xff, NEW_ELEMENTS | DELETE_ELEMENTS | DESTROY_ELEMENTS);
        if !is_elements {
            self.flush();
        }
        let made = if m.flags & EXCLUSIVE != 0 { Did::Create } else { Did::Add };
        match m.kind & 0xff {
            NEW_TABLE => {
                let table = kernel::table(m.body);
                self.tell(made, "tables", &table, |p| table_line(p, &table), |s| s.table(&table));
                match self.state.table_mut(table.family, &table.name) {
                    Some(known) => {
                        known.flags = table.flags;
                        known.handle = table.handle;
                    }
                    None => self.state.tables.push(table),
                }
            }
            DELETE_TABLE | DESTROY_TABLE => {
                let table = kernel::table(m.body);
                // Older kernels don't tell it.
                let how = Shown { handles: self.how.handles && table.handle != 0, ..self.how };
                let line = |p: &Printer| table_line(&Printer { how, ..*p }, &table);
                self.tell(Did::Delete, "tables", &table, line, |s| s.table(&table));
                self.state.tables.retain(|t| t.family != table.family || t.name != table.name);
            }
            kind @ (NEW_CHAIN | DELETE_CHAIN | DESTROY_CHAIN) => {
                let (family, name, chain) = kernel::chain(m.body);
                let t = self.table(family, &name);
                if kind == NEW_CHAIN {
                    self.tell(made, "chains", &t, |p| chain_line(p, &t, &chain), |s| s.chain(&t, &chain));
                } else {
                    let line = |_: &Printer| format!("chain {} {}", of(&t), named(&chain.name));
                    self.tell(Did::Delete, "chains", &t, line, |s| s.chain(&t, &chain));
                }
                if let Some(known) = self.state.table_mut(family, &name) {
                    let at = known.chains.iter().position(|c| c.handle == chain.handle);
                    match (kind == NEW_CHAIN, at) {
                        (true, Some(at)) => {
                            let raw = std::mem::take(&mut known.chains[at].raw);
                            known.chains[at] = Chain { raw, ..chain };
                        }
                        (true, None) => known.chains.push(chain),
                        (false, Some(at)) => drop(known.chains.remove(at)),
                        (false, None) => {}
                    }
                }
            }
            kind @ (NEW_RULE | DELETE_RULE | DESTROY_RULE) => {
                let (family, name, chain, raw) = kernel::rule(m.body);
                let t = self.table(family, &name);
                if kind == NEW_RULE {
                    let did = if m.flags & APPEND == 0 { Did::Insert } else { made };
                    // The rule that it stands behind, or in front of.
                    let next = m.body.get(4..).and_then(|b| crate::wire::Reader(b).u64(6));
                    let line = |p: &Printer| rule_line(p, &t, &chain, &raw, next);
                    self.tell(did, "rules", &t, line, |s| proof::json(s.p, &t, &chain, &raw));
                } else {
                    let line = |_: &Printer| format!("rule {} {} handle {}", of(&t), named(&chain), raw.handle);
                    self.tell(Did::Delete, "rules", &t, line, |s| proof::json(s.p, &t, &chain, &raw));
                }
                let known = self.state.table_mut(family, &name).and_then(|t| t.chains.iter_mut().find(|c| c.name == chain));
                if let Some(known) = known {
                    known.raw.retain(|r| r.handle != raw.handle);
                    if kind == NEW_RULE {
                        known.raw.push(raw);
                    }
                }
            }
            kind @ (NEW_SET | DELETE_SET | DESTROY_SET) => {
                let (family, name, set) = kernel::set(m.body);
                let t = self.table(family, &name);
                let is_named = set.flags & ANONYMOUS == 0;
                if is_named && kind == NEW_SET {
                    self.tell(made, "sets", &t, |p| set_line(p, &t, &set), |s| s.set(&t, &set, None));
                } else if is_named {
                    let line = |_: &Printer| format!("set {} {}", of(&t), named(&set.name));
                    self.tell(Did::Delete, "sets", &t, line, |s| s.set(&t, &set, None));
                }
                if kind != NEW_SET && !is_named {
                    self.gone.push((family, name, set.name));
                } else if let Some(known) = self.state.table_mut(family, &name) {
                    known.sets.retain(|s| s.name != set.name);
                    if kind == NEW_SET {
                        known.sets.push(set);
                    }
                }
            }
            kind @ (NEW_ELEMENTS | DELETE_ELEMENTS | DESTROY_ELEMENTS) => {
                let (family, table, set, items) = kernel::elements(m.body);
                self.elements(if kind == NEW_ELEMENTS { Did::Add } else { Did::Delete }, family, table, set, items);
            }
            kind @ (NEW_OBJECT | DELETE_OBJECT | DESTROY_OBJECT) => {
                let (family, name, object) = kernel::object(m.body);
                let t = self.table(family, &name);
                if kind == NEW_OBJECT {
                    self.tell(made, "objects", &t, |p| object_line(p, &t, &object), |s| s.object(&t, &object));
                } else {
                    let word = object_word(object.thing.kind());
                    let line = |_: &Printer| format!("{word} {} {}", of(&t), named(&object.name));
                    self.tell(Did::Delete, "objects", &t, line, |s| s.object(&t, &object));
                }
            }
            kind @ (NEW_FLOWTABLE | DELETE_FLOWTABLE | DESTROY_FLOWTABLE) => {
                let (family, name, flowtable) = kernel::flowtable(m.body);
                let t = self.table(family, &name);
                if kind == NEW_FLOWTABLE {
                    let line = |p: &Printer| flowtable_line(p, &t, &flowtable);
                    self.tell(made, "flowtables", &t, line, |s| s.flowtable(&t, &flowtable));
                } else {
                    let line = |_: &Printer| format!("flowtable {} {}", of(&t), named(&flowtable.name));
                    self.tell(Did::Delete, "flowtables", &t, line, |s| s.flowtable(&t, &flowtable));
                }
            }
            NEW_GENERATION => {
                self.forget();
                let is_shown = !self.echo || !self.text.is_empty();
                if is_shown && self.what.is_none() && self.event.is_none() && !self.is_json {
                    let r = kernel::open(m.body).1;
                    let (number, process) = (r.u32(1).unwrap_or(0), r.u32(2).unwrap_or(0));
                    let name = r.text(3).unwrap_or_default();
                    let _ = writeln!(self.text, "# new generation {number} by process {process} ({name})");
                }
            }
            TRACE => {
                if matches!(self.what.as_deref(), None | Some("trace")) && !self.echo {
                    let line = trace(self.state, self.how, m.body);
                    self.text += &line;
                }
            }
            _ => {}
        }
    }

    /// What a table is known as, or its name alone.
    fn table(&self, family: u8, name: &str) -> Table {
        // The elements of sets with names are never needed here.
        match self.state.table(family, name) {
            Some(t) => Table {
                sets: t.sets.iter().filter(|s| s.flags & ANONYMOUS != 0).cloned().chain(
                    t.sets.iter().filter(|s| s.flags & ANONYMOUS == 0).map(Set::head)).collect(),
                family,
                name: name.into(),
                ..Table::default()
            },
            None => Table { family, name: name.into(), ..Table::default() },
        }
    }

    fn elements(&mut self, did: Did, family: u8, table: String, set: String, items: Vec<Item>) {
        let Some(known) = self.state.table_mut(family, &table).and_then(|t| t.sets.iter_mut().find(|s| s.name == set)) else {
            return;
        };
        if known.flags & ANONYMOUS != 0 {
            if did != Did::Delete {
                known.items.extend(items);
            }
            return;
        }
        if known.flags & INTERVAL == 0 || known.key.0.len() > 1 {
            self.flush();
            for item in items {
                self.tell_elements(did, family, &table, &set, vec![item]);
            }
            return;
        }
        if !self.held.as_ref().is_some_and(|h| h.did == did && h.family == family && h.table == table && h.set == set) {
            self.flush();
        }
        match &mut self.held {
            Some(held) => held.items.extend(items),
            None => self.held = Some(Held { did, family, table, set, items }),
        }
    }
    fn tell_elements(&mut self, did: Did, family: u8, table: &str, set: &str, items: Vec<Item>) {
        let t = self.table(family, table);
        let Some(head) = t.sets.iter().find(|s| s.name == set) else { return };
        let alone = Set { items, ..head.head() };
        for mut elem in raise::elements(&t, &alone, None, 0, Form::Full) {
            // Nothing has been counted by an element that is new.
            elem.counters.clear();
            let elem = std::slice::from_ref(&elem);
            let line = |p: &Printer| format!("element {} {} {{ {} }}", of(&t), named(set), p.elem(&elem[0], true));
            let value = |s: &Shaper| {
                json::one(
                    "element",
                    Val::Object(vec![
                        ("family", Val::Text(family_word(family).into())),
                        ("table", Val::Text(table.into())),
                        ("name", Val::Text(set.into())),
                        ("elem", json::one("set", s.elems(elem))),
                    ]),
                )
            };
            self.tell(did, "elements", &t, line, value);
        }
    }
    /// Tell of the elements that wait.
    pub fn flush(&mut self) {
        if let Some(held) = self.held.take() {
            self.tell_elements(held.did, held.family, &held.table, &held.set, held.items);
        }
    }
    fn forget(&mut self) {
        for (family, table, set) in std::mem::take(&mut self.gone) {
            if let Some(known) = self.state.table_mut(family, &table) {
                known.sets.retain(|s| s.name != set);
            }
        }
    }
}

fn of(t: &Table) -> String {
    format!("{} {}", family_word(t.family), named(&t.name))
}
fn handle(p: &Printer, n: u64) -> String {
    if p.how.handles { format!(" # handle {n}") } else { String::new() }
}
fn table_line(p: &Printer, t: &Table) -> String {
    let flags = crate::print::table_flags(t.flags);
    let flags = if flags.is_empty() { String::new() } else { format!(" {{ flags {}; }}", flags.join(",")) };
    format!("table {}{flags}{}", of(t), handle(p, t.handle))
}
fn chain_line(p: &Printer, t: &Table, c: &Chain) -> String {
    let mut out = format!("chain {} {}", of(t), named(&c.name));
    if let Some(hook) = &c.hook {
        let devices = if hook.devices.is_empty() { String::new() } else { format!(" devices = {{ {} }}", crate::print::devices(&hook.devices)) };
        let priority = p.priority(t.family, &hook.hook, hook.priority);
        let policy = if c.policy == Some(0) { "drop" } else { "accept" };
        let _ = write!(out, " {{ type {} hook {}{devices} priority {priority}; policy {policy}; }}", hook.kind, hook.hook);
    }
    out + &handle(p, c.handle)
}
fn rule_line(p: &Printer, t: &Table, chain: &str, raw: &Raw, next: Option<u64>) -> String {
    let next = next.map(|n| format!("handle {n} ")).unwrap_or_default();
    format!("rule {} {} {next}{}{}", of(t), named(chain), proof::text(p, t, raw), handle(p, raw.handle))
}
fn set_line(p: &Printer, t: &Table, set: &Set) -> String {
    let word = if set.is_map { "map" } else { "set" };
    let lines = p.set_head(set);
    format!("{word} {} {} {{{} {}; }} ", of(t), named(&set.name), handle(p, set.handle), lines.join("; "))
}
fn object_line(p: &Printer, t: &Table, object: &Object) -> String {
    let plain = Printer { how: Shown { handles: false, ..p.how }, ..*p };
    let block = plain.object(object);
    let mut lines: Vec<String> = block.lines().map(|l| l.trim().to_string()).collect();
    lines.pop();
    if !lines.is_empty() {
        lines.remove(0);
    }
    let last = lines.len().saturating_sub(1);
    let mut text = String::new();
    for (at, line) in lines.iter().enumerate() {
        // Only what stands on a line of its own in every form ends with a semicolon.
        let is_open = match &object.thing {
            _ if line.starts_with("comment ") => true,
            Thing::Counter { .. } | Thing::Quota(_) | Thing::Limit(_) => true,
            Thing::Synproxy { .. } => at != last,
            _ => false,
        };
        let _ = write!(text, " {line}{}", if is_open { "" } else { ";" });
    }
    let word = object_word(object.thing.kind());
    format!("{word} {} {} {{{}{text} }} ", of(t), named(&object.name), handle(p, object.handle))
}
fn flowtable_line(p: &Printer, t: &Table, f: &Flowtable) -> String {
    let plain = Printer { how: Shown { handles: false, ..p.how }, ..*p };
    let block = plain.flowtable(t, f);
    let lines: Vec<&str> = block.lines().skip(1).map(str::trim).filter(|l| *l != "}").collect();
    format!("flowtable {} {} {{{} {}; }}", of(t), named(&f.name), handle(p, f.handle), lines.join("; "))
}

// Packets that rules trace.

/// The fields of a header that are told, in this order.
fn told(header: &Header) -> &'static [&'static str] {
    match header.name {
        "ip" => &["saddr", "daddr", "dscp", "ecn", "ttl", "id", "protocol", "length"],
        "ip6" => &["saddr", "daddr", "dscp", "ecn", "hoplimit", "flowlabel", "nexthdr", "length"],
        "ether" => &["saddr", "daddr"],
        "vlan" => &["pcp", "dei", "id"],
        "arp" => &["operation"],
        "tcp" => &["sport", "dport", "flags", "window"],
        "udp" => &["sport", "dport", "length", "checksum"],
        "udplite" => &["sport", "dport", "csumcov", "checksum"],
        "sctp" => &["sport", "dport", "vtag"],
        "dccp" => &["sport", "dport", "type"],
        "esp" | "ah" => &["spi", "sequence"],
        "comp" => &["cpi"],
        "gre" => &["flags"],
        "icmp" => &["type", "code", "id", "sequence"],
        "igmp" => &["type", "group"],
        _ => &[],
    }
}

fn header(name: &str) -> Option<&'static Header> {
    proto::HEADERS.iter().copied().find(|h| h.name == name)
}
/// Some bits of a header, where it is long enough.
fn bits(packet: &[u8], at: u32, bits: u32) -> Option<u128> {
    let (first, end) = (at / 8, (at + bits).div_ceil(8));
    let held = packet.get(first as usize..end as usize)?;
    if held.len() > 16 {
        return None;
    }
    let whole = held.iter().fold(0u128, |n, b| n << 8 | u128::from(*b));
    Some(whole >> (end * 8 - at - bits) & types::most(bits))
}

fn fields(p: &Printer, out: &mut String, header: &'static Header, names: &[&str], packet: &[u8]) {
    for name in names {
        let Some(at) = header.fields.iter().position(|f| f.name == *name) else { continue };
        let field = &header.fields[at];
        let Some(value) = bits(packet, field.at, field.bits) else { continue };
        let part = Part { ty: field.ty, bits: field.bits };
        let shown = if field.name == "flags" && header.name == "tcp" {
            // One flag has its name.
            let shown = p.number(value, part);
            if shown.contains('|') { format!("== 0x{value:x}") } else { format!("== {shown}") }
        } else {
            p.number(value, part)
        };
        let _ = write!(out, "{} {name} {shown} ", header.name);
    }
}

/// What the kernel gives of a packet: the device, and the headers as far as they are known.
fn packet(p: &Printer, family: u8, r: crate::wire::Reader) -> String {
    let mut out = String::new();
    for (word, attribute) in [("iif", 10), ("oif", 12)] {
        if let Some(index) = r.u32(attribute) {
            let name = show(&types::IFACE_INDEX, index.into(), 32, p.names, p.how);
            let _ = write!(out, "{word} {name} ");
        }
    }
    let (link, network, transport) = (r.find(7), r.find(8), r.find(9));
    let is_ethernet = r.u16(11).or(r.u16(13)) == Some(1);
    let mut kind = match (r.u32(15), family) {
        (Some(3), _) | (_, 3) => 0x0806,
        (Some(2), _) => 0x0800,
        (Some(10), _) => 0x86dd,
        _ => 0,
    };
    if let (Some(link), Some(ether), Some(vlan), true) = (link, header("ether"), header("vlan"), is_ethernet) {
        fields(p, &mut out, ether, told(ether), link);
        let mut held = bits(link, 96, 16).unwrap_or(0);
        if matches!(held, 0x8100 | 0x88a8) {
            if let Some(tag) = link.get(14..) {
                fields(p, &mut out, vlan, told(vlan), tag);
                held = bits(tag, 16, 16).unwrap_or(0);
            }
        }
        if kind == 0 {
            kind = held;
        }
    }
    let Some(network) = network else { return out };
    let (name, next) = match kind {
        0x0800 => ("ip", bits(network, 72, 8)),
        0x86dd => ("ip6", bits(network, 48, 8)),
        0x0806 => ("arp", None),
        _ => return out,
    };
    let Some(ip) = header(name) else { return out };
    // A table of one protocol has no need to name what follows it.
    let is_plain = |f: &&&str| !(matches!(family, 2 | 10) && matches!(**f, "protocol" | "nexthdr"));
    let names: Vec<&str> = told(ip).iter().filter(is_plain).copied().collect();
    fields(p, &mut out, ip, &names, network);
    // Only the first fragment has the header of what the packet carries.
    let is_later = name == "ip" && bits(network, 51, 13).unwrap_or(0) != 0;
    let (Some(transport), Some(next), false) = (transport, next, is_later) else { return out };
    if next == 58 {
        let Some(six) = header("icmpv6") else { return out };
        let more: &[&str] = match transport.first() {
            Some(128 | 129) => &["type", "code", "id", "sequence"],
            Some(135..=137) => &["type", "code", "taddr"],
            Some(2) => &["type", "code", "mtu"],
            _ => &["type", "code"],
        };
        fields(p, &mut out, six, more, transport);
    } else if let Some(h) = proto::HEADERS.iter().copied().find(|h| h.base == proto::TRANSPORT && u128::from(h.key) == next) {
        fields(p, &mut out, h, told(h), transport);
    }
    out
}

/// What one message says of a traced packet: the packet itself the first time, and then the rule
/// or the policy that decided.
fn trace(state: &State, how: Shown, body: &[u8]) -> String {
    let (family, r) = kernel::open(body);
    let p = state.printer(how);
    let (table, chain) = (r.text(1).unwrap_or_default(), r.text(2).unwrap_or_default());
    let start = format!("trace id {:08x} {} {} {}", r.u32(6).unwrap_or(0), family_word(family), named(&table), named(&chain));
    let mut out = String::new();
    if r.find(7).or(r.find(8)).is_some() {
        let _ = writeln!(out, "{start} packet: {}", packet(&p, family, r));
    }
    let verdict = r.nest(5).map(|v| {
        let code = v.u32(1).unwrap_or(0) as i32;
        match v.text(2) {
            Some(to) => format!("{} {}", kx::verdict_word(code), named(&to)),
            None => kx::verdict_word(code).into(),
        }
    });
    let verdict = verdict.unwrap_or_default();
    match r.u32(4) {
        Some(1) => {
            let policy = if r.u32(16) == Some(0) { "drop" } else { "accept" };
            let mark = r.u32(14).map_or(String::new(), |m| format!("meta mark 0x{m:08x} "));
            let _ = writeln!(out, "{start} policy {policy} {mark}");
        }
        Some(2) => {
            let _ = writeln!(out, "{start} (verdict {verdict})");
        }
        Some(3) => {
            let Some(handle) = r.u64(3) else { return out };
            let t = state.table(family, &table);
            let raw = t.and_then(|t| t.chains.iter().find(|c| c.name == chain)?.raw.iter().find(|r| r.handle == handle));
            let rule = match (t, raw) {
                (Some(t), Some(raw)) => proof::text(&p, t, raw),
                _ => format!("handle {handle}, which is not known"),
            };
            let _ = writeln!(out, "{start} rule {rule} (verdict {verdict})");
        }
        _ => {}
    }
    out
}
