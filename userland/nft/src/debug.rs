//! `--debug=netlink`: the sets, the elements, and the rules that go to the kernel, step by step.
use crate::ast::{Raw, Table, Thing};
use crate::elems::Item;
use crate::kernel::{elements, object, open, rule, DELETE_ELEMENTS, DESTROY_ELEMENTS, NEW_CHAIN, NEW_ELEMENTS, NEW_OBJECT, NEW_RULE, NEW_SET, TABLES};
use crate::kx::{self, Data, Goal};
use crate::parse::timeout_states;
use crate::proto::family_word;
use crate::wire::Messages;
use std::fmt::Write as _;

/// Bytes as the words of a register, as this machine reads them.
fn words(bytes: &[u8]) -> String {
    let word = |c: &[u8]| {
        let mut four = [0; 4];
        four[..c.len()].copy_from_slice(c);
        format!("{:08x} ", u32::from_le_bytes(four))
    };
    bytes.chunks(4).map(word).collect()
}

fn element(out: &mut String, item: &Item) {
    let end = item.end.as_ref().map(|e| format!(" - {}", words(e))).unwrap_or_default();
    let data = match &item.data {
        Some(Data::Value(v)) => words(v),
        Some(Data::Verdict(v)) => {
            let goal = if let Goal::Name(name) = &v.1 { format!(" -> {name}") } else { String::new() };
            format!("{}{goal} ", kx::verdict_word(v.0))
        }
        None => String::new(),
    };
    let _ = write!(out, "\telement {}{end} : {data}{} [end]{}", words(&item.key), item.flags, user(&item.user));
}
fn steps(out: &mut String, raw: &Raw) {
    for step in &raw.steps {
        let _ = writeln!(out, "  [ {}]", kx::describe(step));
    }
}
fn user(bytes: &[u8]) -> String {
    let shown = |b: &u8| if (0x20..0x7f).contains(b) { char::from(*b).to_string() } else { format!("\\x{b:02x}") };
    if bytes.is_empty() {
        return String::new();
    }
    format!("  userdata = {{ {} }}", bytes.iter().map(shown).collect::<String>())
}

fn line(out: &mut String, bytes: &[u8]) {
    if !bytes.is_empty() {
        let _ = writeln!(out, "{}", user(bytes));
    }
}

fn thing(thing: &Thing) -> String {
    let family = |family: u16| if family == 0 { String::new() } else { format!("family {family} ") };
    match thing {
        Thing::Counter { packets, bytes } => format!("counter pkts {packets} bytes {bytes} "),
        Thing::Quota(q) => format!("quota bytes {} flags {} ", q.bytes, u32::from(q.over)),
        Thing::Limit(l) => {
            let (kind, over) = (u32::from(l.bytes), u32::from(l.over));
            format!("limit rate {} unit {} burst {} type {kind} flags {over} ", l.rate, l.unit, l.burst)
        }
        Thing::Helper { kind, family: of, protocol } => {
            format!("ct_helper name {kind} {}protocol {protocol} ", family(*of))
        }
        Thing::Timeout { family: of, protocol, policy } => {
            let states = timeout_states(*protocol);
            let state = |(at, n): &(u16, u32)| {
                let (word, _) = states.get(usize::from(*at)).filter(|s| s.1 != *n)?;
                Some(format!("{} = {n},", word.to_ascii_uppercase()))
            };
            let policy: String = policy.iter().filter_map(state).collect();
            format!("ct_timeout {}protocol {protocol} policy = {{{policy}}}", family(*of))
        }
        Thing::Secmark(text) => format!("secmark context {text} "),
        Thing::Expectation { family: of, protocol, port, timeout, size } => {
            format!("ct_expect {}protocol {protocol} dport {port} timeout {timeout} size {size} ", family(*of))
        }
        Thing::Synproxy { mss, wscale, .. } => format!("synproxy mss {mss} wscale {wscale} "),
        Thing::Unknown(kind) => format!("type {kind} "),
    }
}

/// What was read from the kernel: the elements of the sets, and then the rules.
pub fn held(tables: &[Table]) -> String {
    let mut out = String::new();
    for table in tables {
        let family = family_word(table.family);
        for set in &table.sets {
            let _ = writeln!(out, "{family} {} @{}", table.name, set.name);
            for item in &set.items {
                element(&mut out, item);
                out.push('\n');
            }
        }
    }
    for table in tables {
        for chain in &table.chains {
            let mut before = String::new();
            for raw in &chain.raw {
                let _ = writeln!(out, "{} {} {} {}{before}", family_word(table.family), table.name, chain.name, raw.handle);
                before = format!(" {}", raw.handle);
                steps(&mut out, raw);
                line(&mut out, &raw.user);
            }
        }
    }
    out
}

pub fn text(batch: &[u8]) -> String {
    let mut out = String::new();
    for message in Messages(batch) {
        let (family, r) = open(message.body);
        let table = r.text(1).unwrap_or_default();
        if message.kind == TABLES | NEW_SET {
            let size = r.nest(9).and_then(|d| d.u32(1)).map(|n| format!(" size {n}")).unwrap_or_default();
            let timeout = r.u64(11).map(|ms| format!(" timeout {ms}ms")).unwrap_or_default();
            let gc = r.u32(12).map(|ms| format!(" gc_interval {ms}ms")).unwrap_or_default();
            let name = r.text(2).unwrap_or_default();
            let _ = writeln!(out, "{name} {table} {:x}{timeout}{gc}{size}", r.u32(3).unwrap_or(0));
        } else if message.kind == TABLES | NEW_CHAIN {
            let name = r.text(3).unwrap_or_else(|| "(null)".into());
            let _ = writeln!(out, "{} {table} {name} use 0", family_word(family));
        } else if message.kind == TABLES | NEW_OBJECT {
            let _ = writeln!(out, "table (null) name (null) use 0 [ {}]", thing(&object(message.body).2.thing));
        } else if [NEW_ELEMENTS, DELETE_ELEMENTS, DESTROY_ELEMENTS].contains(&(message.kind & 0xff)) {
            let (_, table, set, items) = elements(message.body);
            let _ = writeln!(out, "{set} {table} 0");
            for item in items {
                element(&mut out, &item);
            }
            if !out.ends_with('\n') {
                out.push('\n');
            }
        } else if message.kind == TABLES | NEW_RULE {
            let (_, table, chain, raw) = rule(message.body);
            let place = r.u64(6).or(r.u64(3)).map(|n| format!(" {n}")).unwrap_or_default();
            let chain = if chain.is_empty() { chain } else { format!(" {chain}") };
            let _ = writeln!(out, "{} {table}{chain}{place}", family_word(family));
            steps(&mut out, &raw);
            line(&mut out, &raw.user);
        }
    }
    out
}
