//! A ruleset as text, in the words that `nft -f` reads again.
use crate::ast::*;
use crate::kx::{self, Limit, Quota};
use crate::lex::{exactly, named, quoted};
use crate::names::Names;
use crate::parse::timeout_states;
use crate::proto::{self, family_word};
use crate::proof;
use crate::raise::{self, Form};
use crate::types::{self, show, Look, show_span, Shown};
use std::cell::Cell;
use std::fmt::Write as _;

pub struct Printer<'a> {
    pub names: &'a Names,
    pub how: Shown,
    /// How many rules were shown that no text can say again.
    pub lost: &'a Cell<usize>,
}

/// The names of priorities, and where they mean something.
const PRIORITIES: &[(&str, i32, &[&str])] = &[
    ("raw", -300, &[]),
    ("mangle", -150, &[]),
    ("dstnat", -100, &["prerouting", "output"]),
    ("filter", 0, &[]),
    ("security", 50, &[]),
    ("srcnat", 100, &["input", "postrouting"]),
];
const PRIORITIES_BRIDGE: &[(&str, i32, &[&str])] = &[
    ("dstnat", -300, &["prerouting"]),
    ("filter", -200, &[]),
    ("out", 100, &["output"]),
    ("srcnat", 300, &["postrouting"]),
];

/// The names of devices, as a list has them.
pub fn devices(all: &[String]) -> String {
    all.iter().map(|d| named(d)).collect::<Vec<_>>().join(", ")
}

/// The names that priorities have for a family and a hook.
pub fn priorities(family: u8, hook: &str) -> Vec<(&'static str, i32)> {
    let all = match family {
        7 => PRIORITIES_BRIDGE,
        1 | 2 | 10 => PRIORITIES,
        _ => &PRIORITIES[3..4],
    };
    all.iter().filter(|p| p.2.is_empty() || p.2.contains(&hook)).map(|p| (p.0, p.1)).collect()
}

/// What stands between the words of a value that has several bits.
#[derive(Clone, Copy, PartialEq)]
enum Between {
    Comma,
    Bar,
    /// The same, with parentheses around more than one.
    Group,
}

