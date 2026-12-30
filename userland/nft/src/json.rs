//! A ruleset as JSON, in the shapes that libnftables-json(5) has.
use crate::ast::*;
use crate::kx::{self, Limit, Quota};
use crate::parse::timeout_states;
use crate::print::{amount, layer, synproxy, table_flags, Printer};
use crate::proto::{self, family_word};
use crate::proof;
use crate::raise::{self, Form};
use crate::types::{self, plain, Look, Shown};

/// A value, whose members keep their order.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Null,
    Bool(bool),
    Number(u128),
    Text(String),
    List(Vec<Val>),
    Object(Vec<(&'static str, Val)>),
}

fn text(s: impl Into<String>) -> Val {
    Val::Text(s.into())
}
/// An object of one member.
pub fn one(name: &'static str, val: Val) -> Val {
    Val::Object(vec![(name, val)])
}
fn n(value: impl Into<u128>) -> Val {
    Val::Number(value.into())
}
fn signed(value: i32) -> Val {
    // The writer takes this form as it is.
    if value < 0 { Val::Object(vec![("-", n(value.unsigned_abs()))]) } else { n(value.unsigned_abs()) }
}
/// Nothing, one word, or a list of words.
fn words(list: &[&str]) -> Option<Val> {
    match list {
        [] => None,
        [word] => Some(text(*word)),
        many => Some(Val::List(many.iter().map(|w| text(*w)).collect())),
    }
}
fn or_null(members: Vec<(&'static str, Val)>) -> Val {
    if members.is_empty() { Val::Null } else { Val::Object(members) }
}

impl Val {
    pub fn write(&self, out: &mut Vec<u8>) {
        match self {
            Self::Null => out.extend(b"null"),
            Self::Bool(b) => out.extend(if *b { &b"true"[..] } else { b"false" }),
            Self::Number(n) => out.extend(n.to_string().bytes()),
            Self::Text(s) => bu_json::text::quote(s, out, bu_json::text::Escapes::None),
            Self::List(all) => {
                out.push(b'[');
                for (at, val) in all.iter().enumerate() {
                    if at > 0 {
                        out.extend(b", ");
                    }
                    val.write(out);
                }
                out.push(b']');
            }
            Self::Object(all) => {
                if let [("-", Self::Number(n))] = &all[..] {
                    out.extend(format!("-{n}").bytes());
                    return;
                }
                out.push(b'{');
                for (at, (name, val)) in all.iter().enumerate() {
                    if at > 0 {
                        out.extend(b", ");
                    }
                    out.extend(format!("\"{name}\": ").bytes());
                    val.write(out);
                }
                out.push(b'}');
            }
        }
    }
    pub fn line(&self) -> String {
        let mut out = Vec::new();
        self.write(&mut out);
        out.push(b'\n');
        String::from_utf8_lossy(&out).into_owned()
    }
}

/// The line of a listing: what made it, and the things.
pub fn listing(things: Vec<Val>) -> String {
    let about = Val::Object(vec![
        ("version", text("1.1.3")),
        ("release_name", text(concat!("Wonderland ", env!("CARGO_PKG_VERSION")))),
        ("json_schema_version", n(1u8)),
    ]);
    let all = std::iter::once(one("metainfo", about)).chain(things).collect();
    one("nftables", Val::List(all)).line()
}

/// A length of time: seconds, or text such as `1500ms` where they are not whole.
fn seconds(ms: u64) -> Val {
    if ms % 1000 == 0 { n(ms / 1000) } else { text(format!("{ms}ms")) }
}

pub struct Shaper<'a> {
    pub p: &'a Printer<'a>,
    /// The family of the table that a rule is in.
    pub family: u8,
}

impl Shaper<'_> {
    /// A value of a type: a number, or the word or the text that stands for it.
    fn number(&self, value: u128, part: Part) -> Val {
        let ty = part.ty;
        match ty.look {
            Look::Span => return seconds(value as u64),
            // An index that names nothing stays a word, as a name is.
            Look::Interface | Look::Realm => {
                return text(plain(ty, value, part.bits, self.p.names, self.p.how));
            }
            _ if ty.id == types::BOOLEAN.id => return Val::Bool(value != 0),
            _ => {}
        }
        let shown = plain(ty, value, part.bits, self.p.names, self.p.how);
        let is_number = shown.starts_with("0x") || (!shown.is_empty() && shown.bytes().all(|b| b.is_ascii_digit()));
        if is_number { n(value) } else { text(shown) }
    }
    /// A value that has several bits: each word, and a number for what no word has.
    fn bits(&self, value: u128, part: Part) -> Vec<Val> {
        let ty = part.ty;
        if !(ty.is_mask() && (!ty.words.is_empty() || ty.id == 30)) || value == 0 || self.p.how.numeric {
            return vec![self.number(value, part)];
        }
        let mut rest = value;
        let mut out = Vec::new();
        if ty.id == 30 {
            for bit in (0..128u32).filter(|bit| value >> bit & 1 != 0) {
                out.push(self.number(bit.into(), Part { bits: 128, ..part }));
            }
            return out;
        }
        let mut known: Vec<_> = ty.words.iter().collect();
        known.sort_by_key(|w| w.1);
        for (word, has) in known {
            let has = u128::from(*has);
            if has != 0 && rest & has == has {
                out.push(text(*word));
                rest &= !has;
            }
        }
        if rest != 0 {
            out.push(n(rest));
        }
        out
    }

    pub fn expr(&self, e: &Expr) -> Val {
        match &e.node {
            Node::Symbol(word) => text(word.clone()),
            Node::Number(value) => match e.ty.0.first() {
                Some(part) => {
                    let mut all = self.bits(*value, *part);
                    if all.len() == 1 { all.remove(0) } else { one("|", Val::List(all)) }
                }
                None => n(*value),
            },
            Node::Text(word, true) => text(format!("{word}*")),
            Node::Text(word, false) => text(match word.strip_suffix('*') {
                Some(start) => format!("{start}\\*"),
                None => word.clone(),
            }),
            Node::Any => text("*"),
            Node::Prefix(a, length) => {
                one("prefix", Val::Object(vec![("addr", self.expr(a)), ("len", n(*length))]))
            }
            Node::Range(a, b) => {
                let end = |e: &Expr| match e.number() {
                    Some(port) if e.part().ty.look == Look::Service => n(port),
                    _ => self.expr(e),
                };
                one("range", Val::List(vec![end(a), end(b)]))
            }
            Node::List(items) => one("|", self.all(items)),
            Node::Concat(parts) => one("concat", self.all(parts)),
            Node::Set(elems) => one("set", self.elems(elems)),
            Node::Named(name) => text(format!("@{name}")),
            Node::Map(key, to) => {
                let word = if to.ty.is_verdict() || e.ty.is_verdict() { "vmap" } else { "map" };
                one(word, Val::Object(vec![("key", self.expr(key)), ("data", self.expr(to))]))
            }
            Node::Binary(op, a, b) => one(op.sign(), Val::List(vec![self.expr(a), self.expr(b)])),
            Node::Payload(p) => one("payload", payload(p)),
            Node::Exthdr(x) => exthdr(x),
            Node::Meta(key) => one("meta", one("key", text(key.word))),
            Node::Ct(key, dir) => {
                let mut m = vec![("key", text(key.word))];
                if let Some(dir) = dir.filter(|_| !matches!(key.number, 7 | 10)) {
                    m.push(("dir", text(if dir == 0 { "original" } else { "reply" })));
                }
                one("ct", Val::Object(m))
            }
            Node::Fib { flags, result, check: _ } => {
                let result = kx::at(&["", "oif", "oifname", "type"], *result);
                let flags = kx::fib_flags(*flags).split(" . ").map(text).collect();
                one("fib", Val::Object(vec![("result", text(result)), ("flags", Val::List(flags))]))
            }
            Node::Rt(key) => match key.number {
                1 => one("rt", Val::Object(vec![("key", text("nexthop")), ("family", text("ip"))])),
                2 => one("rt", Val::Object(vec![("key", text("nexthop")), ("family", text("ip6"))])),
                _ => one("rt", one("key", text(key.word))),
            },
            Node::Socket(key, level) => {
                let mut m = vec![("key", text(key.word))];
                if key.number == 3 {
                    m.push(("level", n(*level)));
                }
                one("socket", Val::Object(m))
            }
            Node::Osf { ttl, version } => {
                let mut m = vec![("key", text(if *version { "version" } else { "name" }))];
                if let Some(word) = usize::from(*ttl).checked_sub(1).and_then(|t| ["loose", "skip"].get(t)) {
                    m.push(("ttl", text(*word)));
                }
                one("osf", Val::Object(m))
            }
            Node::Ipsec { out, spnum, key } => {
                let known = ["", "ip daddr", "ip6 daddr", "ip saddr", "ip6 saddr", "reqid", "spi"];
                let word = known.get(*key as usize).copied().unwrap_or("unknown");
                let mut m = match word.split_once(' ') {
                    Some((family, word)) => vec![("key", text(word)), ("family", text(family))],
                    None => vec![("key", text(word))],
                };
                m.push(("dir", text(if *out { "out" } else { "in" })));
                m.push(("spnum", n(*spnum)));
                one("ipsec", Val::Object(m))
            }
            Node::Numgen { random, modulus, offset } => {
                let mode = text(if *random { "random" } else { "inc" });
                one("numgen", Val::Object(vec![("mode", mode), ("mod", n(*modulus)), ("offset", n(*offset))]))
            }
            Node::Jhash { of, modulus, seed, offset } => {
                let mut m = vec![("mod", n(*modulus))];
                if let Some(seed) = seed.filter(|s| *s != 0) {
                    m.push(("seed", n(seed)));
                }
                if *offset != 0 {
                    m.push(("offset", n(*offset)));
                }
                m.push(("expr", self.expr(of)));
                one("jhash", Val::Object(m))
            }
            Node::Symhash { modulus, offset } => {
                let mut m = vec![("mod", n(*modulus))];
                if *offset != 0 {
                    m.push(("offset", n(*offset)));
                }
                one("symhash", Val::Object(m))
            }
            Node::Verdict(code, chain) => match chain {
                // JSON has no form for rules within a rule. The text of them says what they are.
                Some(chain) if matches!(chain.node, Node::Block(_)) => text(self.p.expr(e)),
                Some(chain) => one(kx::verdict_word(*code), one("target", self.expr(chain))),
                None => one(kx::verdict_word(*code), Val::Null),
            },
            Node::Block(_) => text(self.p.expr(e)),
        }
    }
    fn all(&self, items: &[Expr]) -> Val {
        Val::List(items.iter().map(|i| self.expr(i)).collect())
    }
    /// What stands on the right of a match, or is written: several bits are a list.
    fn flat(&self, e: &Expr) -> Val {
        match &e.node {
            Node::Number(value) if !e.ty.0.is_empty() => {
                let mut all = self.bits(*value, e.part());
                if all.len() == 1 { all.remove(0) } else { Val::List(all) }
            }
            Node::List(items) => self.all(items),
            _ => self.expr(e),
        }
    }

    pub fn elems(&self, elems: &[Elem]) -> Val {
        Val::List(elems.iter().map(|e| self.elem(e)).collect())
    }
    fn elem(&self, elem: &Elem) -> Val {
        let mut m = Vec::new();
        if let Some(ms) = elem.timeout {
            m.push(("timeout", seconds(ms)));
        }
        if let Some(ms) = elem.expires {
            // A program that reads this expects whole seconds, so the rest has a word of its own.
            m.push(("expires", n(ms / 1000)));
            if ms % 1000 != 0 {
                m.push(("expires_ms", n(ms)));
            }
        }
        if let Some(comment) = &elem.comment {
            m.push(("comment", text(comment.clone())));
        }
        for stmt in &elem.counters {
            if let Some(Val::Object(mut all)) = self.stmt(stmt) {
                m.append(&mut all);
            }
        }
        let mut key = self.expr(&elem.key);
        if !m.is_empty() {
            m.insert(0, ("val", key));
            key = one("elem", Val::Object(m));
        }
        match &elem.data {
            Some(data) => Val::List(vec![key, self.expr(data)]),
            None => key,
        }
    }

    pub fn stmt(&self, stmt: &Stmt) -> Option<Val> {
        let stateless = self.p.how.stateless;
        Some(match &stmt.act {
            Act::Match(rel, left, right) => {
                let ty = right.part().ty;
                let has_bits = ty.is_mask() && (!ty.words.is_empty() || ty.id == 30);
                let is_bits = *rel == Rel::Implicit && has_bits && !matches!(right.node, Node::Set(_) | Node::Named(_));
                let op = match rel {
                    Rel::Implicit if is_bits || matches!(right.node, Node::List(_)) => "in",
                    Rel::Implicit => "==",
                    other => other.sign(),
                };
                let right = if op == "in" || *rel == Rel::Not { self.flat(right) } else { self.expr(right) };
                one("match", Val::Object(vec![("op", text(op)), ("left", self.expr(left)), ("right", right)]))
            }
            Act::Verdict(e) => self.expr(e),
            Act::Counter { .. } if stateless => one("counter", Val::Null),
            Act::Counter { packets, bytes } => {
                one("counter", Val::Object(vec![("packets", n(*packets)), ("bytes", n(*bytes))]))
            }
            Act::Limit(l) => one("limit", Val::Object(limit(l, false))),
            Act::Quota(q) => one("quota", quota(q, stateless)),
            Act::Count { count, over } => {
                let mut m = vec![("val", n(*count))];
                if *over {
                    m.push(("inv", Val::Bool(true)));
                }
                one("ct count", Val::Object(m))
            }
            Act::Last(at) => match at {
                Some(ms) if !stateless => one("last", one("used", n(*ms))),
                _ => one("last", Val::Null),
            },
            Act::Object(kind, name) => {
                let name = match &name.node {
                    Node::Symbol(word) => text(word.clone()),
                    _ => self.expr(name),
                };
                one(object_word(*kind), name)
            }
            Act::Log(log, _) => {
                let mut m = Vec::new();
                if let Some(prefix) = &log.prefix {
                    m.push(("prefix", text(prefix.clone())));
                }
                if let Some(group) = log.group {
                    m.push(("group", n(group)));
                    if let Some(len) = log.snaplen.filter(|n| *n != 0) {
                        m.push(("snaplen", n(len)));
                    }
                    if let Some(most) = log.threshold.filter(|n| *n != 0) {
                        m.push(("queue-threshold", n(most)));
                    }
                }
                if let Some(level) = log.level.filter(|l| *l != 4) {
                    let known = ["emerg", "alert", "crit", "err", "warn", "notice", "info", "debug", "audit"];
                    m.push(("level", text(kx::at(&known, level))));
                }
                let flags = if log.flags & 0x3f == 0x2f {
                    vec!["all"]
                } else {
                    let known = [(1, "tcp sequence"), (2, "tcp options"), (4, "ip options"), (8, "skuid"), (0x20, "ether")];
                    known.iter().filter(|w| log.flags & w.0 != 0).map(|w| w.1).collect()
                };
                m.extend(words(&flags).map(|w| ("flags", w)));
                one("log", or_null(m))
            }
            Act::Reject(Refusal::Default) => {
                let kind = match self.family {
                    2 => "icmp",
                    10 => "icmpv6",
                    _ => "icmpx",
                };
                one("reject", Val::Object(vec![("type", text(kind)), ("expr", text("port-unreachable"))]))
            }
            Act::Reject(Refusal::Reset) => one("reject", one("type", text("tcp reset"))),
            Act::Reject(Refusal::Icmp(kind, code)) => {
                let known = match *kind {
                    "icmp" => types::ICMP_CODES,
                    "icmpv6" => types::ICMPV6_CODES,
                    _ => types::ICMPX_CODES,
                };
                let word = code.number().and_then(|c| types::word_of(known, c as u64));
                let code = word.map_or_else(|| self.expr(code), text);
                one("reject", Val::Object(vec![("type", text(*kind)), ("expr", code)]))
            }
            Act::Nat(kind, target) => {
                let word = match kind {
                    Translation::Snat => "snat",
                    Translation::Dnat => "dnat",
                    Translation::Masquerade => "masquerade",
                    Translation::Redirect => "redirect",
                };
                one(word, or_null(self.target(target)))
            }
            Act::Tproxy(target) => one("tproxy", or_null(self.target(target))),
            Act::Dup(to, dev) => {
                let mut m = Vec::new();
                m.extend(to.as_ref().map(|e| ("addr", self.expr(e))));
                m.extend(dev.as_ref().map(|e| ("dev", self.expr(e))));
                one("dup", or_null(m))
            }
            Act::Fwd { family, addr, dev } => {
                let mut m = vec![("dev", self.expr(dev))];
                if let Some(addr) = addr {
                    m.push(("family", text(family_word(family.unwrap_or(2)))));
                    m.push(("addr", self.expr(addr)));
                }
                one("fwd", Val::Object(m))
            }
            Act::Queue { to, flags } => {
                let known = [(1, "bypass"), (2, "fanout")];
                let flags: Vec<_> = known.iter().filter(|w| flags & w.0 != 0).map(|w| w.1).collect();
                let mut m = vec![("num", self.expr(to))];
                m.extend(words(&flags).map(|w| ("flags", w)));
                one("queue", Val::Object(m))
            }
            Act::Notrack => one("notrack", Val::Null),
            Act::Synproxy { mss, wscale, flags } => one("synproxy", or_null(proxy(*mss, *wscale, *flags))),
            Act::Set(to, value) => {
                let value = if value.part().ty.is_mask() { self.flat(value) } else { self.expr(value) };
                one("mangle", Val::Object(vec![("key", self.expr(to)), ("value", value)]))
            }
            Act::Dynset { op, set, key, data, timeout, with } => {
                let mut elem = self.expr(key);
                if let Some(ms) = timeout {
                    elem = one("elem", Val::Object(vec![("val", elem), ("timeout", seconds(*ms))]));
                }
                let mut m = vec![("op", text(kx::at(&["add", "update", "delete"], *op))), ("elem", elem)];
                if let Some(data) = data {
                    m.push(("data", self.expr(data)));
                }
                m.push((if data.is_some() { "map" } else { "set" }, self.expr(set)));
                if !with.is_empty() {
                    m.push(("stmt", self.plain(with)));
                }
                one(if data.is_some() { "map" } else { "set" }, Val::Object(m))
            }
            Act::Meter { name, size, key, timeout, with } => {
                let mut m = vec![("key", self.expr(key))];
                if let Some(ms) = timeout {
                    m = vec![("key", one("elem", Val::Object(vec![("val", self.expr(key)), ("timeout", seconds(*ms))])))];
                }
                if let Some(stmt) = with.first().and_then(|s| self.stmt(s)) {
                    m.push(("stmt", stmt));
                }
                m.push(("size", n(*size)));
                let name = self.p.expr(name);
                m.push(("name", text(name.trim_start_matches('@'))));
                one("meter", Val::Object(m))
            }
            Act::Flow(name) => one("flow", Val::Object(vec![("op", text("add")), ("flowtable", self.expr(name))])),
            Act::Reset(e) => one("reset", self.expr(e)),
            Act::Foreign(what) => one("xt", one("text", text(what.clone()))),
        })
    }
    /// Statements of a set, which have not counted.
    fn plain(&self, with: &[Stmt]) -> Val {
        let how = types::Shown { stateless: true, ..self.p.how };
        let p = Printer { how, ..*self.p };
        Val::List(with.iter().filter_map(|s| Shaper { p: &p, family: self.family }.stmt(s)).collect())
    }
    fn target(&self, target: &Target) -> Vec<(&'static str, Val)> {
        let mut m = Vec::new();
        if let Some(family) = target.family.filter(|f| *f != 1) {
            m.push(("family", text(family_word(family))));
        }
        m.extend(target.addr.as_ref().map(|e| ("addr", self.expr(e))));
        m.extend(target.port.as_ref().map(|e| ("port", self.expr(e))));
        let known = [(4, "random"), (0x10, "fully-random"), (8, "persistent"), (0x40, "netmap")];
        let flags: Vec<_> = known.iter().filter(|w| target.flags & w.0 != 0).map(|w| w.1).collect();
        m.extend(words(&flags).map(|w| ("flags", w)));
        if target.flags & 0x40 != 0 {
            m.push(("type_flags", text("prefix")));
        }
        m
    }

    // The things of a table.

    pub fn table(&self, table: &Table) -> Val {
        let mut m = vec![
            ("family", text(family_word(table.family))),
            ("name", text(table.name.clone())),
            ("handle", n(table.handle)),
        ];
        m.extend(words(&table_flags(table.flags)).map(|w| ("flags", w)));
        m.extend(table.comment.as_ref().map(|c| ("comment", text(c.clone()))));
        one("table", Val::Object(m))
    }
    fn head(table: &Table, name: &str, handle: u64) -> Vec<(&'static str, Val)> {
        vec![
            ("family", text(family_word(table.family))),
            ("name", text(name)),
            ("table", text(table.name.clone())),
            ("handle", n(handle)),
        ]
    }
    fn place(m: &mut Vec<(&'static str, Val)>, hook: &Hook) {
        m.push(("hook", text(hook.hook.clone())));
        m.push(("prio", signed(hook.priority)));
    }
    fn devices(hook: &Hook) -> Option<(&'static str, Val)> {
        let all: Vec<_> = hook.devices.iter().map(String::as_str).collect();
        words(&all).map(|w| ("dev", w))
    }
    pub fn chain(&self, table: &Table, chain: &Chain) -> Val {
        let mut m = vec![
            ("family", text(family_word(table.family))),
            ("table", text(table.name.clone())),
            ("name", text(chain.name.clone())),
            ("handle", n(chain.handle)),
        ];
        m.extend(chain.comment.as_ref().map(|c| ("comment", text(c.clone()))));
        if let Some(hook) = &chain.hook {
            m.extend(Self::devices(hook));
            m.push(("type", text(hook.kind.clone())));
            Self::place(&mut m, hook);
            m.push(("policy", text(if chain.policy == Some(0) { "drop" } else { "accept" })));
            if chain.flags & 2 != 0 {
                m.push(("flags", text("offload")));
            }
        }
        one("chain", Val::Object(m))
    }
    pub fn rule(&self, table: &Table, chain: &str, raw: &Raw, rule: &Rule) -> Val {
        let mut m = vec![
            ("family", text(family_word(table.family))),
            ("table", text(table.name.clone())),
            ("chain", text(chain)),
            ("handle", n(raw.handle)),
        ];
        m.extend(rule.comment.as_ref().map(|c| ("comment", text(c.clone()))));
        m.push(("expr", Val::List(rule.stmts.iter().filter_map(|s| self.stmt(s)).collect())));
        one("rule", Val::Object(m))
    }
    pub fn object(&self, table: &Table, object: &Object) -> Val {
        let mut m = Self::head(table, &object.name, object.handle);
        m.extend(object.comment.as_ref().map(|c| ("comment", text(c.clone()))));
        let protocol = |p: u8| text(plain(&types::INET_PROTO, p.into(), 8, self.p.names, Shown::default()));
        match &object.thing {
            Thing::Counter { packets, bytes } => {
                m.extend([("packets", n(*packets)), ("bytes", n(*bytes))]);
            }
            Thing::Quota(q) => {
                m.extend([("bytes", n(q.bytes)), ("used", n(q.used)), ("inv", Val::Bool(q.over))]);
            }
            Thing::Limit(l) => m.extend(limit(l, true)),
            Thing::Helper { kind, protocol: p, family } => {
                m.extend([("type", text(kind.clone())), ("protocol", protocol(*p)), ("l3proto", text(layer(*family)))]);
            }
            Thing::Timeout { protocol: p, family, policy } => {
                let states = timeout_states(*p);
                let policy: Vec<_> = policy
                    .iter()
                    .filter_map(|(at, seconds)| {
                        let (word, usual) = states.get(usize::from(*at))?;
                        (seconds != usual).then(|| (*word, n(*seconds)))
                    })
                    .collect();
                m.extend([("protocol", protocol(*p)), ("l3proto", text(layer(*family))), ("policy", or_null(policy))]);
            }
            Thing::Secmark(context) => m.push(("context", text(context.clone()))),
            Thing::Expectation { protocol: p, family, port, timeout, size } => m.extend([
                ("protocol", protocol(*p)),
                ("dport", n(*port)),
                ("timeout", n(*timeout)),
                ("size", n(*size)),
                ("l3proto", text(layer(*family))),
            ]),
            Thing::Synproxy { mss, wscale, flags } => m.extend(proxy(*mss, *wscale, *flags)),
            Thing::Unknown(kind) => m.push(("unknown", n(*kind))),
        }
        one(object_word(object.thing.kind()), Val::Object(m))
    }
    pub fn flowtable(&self, table: &Table, flowtable: &Flowtable) -> Val {
        let mut m = Self::head(table, &flowtable.name, flowtable.handle);
        if let Some(hook) = &flowtable.hook {
            Self::place(&mut m, hook);
            m.extend(Self::devices(hook));
        }
        let known = [(1, "offload"), (2, "counter")];
        let flags: Vec<_> = known.iter().filter(|w| flowtable.flags & w.0 != 0).map(|w| w.1).collect();
        // Another program leaves these out, which would lose them on the way back.
        m.extend(words(&flags).map(|w| ("flags", w)));
        one("flowtable", Val::Object(m))
    }
    fn names_of(ty: &Ty) -> Val {
        match &ty.0[..] {
            [part] => text(part.ty.name),
            many => Val::List(many.iter().map(|p| text(p.ty.name)).collect()),
        }
    }
    pub fn set(&self, table: &Table, set: &Set, elems: Option<&[Elem]>) -> Val {
        let mut m = vec![
            ("family", text(family_word(table.family))),
            ("name", text(set.name.clone())),
            ("table", text(table.name.clone())),
        ];
        let key = match &set.key_of {
            Some(e) => one("typeof", self.expr(e)),
            None => Self::names_of(&set.key),
        };
        m.extend([("type", key), ("handle", n(set.handle))]);
        m.extend(set.comment.as_ref().map(|c| ("comment", text(c.clone()))));
        if set.object != 0 {
            m.push(("map", text(object_word(set.object))));
        } else if let Some(data) = &set.data {
            m.push(("map", Self::names_of(data)));
        }
        if let Some(size) = set.size.filter(|s| *s != 0) {
            m.push(("size", n(size)));
        }
        if set.policy == Some(1) {
            m.push(("policy", text("memory")));
        }
        let known = [(CONSTANT, "constant"), (INTERVAL, "interval"), (TIMEOUT, "timeout"), (DYNAMIC, "dynamic")];
        let flags: Vec<_> = known.iter().filter(|w| set.flags & w.0 != 0).map(|w| text(w.1)).collect();
        if !flags.is_empty() {
            m.push(("flags", Val::List(flags)));
        }
        m.extend(set.timeout.map(|ms| ("timeout", seconds(ms))));
        m.extend(set.gc.map(|ms| ("gc-interval", seconds(ms))));
        if set.merge {
            m.push(("auto-merge", Val::Bool(true)));
        }
        if let Some(elems) = elems.filter(|e| !e.is_empty()) {
            m.push(("elem", self.elems(elems)));
        }
        if !set.with.is_empty() {
            m.push(("stmt", self.plain(&set.with)));
        }
        one(if set.is_map { "map" } else { "set" }, Val::Object(m))
    }
    /// A set and its elements, where they are to be shown.
    pub fn whole_set(&self, table: &Table, set: &Set) -> Val {
        let elems = if self.p.how.terse { Vec::new() } else { raise::elements(table, set, None, 0, Form::Full) };
        self.set(table, set, Some(&elems))
    }
    /// Everything of a table, with the rules after all that they can name.
    pub fn whole_table(&self, table: &Table) -> Vec<Val> {
        let chains = || table.chains.iter().filter(|c| c.flags & 4 == 0);
        let mut out = vec![self.table(table)];
        out.extend(chains().map(|c| self.chain(table, c)));
        out.extend(table.objects.iter().map(|o| self.object(table, o)));
        out.extend(table.sets.iter().filter(|s| s.flags & ANONYMOUS == 0).map(|s| self.whole_set(table, s)));
        out.extend(table.flowtables.iter().map(|f| self.flowtable(table, f)));
        out.extend(chains().flat_map(|c| self.rules(table, c)));
        out
    }
    pub fn rules(&self, table: &Table, chain: &Chain) -> Vec<Val> {
        chain.raw.iter().map(|r| proof::json(self.p, table, &chain.name, r)).collect()
    }
}

fn limit(l: &Limit, is_object: bool) -> Vec<(&'static str, Val)> {
    let unit = text(kx::unit_word(l.unit));
    let inv = l.over.then_some(("inv", Val::Bool(true)));
    let (rate, rate_unit) = if l.bytes { amount(l.rate) } else { (l.rate, "") };
    let (burst, burst_unit) = if l.bytes { amount(l.burst.into()) } else { (l.burst.into(), "") };
    let mut m = vec![("rate", n(rate))];
    if !is_object {
        m.push(("burst", n(burst)));
    }
    m.push(("per", unit));
    m.extend(inv);
    if l.bytes {
        m.push(("rate_unit", text(rate_unit)));
    }
    if is_object {
        m.push(("burst", n(burst)));
    }
    if l.bytes {
        m.push(("burst_unit", text(burst_unit)));
    }
    m
}
fn quota(q: &Quota, stateless: bool) -> Val {
    let (many, unit) = amount(q.bytes);
    let mut m = vec![("val", n(many)), ("val_unit", text(unit))];
    if q.over {
        m.push(("inv", Val::Bool(true)));
    }
    if q.used != 0 && !stateless {
        let (many, unit) = amount(q.used);
        m.extend([("used", n(many)), ("used_unit", text(unit))]);
    }
    Val::Object(m)
}
fn proxy(mss: u16, wscale: u8, flags: u32) -> Vec<(&'static str, Val)> {
    let mut m = Vec::new();
    if flags & 1 != 0 {
        m.push(("mss", n(mss)));
    }
    if flags & 2 != 0 {
        m.push(("wscale", n(wscale)));
    }
    let known = synproxy(0, 0, flags & 0xc);
    let flags: Vec<_> = known.iter().map(String::as_str).collect();
    m.extend(words(&flags).map(|w| ("flags", w)));
    m
}

fn payload(p: &Payload) -> Val {
    match p.header {
        Some((header, field)) => {
            let mut m = Vec::new();
            let own = matches!(header.name, "vxlan" | "geneve").then_some(header);
            m.extend(p.tunnel.or(own).map(|t| ("tunnel", text(t.name))));
            m.extend([("protocol", text(header.name)), ("field", text(header.fields[field].name))]);
            Val::Object(m)
        }
        None => {
            let mut m = Vec::new();
            m.extend(p.tunnel.map(|t| ("tunnel", text(t.name))));
            let base = text(kx::at(&["ll", "nh", "th", "ih"], p.base));
            m.extend([("base", base), ("offset", n(p.at)), ("len", n(p.bits))]);
            Val::Object(m)
        }
    }
}

fn exthdr(x: &Exthdr) -> Val {
    let field = x.extra.and_then(|e| e.fields.get(x.field?)).map(|f| f.name).filter(|_| !x.present);
    let word = match x.group {
        proto::IPV6 => "exthdr",
        proto::TCP_OPTION => "tcp option",
        proto::IP_OPTION => "ip option",
        proto::SCTP_CHUNK => "sctp chunk",
        _ => "dccp option",
    };
    let Some(extra) = x.extra else {
        return match x.group {
            proto::TCP_OPTION if !x.present || x.bits != 0 => {
                one(word, Val::Object(vec![("base", n(x.kind)), ("offset", n(x.at)), ("len", n(x.bits))]))
            }
            proto::DCCP_OPTION => one(word, one("type", n(x.kind))),
            _ => one(word, one("name", n(x.kind))),
        };
    };
    let mut m = vec![("name", text(extra.name))];
    m.extend(field.map(|f| ("field", text(f))));
    one(word, Val::Object(m))
}