impl Printer<'_> {
    pub fn priority(&self, family: u8, hook: &str, n: i32) -> String {
        if self.how.numeric_priority {
            return n.to_string();
        }
        let near = priorities(family, hook).into_iter().find(|p| n.abs_diff(p.1) <= 10);
        match near {
            Some((name, at)) if n == at => name.into(),
            Some((name, at)) if n > at => format!("{name} + {}", n - at),
            Some((name, at)) => format!("{name} - {}", at - n),
            None => n.to_string(),
        }
    }

    /// A number as its type writes it.
    pub fn number(&self, n: u128, part: Part) -> String {
        self.number_with(n, part, Between::Bar)
    }
    fn number_with(&self, n: u128, part: Part, between: Between) -> String {
        let ty = part.ty;
        let is_bits = ty.is_mask() && (!ty.words.is_empty() || ty.id == 30);
        if !is_bits || n == 0 {
            return show(ty, n, part.bits, self.names, self.how);
        }
        let mut rest = n;
        let mut words = Vec::new();
        if ty.id == 30 {
            for bit in 0..128u32 {
                if n >> bit & 1 != 0 {
                    words.push(show(ty, bit.into(), 128, self.names, self.how));
                }
            }
            rest = 0;
        }
        let mut known: Vec<_> = ty.words.iter().collect();
        known.sort_by_key(|w| w.1);
        for (word, value) in known {
            let value = u128::from(*value);
            if value != 0 && rest & value == value {
                words.push(if self.how.numeric { format!("0x{value:x}") } else { (*word).into() });
                rest &= !value;
            }
        }
        if rest != 0 {
            words.push(format!("0x{rest:x}"));
        }
        match between {
            Between::Comma => words.join(","),
            Between::Group if words.len() > 1 => format!("({})", words.join(" | ")),
            _ => words.join(" | "),
        }
    }

    pub fn expr(&self, e: &Expr) -> String {
        self.value(e, Between::Bar)
    }
    fn value(&self, e: &Expr, between: Between) -> String {
        match &e.node {
            Node::Symbol(word) => word.clone(),
            Node::Number(n) => match e.ty.0.first() {
                Some(part) => self.number_with(*n, *part, between),
                None => n.to_string(),
            },
            Node::Text(text, true) => quoted(&format!("{text}*")),
            Node::Text(text, false) => match text.strip_suffix('*') {
                Some(start) => quoted(&format!("{start}\\*")),
                None => quoted(text),
            },
            Node::Any => "*".into(),
            Node::Prefix(a, length) => format!("{}/{length}", self.expr(a)),
            Node::Range(a, b) => {
                // The ends of a range are numbers where the type has words.
                let how = Shown { services: false, numeric: true, numeric_protocol: true, ..self.how };
                let one = |e: &Expr| match (e.number(), e.part()) {
                    (Some(n), part) => match part.ty.look {
                        Look::Day | Look::DeviceGroup | Look::Realm => n.to_string(),
                        Look::Mark => format!("0x{n:08x}"),
                        Look::Span if n % 1000 == 0 => format!("{}s", n / 1000),
                        Look::Span => format!("{n}ms"),
                        _ => show(part.ty, n, part.bits, self.names, how),
                    },
                    _ => self.expr(e),
                };
                // The word for nothing would be read as one word with what follows it.
                let is_none = matches!(a.part().ty.look, Look::Class) && a.number() == Some(0);
                format!("{}-{}", if is_none { "0:0".into() } else { one(a) }, one(b))
            }
            Node::List(items) => {
                let sign = if between == Between::Comma { "," } else { " | " };
                items.iter().map(|i| self.expr(i)).collect::<Vec<_>>().join(sign)
            }
            Node::Concat(parts) => {
                parts.iter().map(|p| self.expr(p)).collect::<Vec<_>>().join(" . ")
            }
            Node::Set(elems) => {
                if elems.is_empty() {
                    return "{ }".into();
                }
                let elems: Vec<_> = elems.iter().map(|e| self.elem(e, false)).collect();
                format!("{{ {} }}", elems.join(", "))
            }
            Node::Named(name) => format!("@{}", named(name)),
            Node::Map(key, to) => {
                let word = if to.ty.is_verdict() || e.ty.is_verdict() { "vmap" } else { "map" };
                let mut to = to.clone();
                let is_hexadecimal = matches!(&key.ty.0[..], [one] if one.ty.id == types::HEXADECIMAL.id && one.ty.look == types::HEXADECIMAL.look);
                if let (true, Node::Set(elems)) = (is_hexadecimal, &mut to.node) {
                    // The keys without words are plain numbers here.
                    let ty = Ty::one(&types::INTEGER, key.ty.first().bits);
                    elems.iter_mut().for_each(|e| match &mut e.key.node {
                        Node::Range(a, b) => (a.ty, b.ty) = (ty.clone(), ty.clone()),
                        _ => e.key.ty = ty.clone(),
                    });
                }
                format!("{} {word} {}", self.expr(key), self.expr(&to))
            }
            Node::Binary(op, a, b) => {
                let left = match &a.node {
                    // What is shifted or joined later binds less.
                    Node::Binary(inner, ..) if matches!(op, Op::Left | Op::Right) && inner != op => {
                        format!("({})", self.expr(a))
                    }
                    _ => self.expr(a),
                };
                let right = self.value(b, Between::Group);
                match b.node {
                    // Words that no type was given to yet.
                    Node::Binary(..) => format!("{left} {} ({right})", op.sign()),
                    _ => format!("{left} {} {right}", op.sign()),
                }
            }
            Node::Payload(p) => payload(p),
            Node::Exthdr(x) => exthdr(x),
            Node::Meta(key) => {
                if key.alone { key.word.into() } else { format!("meta {}", key.word) }
            }
            Node::Ct(key, dir) => {
                // The kernel answers these for both directions alike.
                let dir = dir.filter(|_| !matches!(key.number, 7 | 10));
                match dir {
                    Some(dir) => format!("ct {} {}", if dir == 0 { "original" } else { "reply" }, key.word),
                    None => format!("ct {}", key.word),
                }
            }
            Node::Fib { flags, result, check: _ } => {
                let result = kx::at(&["", "oif", "oifname", "type"], *result);
                format!("fib {} {result}", kx::fib_flags(*flags))
            }
            Node::Rt(key) => match key.number {
                1 => "rt ip nexthop".into(),
                2 => "rt ip6 nexthop".into(),
                _ => format!("rt {}", key.word),
            },
            Node::Socket(key, level) => {
                if key.number == 3 { format!("socket cgroupv2 level {level}") } else { format!("socket {}", key.word) }
            }
            Node::Osf { ttl, version } => {
                let ttl = ["", " ttl loose", " ttl skip"].get(usize::from(*ttl)).copied().unwrap_or("");
                format!("osf{ttl} {}", if *version { "version" } else { "name" })
            }
            Node::Ipsec { out, spnum, key } => {
                let way = if *out { "out" } else { "in" };
                let number = if *spnum == 0 { String::new() } else { format!(" spnum {spnum}") };
                let key = ["", "ip daddr", "ip6 daddr", "ip saddr", "ip6 saddr", "reqid", "spi"].get(*key as usize);
                format!("ipsec {way}{number} {}", key.copied().unwrap_or("unknown"))
            }
            Node::Numgen { random, modulus, offset } => {
                let how = if *random { "random" } else { "inc" };
                format!("numgen {how} mod {modulus}{}", plus(*offset))
            }
            Node::Jhash { of, modulus, seed, offset } => {
                let seed = seed.filter(|s| *s != 0).map_or(String::new(), |s| format!(" seed 0x{s:x}"));
                format!("jhash {} mod {modulus}{seed}{}", self.expr(of), plus(*offset))
            }
            Node::Symhash { modulus, offset } => format!("symhash mod {modulus}{}", plus(*offset)),
            Node::Verdict(code, chain) => match chain {
                Some(chain) => {
                    let goal = if let Node::Symbol(name) = &chain.node { named(name) } else { self.expr(chain) };
                    format!("{} {goal}", kx::verdict_word(*code))
                }
                None => kx::verdict_word(*code).into(),
            },
            Node::Block(rules) => {
                let mut out = String::from("{\n");
                for rule in rules {
                    let _ = writeln!(out, "\t\t\t{}", self.rule(rule).replace('\n', "\n\t"));
                }
                out + "\t\t}"
            }
        }
    }

    /// An element with what stands beside it. In a set with a name, counters come with it.
    pub fn elem(&self, elem: &Elem, _named: bool) -> String {
        let mut out = self.expr(&elem.key);
        for stmt in &elem.counters {
            let _ = write!(out, " {}", self.stmt(stmt));
        }
        if let Some(ms) = elem.timeout {
            let _ = write!(out, " timeout {}", self.lasting(ms));
        }
        if let Some(ms) = elem.expires.filter(|_| !self.how.stateless) {
            let _ = write!(out, " expires {}", if ms == 0 { "never".into() } else { self.about(ms) });
        }
        if let Some(comment) = &elem.comment {
            let _ = write!(out, " comment {}", quoted(comment));
        }
        if let Some(data) = &elem.data {
            let _ = write!(out, " : {}", self.expr(data));
        }
        out
    }
    fn lasting(&self, ms: u64) -> String {
        if ms == 0 { "never".into() } else { self.span(ms) }
    }

    fn span(&self, ms: u64) -> String {
        show_span(ms, self.how)
    }
    /// A time that goes by, for which seconds are enough where they are asked for.
    fn about(&self, ms: u64) -> String {
        self.span(if self.how.numeric_time { ms - ms % 1000 } else { ms })
    }

    pub fn rule(&self, rule: &Rule) -> String {
        let mut words: Vec<String> = rule.stmts.iter().map(|s| self.stmt(s)).collect();
        if let Some(comment) = &rule.comment {
            words.push(format!("comment {}", quoted(comment)));
        }
        words.join(" ")
    }

    /// The same without what counters have counted.
    fn stateless(&self) -> Self {
        Self { how: Shown { stateless: true, ..self.how }, ..*self }
    }

    pub fn stmt(&self, stmt: &Stmt) -> String {
        match &stmt.act {
            Act::Match(rel, left, right) => {
                let sign = match rel {
                    Rel::Implicit => String::new(),
                    other => format!("{} ", other.sign()),
                };
                let between = if matches!(rel, Rel::Implicit | Rel::Not) { Between::Comma } else { Between::Bar };
                // Several flags that are compared as a number are shown as one.
                if let (Node::Payload(_), Some(n), Between::Bar) = (&left.node, right.number(), between) {
                    if left.part().ty.is_mask() && (n & n.wrapping_sub(1)) != 0 {
                        return format!("{} {sign}0x{n:x}", self.expr(left));
                    }
                }
                format!("{} {sign}{}", self.expr(left), self.value(right, between))
            }
            Act::Verdict(e) => self.expr(e),
            Act::Counter { packets, bytes } => {
                if self.how.stateless { "counter".into() } else { format!("counter packets {packets} bytes {bytes}") }
            }
            Act::Limit(l) => format!("limit rate {}", rate(l)),
            Act::Quota(q) => format!("quota {}", self.quota(q)),
            Act::Count { count, over } => format!("ct count {}{count}", if *over { "over " } else { "" }),
            Act::Last(at) => match at {
                _ if self.how.stateless => "last".into(),
                None => "last used never".into(),
                Some(ms) => format!("last used {}", self.about(*ms)),
            },
            Act::Object(kind, name) => {
                let word = match *kind {
                    COUNTER => "counter name",
                    QUOTA => "quota name",
                    LIMIT => "limit name",
                    HELPER => "ct helper set",
                    CT_TIMEOUT => "ct timeout set",
                    EXPECTATION => "ct expectation set",
                    SECMARK => "meta secmark set",
                    SYNPROXY => "synproxy name",
                    _ => "unknown",
                };
                format!("{word} {}", self.expr(name))
            }
            Act::Log(log, _) => {
                let mut out = String::from("log");
                if let Some(prefix) = &log.prefix {
                    // A dollar sign would ask for a variable.
                    let shown = if prefix.contains('$') { exactly(prefix) } else { quoted(prefix) };
                    let _ = write!(out, " prefix {shown}");
                }
                if let Some(group) = log.group {
                    let _ = write!(out, " group {group}");
                    if let Some(n) = log.snaplen.filter(|n| *n != 0) {
                        let _ = write!(out, " snaplen {n}");
                    }
                    if let Some(n) = log.threshold.filter(|n| *n != 0) {
                        let _ = write!(out, " queue-threshold {n}");
                    }
                }
                if let Some(level) = log.level.filter(|l| *l != 4) {
                    let words = ["emerg", "alert", "crit", "err", "warn", "notice", "info", "debug", "audit"];
                    let _ = write!(out, " level {}", kx::at(&words, level));
                }
                if log.flags & 0x3f == 0x2f {
                    return out + " flags all";
                }
                if log.flags & 3 != 0 {
                    let words = [(1, "sequence"), (2, "options")];
                    let words: Vec<_> = words.iter().filter(|w| log.flags & w.0 != 0).map(|w| w.1).collect();
                    let _ = write!(out, " flags tcp {}", words.join(","));
                }
                for (flag, words) in [(4, "ip options"), (8, "skuid"), (0x20, "ether")] {
                    if log.flags & flag != 0 {
                        let _ = write!(out, " flags {words}");
                    }
                }
                out
            }
            Act::Reject(Refusal::Default) => "reject".into(),
            Act::Reject(Refusal::Reset) => "reject with tcp reset".into(),
            Act::Reject(Refusal::Icmp(kind, code)) => {
                let words = match *kind {
                    "icmp" => types::ICMP_CODES,
                    "icmpv6" => types::ICMPV6_CODES,
                    _ => types::ICMPX_CODES,
                };
                let word = code.number().filter(|_| !self.how.numeric).and_then(|n| types::word_of(words, n as u64));
                let word = word.map_or_else(|| self.expr(code), String::from);
                format!("reject with {kind} {word}")
            }
            Act::Nat(kind, target) => {
                let word = match kind {
                    Translation::Snat => "snat",
                    Translation::Dnat => "dnat",
                    Translation::Masquerade => "masquerade",
                    Translation::Redirect => "redirect",
                };
                format!("{word}{}", self.target(target, false))
            }
            Act::Tproxy(target) => format!("tproxy{}", self.target(target, true)),
            Act::Dup(to, dev) => {
                let to = to.as_ref().map_or(String::new(), |e| format!(" to {}", self.expr(e)));
                let dev = dev.as_ref().map_or(String::new(), |e| format!(" device {}", self.expr(e)));
                format!("dup{to}{dev}")
            }
            Act::Fwd { family, addr, dev } => match addr {
                Some(addr) => {
                    let family = family_word(family.unwrap_or(2));
                    format!("fwd {family} to {} device {}", self.expr(addr), self.expr(dev))
                }
                None => format!("fwd to {}", self.expr(dev)),
            },
            Act::Queue { to, flags } => {
                let words = [(1, "bypass"), (2, "fanout")];
                let words: Vec<_> = words.iter().filter(|w| flags & w.0 != 0).map(|w| w.1).collect();
                let flags = if words.is_empty() { String::new() } else { format!(" flags {}", words.join(",")) };
                format!("queue{flags} to {}", self.expr(to))
            }
            Act::Notrack => "notrack".into(),
            Act::Synproxy { mss, wscale, flags } => {
                let words = synproxy(*mss, *wscale, *flags);
                if words.is_empty() { "synproxy".into() } else { format!("synproxy {}", words.join(" ")) }
            }
            Act::Set(to, value) => {
                let between = if matches!(to.node, Node::Payload(_)) { Between::Bar } else { Between::Comma };
                format!("{} set {}", self.expr(to), self.value(value, between))
            }
            Act::Dynset { op, set, key, data, timeout, with } => {
                let word = kx::at(&["add", "update", "delete"], *op);
                let mut out = format!("{word} {} {{ {}", self.expr(set), self.expr(key));
                if let Some(ms) = timeout {
                    let _ = write!(out, " timeout {}", self.span(*ms));
                }
                let plain = self.stateless();
                for stmt in with {
                    let _ = write!(out, " {}", plain.stmt(stmt));
                }
                if let Some(data) = data {
                    let _ = write!(out, " : {}", self.expr(data));
                }
                out + " }"
            }
            Act::Meter { name, size, key, timeout, with } => {
                let size = if *size == 0 { String::new() } else { format!(" size {size}") };
                let with: Vec<_> = with.iter().map(|s| format!(" {}", self.stmt(s))).collect();
                let timeout = timeout.map_or(String::new(), |ms| format!(" timeout {}", self.span(ms)));
                let name = self.expr(name);
                format!("meter {}{size} {{ {}{timeout}{} }}", name.trim_start_matches('@'), self.expr(key), with.concat())
            }
            Act::Flow(name) => format!("flow add {}", self.expr(name)),
            Act::Reset(e) => format!("reset {}", self.expr(e)),
            Act::Foreign(text) => format!("[ {text} ]"),
        }
    }

    /// `always` puts an address of IPv6 between brackets also where no port follows it.
    fn target(&self, target: &Target, always: bool) -> String {
        let mut out = String::new();
        if let Some(family) = target.family.filter(|f| *f != 1) {
            let _ = write!(out, " {}", family_word(family));
        }
        if target.flags & 0x40 != 0 {
            out += " prefix";
        }
        if target.addr.is_some() || target.port.is_some() {
            out += " to ";
        }
        if let Some(addr) = &target.addr {
            let shown = self.expr(addr);
            // The colon before a port needs the address of IPv6 between brackets.
            let is_six = (always || target.port.is_some()) && addr.is_constant() && addr.ty.first().ty.id == 8;
            match &addr.node {
                Node::Range(a, b) if is_six => {
                    let _ = write!(out, "[{}]-[{}]", self.expr(a), self.expr(b));
                }
                _ if is_six => {
                    let _ = write!(out, "[{shown}]");
                }
                _ => out += &shown,
            }
        }
        if let Some(port) = &target.port {
            let _ = write!(out, ":{}", self.expr(port));
        }
        let words = [(4, "random"), (0x10, "fully-random"), (8, "persistent")];
        let words: Vec<_> = words.iter().filter(|w| target.flags & w.0 != 0).map(|w| w.1).collect();
        if !words.is_empty() {
            let _ = write!(out, " {}", words.join(","));
        }
        out
    }

    fn quota(&self, quota: &Quota) -> String {
        let (n, unit) = amount(quota.bytes);
        let over = if quota.over { "over " } else { "" };
        let used = if quota.used != 0 && !self.how.stateless {
            let (n, unit) = amount(quota.used);
            format!(" used {n} {unit}")
        } else {
            String::new()
        };
        format!("{over}{n} {unit}{used}")
    }

    // The things of a table.

    fn handle(&self, n: u64) -> String {
        if self.how.handles { format!(" # handle {n}") } else { String::new() }
    }

    /// The lines of a table that hold only what `takes` wants.
    pub fn table(&self, table: &Table, blocks: Vec<String>) -> String {
        let mut out = format!("table {} {} {{", family_word(table.family), named(&table.name));
        if let (Some(owner), true) = (table.owner, table.flags & 2 != 0) {
            let _ = write!(out, " # progname nft pid {owner}");
        }
        out += &self.handle(table.handle);
        out.push('\n');
        let mut has_line = false;
        let flags: Vec<_> = table_flags(table.flags);
        if !flags.is_empty() {
            let _ = writeln!(out, "\tflags {}", flags.join(","));
            has_line = true;
        }
        if let Some(comment) = &table.comment {
            let _ = writeln!(out, "\tcomment {}", quoted(comment));
        }
        if has_line && !blocks.is_empty() {
            out.push('\n');
        }
        out += &blocks.join("\n");
        out + "}\n"
    }
    /// Only these things of a table, without what the table says of itself.
    pub fn some(&self, table: &Table, blocks: Vec<String>) -> String {
        format!("table {} {} {{\n{}}}\n", family_word(table.family), named(&table.name), blocks.concat())
    }
    /// Everything of a table, in the order that a listing has.
    pub fn whole_table(&self, table: &Table) -> String {
        let mut blocks: Vec<String> = table.objects.iter().map(|o| self.object(o)).collect();
        blocks.extend(table.sets.iter().filter(|s| s.flags & ANONYMOUS == 0).map(|s| self.set(table, s)));
        blocks.extend(table.flowtables.iter().map(|f| self.flowtable(table, f)));
        blocks.extend(table.chains.iter().filter(|c| c.flags & 4 == 0).map(|c| self.chain(table, c)));
        self.table(table, blocks)
    }

    pub fn object(&self, object: &Object) -> String {
        let mut lines = Vec::new();
        match &object.thing {
            Thing::Counter { packets, bytes } => {
                if !self.how.stateless {
                    lines.push(format!("packets {packets} bytes {bytes}"));
                }
            }
            Thing::Quota(quota) => lines.push(self.quota(quota)),
            Thing::Limit(limit) => {
                // What a limit has by itself is left out here.
                let text = rate(limit);
                lines.push(format!("rate {}", text.strip_suffix(" burst 5 packets").unwrap_or(&text)));
            }
            Thing::Helper { kind, protocol, family } => {
                lines.push(format!("type {} protocol {}", quoted(kind), self.protocol(*protocol)));
                lines.push(format!("l3proto {}", layer(*family)));
            }
            Thing::Timeout { protocol, family, policy } => {
                lines.push(format!("protocol {}", self.protocol(*protocol)));
                lines.push(format!("l3proto {}", layer(*family)));
                let states = timeout_states(*protocol);
                let policy: Vec<_> = policy
                    .iter()
                    .filter_map(|(at, seconds)| {
                        let (word, usual) = states.get(usize::from(*at))?;
                        (seconds != usual).then(|| format!("{word} : {}", self.span(u64::from(*seconds) * 1000)))
                    })
                    .collect();
                lines.push(format!("policy = {{ {} }}", policy.join(", ")));
            }
            Thing::Secmark(text) => lines.push(quoted(text)),
            Thing::Expectation { protocol, family, port, timeout, size } => {
                lines.push(format!("protocol {}", self.protocol(*protocol)));
                lines.push(format!("dport {port}"));
                lines.push(format!("timeout {}", self.span((*timeout).into())));
                lines.push(format!("size {size}"));
                lines.push(format!("l3proto {}", layer(*family)));
            }
            Thing::Synproxy { mss, wscale, flags } => {
                let words = synproxy(*mss, *wscale, *flags);
                let (first, rest): (Vec<_>, Vec<_>) =
                    words.into_iter().partition(|w| w.starts_with("mss") || w.starts_with("wscale"));
                lines.extend(first);
                if !rest.is_empty() {
                    lines.push(rest.join(" "));
                }
            }
            Thing::Unknown(kind) => lines.push(format!("# unknown object of type {kind}")),
        }
        if let Some(comment) = &object.comment {
            lines.insert(0, format!("comment {}", quoted(comment)));
        }
        self.block(&format!("{} {}", object_word(object.thing.kind()), named(&object.name)), object.handle, &lines)
    }
    fn protocol(&self, n: u8) -> String {
        show(&types::INET_PROTO, n.into(), 8, self.names, Shown::default())
    }
    fn block(&self, head: &str, handle: u64, lines: &[String]) -> String {
        let mut out = format!("\t{head} {{{}\n", self.handle(handle));
        for line in lines {
            let _ = writeln!(out, "\t\t{line}");
        }
        out + "\t}\n"
    }

    pub fn flowtable(&self, table: &Table, flowtable: &Flowtable) -> String {
        let mut lines = Vec::new();
        if let Some(hook) = &flowtable.hook {
            let priority = self.priority(table.family, &hook.hook, hook.priority);
            lines.push(format!("hook {} priority {priority}", hook.hook));
            if !hook.devices.is_empty() {
                lines.push(format!("devices = {{ {} }}", devices(&hook.devices)));
            }
        }
        for (flag, line) in [(1, "flags offload"), (2, "counter")] {
            if flowtable.flags & flag != 0 {
                lines.push(line.into());
            }
        }
        self.block(&format!("flowtable {}", named(&flowtable.name)), flowtable.handle, &lines)
    }

    pub fn chain(&self, table: &Table, chain: &Chain) -> String {
        let mut lines = Vec::new();
        if let Some(comment) = &chain.comment {
            lines.push(format!("comment {}", quoted(comment)));
        }
        if let Some(hook) = &chain.hook {
            let device = match &hook.devices[..] {
                [] => String::new(),
                [one] => format!(" device {}", quoted(one)),
                many => format!(" devices = {{ {} }}", devices(many)),
            };
            let priority = self.priority(table.family, &hook.hook, hook.priority);
            let policy = if chain.policy == Some(0) { "drop" } else { "accept" };
            lines.push(format!("type {} hook {}{device} priority {priority}; policy {policy};", hook.kind, hook.hook));
            if chain.flags & 2 != 0 {
                lines.push("flags offload".into());
            }
        }
        for raw in &chain.raw {
            lines.push(proof::text(self, table, raw) + &self.handle(raw.handle));
        }
        self.block(&format!("chain {}", named(&chain.name)), chain.handle, &lines)
    }

    /// The type of the keys or the values, or the expression that has it.
    fn origin(&self, e: Option<&Expr>, ty: &Ty) -> String {
        match e {
            // A hash has no name for what it is made from.
            Some(Expr { node: Node::Jhash { .. }, .. }) => "jhash ".into(),
            Some(e) => self.expr(e),
            None => ty.names(),
        }
    }
    pub fn set_head(&self, set: &Set) -> Vec<String> {
        let is_typeof = set.key_of.is_some() || set.data_of.is_some();
        let mut line = String::from(if is_typeof { "typeof " } else { "type " });
        line += &self.origin(set.key_of.as_ref(), &set.key);
        if set.object != 0 {
            let _ = write!(line, " : {}", object_word(set.object));
        } else if let Some(data) = &set.data {
            let ranges = if set.data_ranges { "interval " } else { "" };
            let _ = write!(line, " : {ranges}{}", self.origin(set.data_of.as_ref(), data));
        }
        let mut lines = vec![line];
        match set.policy {
            Some(1) => lines.push("policy memory".into()),
            Some(0) if set.handle == 0 => lines.push("policy performance".into()),
            _ => {}
        }
        if let Some(size) = set.size.filter(|s| *s != 0) {
            lines.push(format!("size {size}"));
        }
        let words = [(CONSTANT, "constant"), (DYNAMIC, "dynamic"), (INTERVAL, "interval"), (TIMEOUT, "timeout")];
        let words: Vec<_> = words.iter().filter(|w| set.flags & w.0 != 0).map(|w| w.1).collect();
        if !(words.is_empty() || words == ["timeout"] && set.timeout.is_some()) {
            lines.push(format!("flags {}", words.join(",")));
        }
        if !set.with.is_empty() {
            // The counters of the set itself have not counted.
            let plain = self.stateless();
            let with: Vec<_> = set.with.iter().map(|s| plain.stmt(s)).collect();
            lines.push(with.join(" "));
        }
        if set.merge {
            lines.push("auto-merge".into());
        }
        if let Some(ms) = set.timeout {
            lines.push(format!("timeout {}", self.span(ms)));
        }
        if let Some(ms) = set.gc {
            lines.push(format!("gc-interval {}", self.span(ms)));
        }
        if let Some(comment) = &set.comment {
            lines.push(format!("comment {}", quoted(comment)));
        }
        lines
    }
    pub fn set(&self, table: &Table, set: &Set) -> String {
        let elems = if self.how.terse { Vec::new() } else { raise::elements(table, set, None, 0, Form::Full) };
        self.set_with(set, &elems)
    }
    pub fn set_with(&self, set: &Set, elems: &[Elem]) -> String {
        let mut lines = self.set_head(set);
        if !elems.is_empty() {
            lines.push(self.elements(set, elems));
        }
        let word = if set.is_map { "map" } else { "set" };
        self.block(&format!("{word} {}", named(&set.name)), set.handle, &lines)
    }
    /// The elements with as many on a line as their type has.
    fn elements(&self, set: &Set, elems: &[Elem]) -> String {
        let is_plain = |e: &Elem| {
            e.data.is_none() && e.timeout.is_none() && e.expires.is_none() && e.comment.is_none() && e.counters.is_empty()
        };
        let a_line = if set.key.0.len() > 1 || set.flags & TIMEOUT != 0 || !elems.iter().all(is_plain) { 1 } else { a_line(set.key.first().ty.id) };
        let elems: Vec<_> = elems.iter().map(|e| self.elem(e, true)).collect();
        let lines: Vec<_> = elems.chunks(a_line).map(|l| l.join(", ")).collect();
        format!("elements = {{ {} }}", lines.join(",\n\t\t\t     "))
    }
}

/// How many plain elements of a type stand on a line.
fn a_line(ty: u32) -> usize {
    match ty {
        // Internet protocols and services, numbers, marks, interfaces, accounts, and flags.
        4 | 11 | 12 | 13 | 15 | 19 | 20 | 23 | 24 | 25 => 5,
        // Addresses, and what connection tracking says.
        2 | 7 | 26 | 27 | 28 | 31 => 2,
        _ => 1,
    }
}

pub fn table_flags(flags: u32) -> Vec<&'static str> {
    let words = [(1, "dormant"), (2, "owner"), (4, "persist")];
    words.iter().filter(|w| flags & w.0 != 0).map(|w| w.1).collect()
}

pub fn layer(family: u16) -> &'static str {
    match family {
        0 => "inet",
        n => family_word(n as u8),
    }
}

pub fn synproxy(mss: u16, wscale: u8, flags: u32) -> Vec<String> {
    let mut out = Vec::new();
    if flags & 1 != 0 {
        out.push(format!("mss {mss}"));
    }
    if flags & 2 != 0 {
        out.push(format!("wscale {wscale}"));
    }
    if flags & 8 != 0 {
        out.push("timestamp".into());
    }
    if flags & 4 != 0 {
        out.push("sack-perm".into());
    }
    out
}

fn plus(offset: u32) -> String {
    if offset == 0 { String::new() } else { format!(" offset {offset}") }
}

/// A number of bytes with the largest unit that divides it.
pub fn amount(bytes: u64) -> (u64, &'static str) {
    match bytes {
        n if n != 0 && n % (1 << 20) == 0 => (n >> 20, "mbytes"),
        n if n != 0 && n % (1 << 10) == 0 => (n >> 10, "kbytes"),
        n => (n, "bytes"),
    }
}

pub fn rate(l: &Limit) -> String {
    let over = if l.over { "over " } else { "" };
    let unit = kx::unit_word(l.unit);
    if l.bytes {
        let (n, word) = amount(l.rate);
        let burst = match l.burst {
            0 => String::new(),
            burst => {
                let (n, word) = amount(burst.into());
                format!(" burst {n} {word}")
            }
        };
        return format!("{over}{n} {word}/{unit}{burst}");
    }
    let burst = if l.burst == 0 { String::new() } else { format!(" burst {} packets", l.burst) };
    format!("{over}{}/{unit}{burst}", l.rate)
}

fn payload(p: &Payload) -> String {
    let tunnel = p.tunnel.map_or(String::new(), |t| format!("{} ", t.name));
    match p.header {
        Some((header, field)) => {
            let field = header.fields[field].name;
            format!("{tunnel}{} {field}", header.name)
        }
        None => format!("{tunnel}@{},{},{}", kx::at(&["ll", "nh", "th", "ih"], p.base), p.at, p.bits),
    }
}

fn exthdr(x: &Exthdr) -> String {
    let field = x.extra.and_then(|e| e.fields.get(x.field?)).map(|f| f.name);
    let name = x.extra.map(|e| e.name);
    match x.group {
        proto::IPV6 => match (name, field) {
            (Some(name), _) if x.present => format!("exthdr {name}"),
            (Some(name), Some(field)) => format!("{name} {field}"),
            _ => format!("exthdr {}", x.kind),
        },
        proto::TCP_OPTION => match (name, field) {
            // No word asks for the first byte of an option.
            (Some(_), Some("kind")) => format!("tcp option @{},0,8", x.kind),
            (Some(name), Some(field)) if !x.present => format!("tcp option {name} {field}"),
            (Some(name), _) if x.present => format!("tcp option {name}"),
            _ if x.present => format!("tcp option {}", x.kind),
            _ => format!("tcp option @{},{},{}", x.kind, x.at, x.bits),
        },
        proto::IP_OPTION => match (name, field) {
            (Some(name), Some(field)) if !x.present => format!("ip option {name} {field}"),
            (Some(name), _) => format!("ip option {name}"),
            _ => format!("ip option {}", x.kind),
        },
        proto::SCTP_CHUNK => match (name, field) {
            (Some(name), Some(field)) if !x.present => format!("sctp chunk {name} {field}"),
            (Some(name), _) => format!("sctp chunk {name}"),
            _ => format!("sctp chunk {}", x.kind),
        },
        _ => format!("dccp option {}", x.kind),
    }
}
