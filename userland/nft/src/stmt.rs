//! The grammar of the statements and the expressions of a rule.
use crate::ast::*;
use crate::kx::{Limit, Log, Quota};
use crate::lex::{is_keyword, Tok};
use crate::parse::{Parser, DONE, MOST_NESTED};
use crate::proto::{self, Extra, Header, CT, UNQUALIFIED};

/// Keywords that are values too: protocols, types of Ethernet, and flags.
const VALUES: &[&str] = &[
    "exists", "missing", "tcp", "udp", "udplite", "esp", "ah", "icmp", "igmp", "icmpv6", "gre", "comp", "dccp", "sctp",
    "redirect", "ecn", "reset", "destroy", "ip", "ip6", "vlan", "arp", "snat", "dnat", "last", "secmark", "mark",
    "bridge", "netdev", "inet", "ether",
];

pub const LEVELS: &[(&str, u32)] = &[
    ("emerg", 0), ("alert", 1), ("crit", 2), ("err", 3), ("warn", 4), ("notice", 5), ("info", 6), ("debug", 7),
    ("audit", 8),
];

/// One more part of a key. The mark for a third part or a later one begins at the period.
fn add_part(parts: &mut Vec<Expr>, dot: Span, mut part: Expr) {
    if parts.len() > 1 {
        part.at = dot.to(part.at);
    }
    parts.push(part);
}

impl Parser {
    fn expr(&self, node: Node, from: Span) -> Expr {
        Expr::new(node, from.to(self.last))
    }

    pub fn statement(&mut self) -> Result<Act> {
        if let Some(verdict) = self.verdict("'{'")? {
            return Ok(Act::Verdict(verdict));
        }
        let word = self.word().to_string();
        if matches!(&word[..], "destroy" | "secmark") {
            return Err(Trouble::new(self.here(), format!("syntax error, unexpected {word}")));
        }
        if self.is("{") {
            // A set can begin a comparison, but none is right with one on its left.
            self.values()?;
            return self.fail("");
        }
        let next_is = |p: &Self, w: &str| matches!(p.ahead(1), Tok::Word(n) if n == w);
        match &word[..] {
            "counter" | "limit" | "quota" | "last" => {
                if next_is(self, "name") {
                    let kind = match &word[..] {
                        "counter" => COUNTER,
                        "limit" => LIMIT,
                        _ => QUOTA,
                    };
                    self.take();
                    self.take();
                    return Ok(Act::Object(kind, self.object_name()?));
                }
                match self.counting()? {
                    Some(stmt) => Ok(stmt.act),
                    None => self.fail(""),
                }
            }
            "ct" if next_is(self, "count") => match self.counting()? {
                Some(stmt) => Ok(stmt.act),
                None => self.fail(""),
            },
            "ct" if matches!(self.ahead(2), Tok::Word(w) if w == "set")
                && ["helper", "timeout", "expectation"].iter().any(|w| next_is(self, w)) =>
            {
                let kind = match self.ahead(1) {
                    Tok::Word(w) if w == "helper" => HELPER,
                    Tok::Word(w) if w == "timeout" => CT_TIMEOUT,
                    _ => EXPECTATION,
                };
                for _ in 0..3 {
                    self.take();
                }
                Ok(Act::Object(kind, self.object_name()?))
            }
            "meta" if next_is(self, "secmark")
                && matches!(self.ahead(2), Tok::Word(w) if w == "set")
                && matches!(self.ahead(3), Tok::Quoted(_)) =>
            {
                for _ in 0..3 {
                    self.take();
                }
                Ok(Act::Object(SECMARK, self.object_name()?))
            }
            "log" => self.log(),
            "reject" => self.reject(),
            "snat" | "dnat" | "masquerade" | "redirect" => self.nat(),
            "queue" => self.queue(),
            "tproxy" => {
                self.take();
                let family = self.two_families();
                self.need_word("to")?;
                let mut target = Target { family, ..Target::default() };
                self.place(&mut target)?;
                Ok(Act::Tproxy(target))
            }
            "notrack" => {
                self.take();
                Ok(Act::Notrack)
            }
            "synproxy" => self.synproxy(),
            "dup" => {
                self.take();
                self.need_word("to")?;
                let to = self.value()?;
                let dev = if self.eat_word("device") { Some(self.value()?) } else { None };
                Ok(Act::Dup(Some(to), dev))
            }
            "fwd" => {
                self.take();
                let family = self.two_families();
                self.need_word("to")?;
                let to = self.value()?;
                if self.is_word("device") {
                    if family.is_none() {
                        return self.fail(DONE);
                    }
                    self.take();
                    return Ok(Act::Fwd { family, addr: Some(to), dev: self.value()? });
                }
                Ok(Act::Fwd { family: None, addr: None, dev: to })
            }
            "set" => {
                self.take();
                let op = self.set_op("add or update or delete")?;
                let (key, timeout) = self.timed()?;
                let set = self.set_name("@")?;
                Ok(Act::Dynset { op, set, key, data: None, timeout, with: Vec::new() })
            }
            "add" | "update" | "delete" => {
                let op = self.set_op("")?;
                let set = self.set_name("@ or '$'")?;
                if !self.is("{") {
                    return self.fail("'{'");
                }
                self.take();
                let (key, timeout) = self.timed()?;
                let mut with = Vec::new();
                while let Some(stmt) = self.counting()? {
                    with.push(stmt);
                }
                if self.is_word("comment") {
                    return Err(Trouble::new(key.at, "Key expression comments are not supported"));
                }
                let data = if self.eat(":") { Some(self.value()?) } else { None };
                if let Some(Expr { node: Node::Map(key, _), .. }) = &data {
                    // A map gives no value here.
                    let after = Span { first: key.at.last + 2, last: key.at.last + 4, ..key.at };
                    return Err(Trouble::new(after, "syntax error, unexpected map, expecting '}'"));
                }
                self.need("}", "'}'")?;
                Ok(Act::Dynset { op, set, key, data, timeout, with })
            }
            "meter" => {
                self.take();
                let name = self.name("string or last")?;
                let size = if self.eat_word("size") { self.number()?.0 as u32 } else { 0 };
                self.need("{", "'{'")?;
                let (mut key, timeout) = self.timed()?;
                if timeout.is_some() {
                    key.at = key.at.to(self.last);
                }
                let mut with = Vec::new();
                while let Some(stmt) = self.counting()? {
                    with.push(stmt);
                }
                self.need("}", "'}'")?;
                Ok(Act::Meter { name: Expr::new(Node::Named(name.text), name.at), size, key, timeout, with })
            }
            "flow" => {
                self.take();
                if !self.eat_word("add") && !self.eat_word("offload") {
                    return self.fail("add or offload");
                }
                Ok(Act::Flow(self.set_name("@")?))
            }
            "reset" => {
                self.take();
                self.need_word("tcp")?;
                self.need_word("option")?;
                Ok(Act::Reset(self.tcp_option(self.last)?))
            }
            "xt" => {
                let at = self.take().at;
                self.name("string")?;
                self.name("string")?;
                Err(Trouble::new(at.to(self.last), "unsupported xtables compat expression, use iptables-nft with this ruleset"))
            }
            "comment" => self.fail(""),
            _ => self.relation(),
        }
    }

    fn set_op(&mut self, expecting: &str) -> Result<u32> {
        let op = match self.word() {
            "add" => 0,
            "update" => 1,
            "delete" => 2,
            _ => return self.fail(expecting),
        };
        self.take();
        Ok(op)
    }
    fn set_name(&mut self, expecting: &str) -> Result<Expr> {
        let at = self.need("@", expecting)?;
        let name = self.name("string or last")?;
        Ok(Expr::new(Node::Named(name.text), at.to(name.at)))
    }
    /// A key, and how long it stays.
    fn timed(&mut self) -> Result<(Expr, Option<u64>)> {
        let key = self.concat()?;
        let timeout = if self.eat_word("timeout") { Some(self.span()?) } else { None };
        Ok((key, timeout))
    }
    fn two_families(&mut self) -> Option<u8> {
        let family = match self.word() {
            "ip" => 2,
            "ip6" => 10,
            _ => return None,
        };
        // `ip saddr map` begins an expression, and `ip to` names the family.
        let is_family = match self.ahead(1) {
            Tok::Word(w) => matches!(&w[..], "to" | "addr" | "prefix"),
            _ => false,
        };
        is_family.then(|| {
            self.take();
            family
        })
    }

    /// `wants` is what a jump without a chain should have.
    fn verdict(&mut self, wants: &str) -> Result<Option<Expr>> {
        let at = self.here();
        let code = match self.word() {
            "accept" => 1,
            "drop" => 0,
            "continue" => -1,
            "return" => -5,
            word @ ("jump" | "goto") => {
                let code = if word == "jump" { -3 } else { -4 };
                self.take();
                let to = if self.is("{") {
                    self.nameless()?
                } else if self.is("$") {
                    let mut value = self.variable()?;
                    if let Node::Text(name, _) = value.node {
                        value.node = Node::Symbol(name);
                    }
                    value
                } else {
                    let name = self.name(wants)?;
                    Expr::new(Node::Symbol(name.text), name.at)
                };
                return Ok(Some(self.expr(Node::Verdict(code, Some(Box::new(to))), at)));
            }
            _ => return Ok(None),
        };
        self.take();
        Ok(Some(self.expr(Node::Verdict(code, None), at)))
    }

    /// A statement that counts something, which an element of a set can have as well.
    pub fn counting(&mut self) -> Result<Option<Stmt>> {
        let at = self.here();
        let act = match self.word() {
            "counter" => {
                self.take();
                let (mut packets, mut bytes) = (0, 0);
                if self.eat_word("packets") {
                    packets = self.number()?.0;
                }
                if self.eat_word("bytes") {
                    bytes = self.number()?.0;
                }
                Act::Counter { packets, bytes }
            }
            "limit" => {
                self.take();
                if !self.eat_word("rate") {
                    return self.fail("name or rate");
                }
                Act::Limit(self.rate()?)
            }
            "quota" => {
                self.take();
                Act::Quota(self.quota()?)
            }
            "last" => {
                self.take();
                let mut used = None;
                if self.eat_word("used") {
                    if self.is_word("never") {
                        self.take();
                    } else {
                        used = Some(self.span()?);
                    }
                }
                Act::Last(used)
            }
            "ct" if matches!(self.ahead(1), Tok::Word(w) if w == "count") => {
                self.take();
                self.take();
                let over = self.over();
                Act::Count { count: self.number()?.0 as u32, over }
            }
            _ => return Ok(None),
        };
        Ok(Some(Stmt { act, at: at.to(self.last) }))
    }
    fn over(&mut self) -> bool {
        let over = self.eat_word("over");
        if !over {
            self.eat_word("until");
        }
        over
    }
    /// What follows `limit rate`.
    pub fn rate(&mut self) -> Result<Limit> {
        let over = self.over();
        let (mut rate, at) = self.number()?;
        let mut limit = Limit { over, ..Limit::default() };
        let unit = |word: &str| match word {
            "second" => Some(1),
            "minute" => Some(60),
            "hour" => Some(3600),
            "day" => Some(86400),
            "week" => Some(604_800),
            _ => None,
        };
        // `bytes/second` is one word.
        let joined = self.word().split_once('/').map(|(a, b)| (byte_factor(a), unit(b)));
        if let Some((Some(factor), Some(unit))) = joined {
            self.take();
            limit.rate = rate.wrapping_mul(factor);
            limit.bytes = true;
            limit.unit = unit;
        } else {
            if let Some(factor) = self.byte_unit(at)? {
                rate = rate.wrapping_mul(factor);
                limit.bytes = true;
            } else if !self.is("/") {
                return self.fail("/ or string or bytes");
            }
            self.need("/", "/")?;
            limit.rate = rate;
            let Some(unit) = unit(self.word()) else { return self.fail("") };
            limit.unit = unit;
            self.take();
        }
        limit.burst = if limit.bytes { 0 } else { 5 };
        let start = self.here();
        if self.eat_word("burst") {
            let (burst, at) = self.number()?;
            if limit.bytes {
                let Some(factor) = self.byte_unit(at)? else { return self.fail("string or bytes") };
                limit.burst = burst.wrapping_mul(factor) as u32;
            } else {
                self.need_word("packets").map_err(|_| self.trouble("packets"))?;
                if burst == 0 {
                    return Err(Trouble::new(start.to(self.last), "packet limit burst must be > 0"));
                }
                limit.burst = burst as u32;
            }
        }
        Ok(limit)
    }
    /// How many bytes the unit has that follows a number, where one does.
    fn byte_unit(&mut self, number: Span) -> Result<Option<u64>> {
        let factor = match self.tok() {
            Tok::Word(w) => match byte_factor(w) {
                Some(factor) => factor,
                None if is_keyword(w) => return Ok(None),
                None => {
                    let at = number.to(self.take().at);
                    return Err(Trouble::new(at, "Wrong unit format, expecting bytes, kbytes or mbytes"));
                }
            },
            _ => return Ok(None),
        };
        self.take();
        Ok(Some(factor))
    }
    pub fn quota(&mut self) -> Result<Quota> {
        let over = self.over();
        let amount = |p: &mut Self| -> Result<u64> {
            let (n, at) = p.number()?;
            match p.byte_unit(at)? {
                Some(factor) => Ok(n.wrapping_mul(factor)),
                None => p.fail("string or bytes"),
            }
        };
        let bytes = amount(self)?;
        let used = if self.eat_word("used") { amount(self)? } else { 0 };
        Ok(Quota { bytes, used, over })
    }

    /// The name of an object, or a map that gives it.
    fn object_name(&mut self) -> Result<Expr> {
        match self.tok() {
            Tok::Quoted(name) => {
                let name = name.clone();
                let at = self.take().at;
                Ok(Expr::new(Node::Text(name, false), at))
            }
            Tok::Word(w) if !is_keyword(w) => {
                let name = w.clone();
                let at = self.take().at;
                Ok(Expr::new(Node::Text(name, false), at))
            }
            Tok::Sign("$") => {
                let mut value = self.variable()?;
                if let Node::Symbol(name) = value.node {
                    value.node = Node::Text(name, false);
                }
                Ok(value)
            }
            _ => {
                let key = self.concat()?;
                if !self.is_word("map") {
                    return self.fail("map");
                }
                self.map(key)
            }
        }
    }

    fn log(&mut self) -> Result<Act> {
        self.take();
        let mut log = Log::default();
        loop {
            match self.word() {
                "prefix" => {
                    self.take();
                    if self.is("$") {
                        let at = self.here();
                        log.prefix = match self.variable()?.node {
                            Node::Symbol(text) | Node::Text(text, _) => Some(text),
                            _ => return Err(Trouble::new(at, "invalid log prefix string")),
                        };
                        continue;
                    }
                    let is_exact = self.token().is_exact;
                    let text = self.text()?;
                    log.prefix = Some(if is_exact { text.text } else { self.filled(&text)? });
                }
                "group" => {
                    self.take();
                    log.group = Some(self.number()?.0 as u16);
                }
                "snaplen" => {
                    self.take();
                    log.snaplen = Some(self.number()?.0 as u32);
                }
                "queue-threshold" => {
                    self.take();
                    log.threshold = Some(self.number()?.0 as u16);
                }
                "level" => {
                    self.take();
                    let name = self.name("string")?;
                    let Some(level) = LEVELS.iter().find(|l| l.0 == name.text) else {
                        return Err(Trouble::new(name.at, "invalid log level"));
                    };
                    log.level = Some(level.1);
                }
                "flags" => {
                    self.take();
                    log.flags |= self.log_flags()?;
                }
                _ => break,
            }
        }
        Ok(Act::Log(log, None))
    }
    fn log_flags(&mut self) -> Result<u32> {
        let mut flags = 0;
        match self.word() {
            "all" => flags = 0x2f,
            "skuid" => flags = 8,
            "ether" => flags = 0x20,
            "ip" => {
                self.take();
                self.need_word("options")?;
                return Ok(4);
            }
            "tcp" => {
                self.take();
                loop {
                    flags |= match self.word() {
                        "sequence" => 1,
                        "options" => 2,
                        _ => return self.fail("sequence or options"),
                    };
                    self.take();
                    if !self.eat(",") {
                        return Ok(flags);
                    }
                }
            }
            _ => return self.fail(""),
        }
        self.take();
        Ok(flags)
    }

    fn reject(&mut self) -> Result<Act> {
        self.take();
        if !self.eat_word("with") {
            return Ok(Act::Reject(Refusal::Default));
        }
        let kind = match self.word() {
            "tcp" => {
                self.take();
                self.need_word("reset")?;
                return Ok(Act::Reject(Refusal::Reset));
            }
            "icmp" => "icmp",
            "icmpv6" => "icmpv6",
            "icmpx" => "icmpx",
            _ => return self.fail("icmp or icmpv6 or tcp or icmpx"),
        };
        self.take();
        self.eat_word("type");
        let at = self.here();
        let code = match self.tok() {
            Tok::Word(w) if !is_keyword(w) => w.clone(),
            Tok::Number(n) => n.clone(),
            Tok::Sign("$") => return Ok(Act::Reject(Refusal::Icmp(kind, self.variable()?))),
            _ => return self.fail("string or number or '$'"),
        };
        self.take();
        Ok(Act::Reject(Refusal::Icmp(kind, self.expr(Node::Symbol(code), at))))
    }

    /// An address, a port after a colon, or both.
    fn place(&mut self, target: &mut Target) -> Result<()> {
        if !self.is(":") {
            let value = self.value()?;
            target.addr = Some(value);
        }
        if self.eat(":") {
            target.port = Some(self.value()?);
        }
        Ok(())
    }

    fn nat(&mut self) -> Result<Act> {
        let kind = match &self.take().tok {
            Tok::Word(w) if w == "snat" => Translation::Snat,
            Tok::Word(w) if w == "dnat" => Translation::Dnat,
            Tok::Word(w) if w == "masquerade" => Translation::Masquerade,
            _ => Translation::Redirect,
        };
        let mut target = Target::default();
        match kind {
            Translation::Snat | Translation::Dnat => {
                target.family = self.two_families();
                let mut is_prefix = false;
                if target.family.is_some() && self.is_word("addr") {
                    self.take();
                    self.need(".", ".")?;
                    self.need_word("port")?;
                } else if (target.family.is_some() || matches!(self.ahead(1), Tok::Word(w) if w == "to")) && self.eat_word("prefix") {
                    is_prefix = true;
                }
                self.eat_word("to");
                if target.family.is_some() && self.is(":") {
                    return self.fail("");
                }
                self.place(&mut target)?;
                if is_prefix {
                    target.flags |= 0x40;
                }
            }
            Translation::Masquerade => {
                if self.eat_word("to") {
                    self.need(":", "colon")?;
                    target.port = Some(self.value()?);
                }
            }
            Translation::Redirect => {
                if self.eat_word("to") {
                    self.eat(":");
                    target.port = Some(self.value()?);
                }
            }
        }
        let flag = |word: &str| match word {
            "random" => Some(4),
            "fully-random" => Some(0x10),
            "persistent" => Some(8),
            _ => None,
        };
        // Of several lists, the last one counts.
        while let Some(mut bits) = flag(self.word()) {
            self.take();
            while self.eat(",") {
                let Some(bit) = flag(self.word()) else {
                    return self.fail("random or fully-random or persistent");
                };
                self.take();
                bits |= bit;
            }
            target.flags = target.flags & 0x40 | bits;
        }
        Ok(Act::Nat(kind, target))
    }

    fn queue(&mut self) -> Result<Act> {
        let start = self.take().at;
        let mut flags = 0;
        let mut to = None;
        if self.eat_word("flags") {
            flags = self.queue_flags()?;
            if self.eat_word("to") || self.eat_word("num") {
                to = Some(self.value()?);
            } else {
                return self.fail("comma or to or num");
            }
        } else if self.eat_word("to") {
            to = Some(self.value()?);
        } else {
            // The older form has its words in any order.
            loop {
                match self.word() {
                    "num" => {
                        let start = self.take().at;
                        if !matches!(self.tok(), Tok::Number(_) | Tok::Sign("$")) {
                            return self.fail("number or '$'");
                        }
                        let first = self.primary_value()?;
                        let mut value = self.with_end(first, false)?;
                        value.at = start.to(value.at);
                        to = Some(value);
                    }
                    "bypass" | "fanout" => flags |= self.queue_flags()?,
                    _ => break,
                }
            }
        }
        let to = to.unwrap_or_else(|| Expr::new(Node::Number(0), start));
        Ok(Act::Queue { to, flags })
    }
    fn queue_flags(&mut self) -> Result<u16> {
        let mut flags = 0;
        loop {
            flags |= match self.word() {
                "bypass" => 1,
                "fanout" => 2,
                _ => return self.fail("bypass or fanout"),
            };
            self.take();
            if !self.eat(",") {
                return Ok(flags);
            }
        }
    }

    fn synproxy(&mut self) -> Result<Act> {
        self.take();
        if self.eat_word("name") {
            return Ok(Act::Object(SYNPROXY, self.object_name()?));
        }
        let (mut mss, mut wscale, mut flags) = (0, 0, 0);
        loop {
            match self.word() {
                "mss" => {
                    self.take();
                    mss = self.number()?.0 as u16;
                    flags |= 1;
                }
                "wscale" => {
                    self.take();
                    wscale = self.number()?.0 as u8;
                    flags |= 2;
                }
                "sack-perm" => {
                    self.take();
                    flags |= 4;
                }
                "timestamp" => {
                    self.take();
                    flags |= 8;
                }
                _ => return Ok(Act::Synproxy { mss, wscale, flags }),
            }
        }
    }

    /// A comparison, a map of verdicts, or a write of a field.
    fn relation(&mut self) -> Result<Act> {
        let start = self.here();
        let left = self.concat()?;
        if matches!(&left.node, Node::Binary(_, _, b) if !b.is_constant()) && self.is("==") {
            return self.fail(DONE);
        }
        match self.word() {
            "vmap" => {
                self.take();
                let to = self.map_target()?;
                let map = Node::Map(Box::new(left), Box::new(to));
                return Ok(Act::Verdict(self.expr(map, start)));
            }
            "set" => {
                self.take();
                self.names_protocols = true;
                let value = self.value();
                self.names_protocols = false;
                return Ok(Act::Set(left, value?));
            }
            _ => {}
        }
        let signs = [
            ("==", Rel::Eq),
            ("!=", Rel::Ne),
            ("<=", Rel::Le),
            (">=", Rel::Ge),
            ("<", Rel::Lt),
            (">", Rel::Gt),
            ("!", Rel::Not),
        ];
        let rel = signs.iter().find(|s| self.is(s.0)).map(|s| s.1);
        if rel.is_some() {
            self.take();
        }
        let rel = rel.unwrap_or(Rel::Implicit);
        let right = self.values()?;
        if self.is("/") {
            self.take();
            let mask_at = self.here();
            let mut masks = vec![self.concat_value()?];
            while self.eat(",") {
                masks.push(self.concat_value()?);
            }
            if masks.len() < 2 {
                return self.fail("comma");
            }
            let mask = self.expr(Node::List(masks), mask_at);
            let at = left.at;
            let masked = Expr::new(Node::Binary(Op::And, Box::new(left), Box::new(mask)), at);
            let rel = if rel == Rel::Implicit { Rel::Eq } else { rel };
            return Ok(Act::Match(rel, masked, right));
        }
        Ok(Act::Match(rel, left, right))
    }

    /// The set or the map after `map` or `vmap`.
    fn map_target(&mut self) -> Result<Expr> {
        if self.is("@") {
            self.set_name("@")
        } else if self.is("{") {
            let at = self.here();
            let elems = self.set_elements_of(true)?;
            Ok(self.expr(Node::Set(elems), at))
        } else if self.is("$") {
            self.variable()
        } else {
            self.fail("@ or '{' or '$'")
        }
    }
    fn map(&mut self, key: Expr) -> Result<Expr> {
        self.take();
        let at = key.at;
        let to = self.map_target()?;
        Ok(self.expr(Node::Map(Box::new(key), Box::new(to)), at))
    }

    /// The value of a statement: a constant, a field, a range, or a map.
    pub fn value(&mut self) -> Result<Expr> {
        let first = if self.is("[") { self.bracketed()? } else { self.concat()? };
        if self.is_word("map") {
            return self.map(first);
        }
        let start = first.at;
        let first = self.with_end(first, true)?;
        if !self.is(",") || !first.is_constant() {
            return Ok(first);
        }
        let mut list = vec![first];
        while self.is(",") {
            // `random,persistent` after an address is no list of values.
            self.take();
            list.push(self.concat()?);
        }
        Ok(self.expr(Node::List(list), start))
    }
    /// `[::1]`
    fn bracketed(&mut self) -> Result<Expr> {
        let is_address = matches!(self.ahead(1), Tok::Word(w) if w.parse::<std::net::Ipv6Addr>().is_ok());
        if !is_address || *self.ahead(2) != Tok::Sign("]") {
            return self.fail("");
        }
        let at = self.take().at;
        let mut inside = self.primary_value()?;
        self.need("]", "']'")?;
        inside.at = at.to(self.last);
        Ok(inside)
    }
    /// The length of a prefix, or the end of a range, that follows a value.
    fn with_end(&mut self, first: Expr, is_full: bool) -> Result<Expr> {
        let at = first.at;
        if self.is("/") {
            if let Tok::Number(_) = self.ahead(1) {
                self.take();
                let (n, _) = self.number()?;
                return Ok(self.expr(Node::Prefix(Box::new(first), n as u32), at));
            }
            return Ok(first);
        }
        if self.is("-") {
            self.take();
            let end = if self.is("[") {
                self.bracketed()?
            } else if is_full {
                self.basic(false)?
            } else {
                self.basic(true)?
            };
            return Ok(self.expr(Node::Range(Box::new(first), Box::new(end)), at));
        }
        Ok(first)
    }

    /// What a field is compared with: a set, one value, or several with commas between them.
    pub fn values(&mut self) -> Result<Expr> {
        let at = self.here();
        if self.is("{") {
            let elems = self.set_elements()?;
            return Ok(self.expr(Node::Set(elems), at));
        }
        if self.is("@") {
            return self.set_name("@");
        }
        let first = self.concat_value()?;
        if !self.is(",") {
            return Ok(first);
        }
        let mut list = vec![first];
        while self.eat(",") {
            list.push(self.concat_value()?);
        }
        Ok(self.expr(Node::List(list), at))
    }
    /// Values with periods between them, each of which may be a range or a prefix.
    fn concat_value(&mut self) -> Result<Expr> {
        let at = self.here();
        let first = self.simple_value()?;
        if !self.is(".") {
            return Ok(first);
        }
        let mut parts = vec![first];
        while self.is(".") {
            let dot = self.take().at;
            let part = self.simple_value()?;
            add_part(&mut parts, dot, part);
        }
        Ok(self.expr(Node::Concat(parts), at))
    }
    fn simple_value(&mut self) -> Result<Expr> {
        if self.is("[") {
            let inside = self.bracketed()?;
            return self.with_end(inside, false);
        }
        let first = self.basic(true)?;
        self.with_end(first, false)
    }

    pub fn set_elements(&mut self) -> Result<Vec<Elem>> {
        self.set_elements_of(false)
    }
    /// The elements between braces.
    fn set_elements_of(&mut self, is_map: bool) -> Result<Vec<Elem>> {
        self.need("{", "'{'")?;
        self.newlines();
        let mut elems = Vec::new();
        loop {
            // The value of a variable that is a set brings its elements.
            if self.is("$") {
                let before = elems.len();
                let key = self.simple_value()?;
                if let Node::Set(inside) = key.node {
                    elems.extend(inside);
                } else if self.is(".") {
                    let mut parts = vec![key];
                    while self.is(".") {
                        let dot = self.take().at;
                        let part = self.simple_value()?;
                        add_part(&mut parts, dot, part);
                    }
                    let at = parts[0].at;
                    let key = self.expr(Node::Concat(parts), at);
                    elems.push(self.element(key, is_map)?);
                } else {
                    elems.push(self.element(key, is_map)?);
                }
                let _ = before;
            } else {
                let at = self.here();
                let key = if self.is("*") {
                    self.take();
                    self.expr(Node::Any, at)
                } else if self.is("{") {
                    let inside = self.within(|p| p.set_elements_of(is_map))?;
                    elems.extend(inside);
                    self.newlines();
                    if self.eat(",") {
                        self.newlines();
                        if !self.is("}") {
                            continue;
                        }
                    }
                    self.need("}", "comma or '}'")?;
                    return Ok(elems);
                } else {
                    self.concat_value()?
                };
                elems.push(self.element(key, is_map)?);
            }
            self.newlines();
            if !self.eat(",") {
                break;
            }
            self.newlines();
            if self.is("}") {
                break;
            }
        }
        self.need("}", "comma or '}'")?;
        Ok(elems)
    }
    /// What follows the key of an element.
    fn element(&mut self, key: Expr, is_map: bool) -> Result<Elem> {
        let mut elem = Elem::new(key);
        loop {
            match self.word() {
                "timeout" => {
                    self.take();
                    // None at all is the usual one of the set, and `never` is none.
                    let is_never = self.is_word("never");
                    elem.timeout = Some(self.span_or_never()?).filter(|ms| *ms != 0 || is_never);
                }
                "expires" => {
                    self.take();
                    elem.expires = Some(self.span_or_never()?);
                }
                "comment" => elem.comment = Some(self.comment()?),
                _ => match self.counting()? {
                    Some(stmt) => elem.counters.push(stmt),
                    None => break,
                },
            }
        }
        if !self.is(":") {
            if is_map {
                return self.fail("colon");
            }
            return Ok(elem);
        }
        self.take();
        if matches!(self.word(), "jump" | "goto") && *self.ahead(1) == Tok::Sign("{") {
            self.take();
            return self.fail("string or last or '$'");
        }
        if let Some(verdict) = self.verdict("string or last or '$'")? {
            elem.data = Some(verdict);
            return Ok(elem);
        }
        elem.data = Some(self.concat_value()?);
        Ok(elem)
    }
    fn span_or_never(&mut self) -> Result<u64> {
        if self.eat_word("never") {
            return Ok(0);
        }
        self.span()
    }

    /// Fields with periods between them.
    pub fn concat(&mut self) -> Result<Expr> {
        let at = self.here();
        let first = self.basic(false)?;
        if !self.is(".") {
            return Ok(first);
        }
        let mut parts = vec![first];
        while self.is(".") {
            let dot = self.take().at;
            let part = self.basic(false)?;
            add_part(&mut parts, dot, part);
        }
        Ok(self.expr(Node::Concat(parts), at))
    }
    /// Values with the signs of arithmetic between them: `|` binds least, then `^`, `&`, and the
    /// shifts.
    pub fn basic(&mut self, only_values: bool) -> Result<Expr> {
        self.binary(&[&[("|", Op::Or)], &[("^", Op::Xor)], &[("&", Op::And)], &[("<<", Op::Left), (">>", Op::Right)]], only_values)
    }
    fn binary(&mut self, levels: &[&[(&str, Op)]], only_values: bool) -> Result<Expr> {
        let Some((level, tighter)) = levels.split_first() else {
            return if only_values { self.primary_value() } else { self.primary() };
        };
        let at = self.here();
        let mut left = self.binary(tighter, only_values)?;
        let mut signs = 0;
        while let Some((_, op)) = level.iter().find(|l| self.is(l.0)) {
            signs += 1;
            if signs > MOST_NESTED {
                return Err(self.too_deep());
            }
            self.take();
            // The name of a protocol is a value here, where no field of its header follows.
            let is_value = match (self.tok(), self.ahead(1)) {
                (Tok::Word(w), Tok::Word(next)) if VALUES.contains(&&w[..]) => {
                    Header::named(w).is_some_and(|h| h.field(next).is_none() && next != "option" && next != "chunk")
                }
                (Tok::Word(w), _) => VALUES.contains(&&w[..]) && Header::named(w).is_some(),
                _ => false,
            };
            let right = self.binary(tighter, only_values || is_value)?;
            left = self.expr(Node::Binary(*op, Box::new(left), Box::new(right)), at);
        }
        Ok(left)
    }

    fn primary_value(&mut self) -> Result<Expr> {
        let at = self.here();
        match self.tok().clone() {
            Tok::Word(w) if !is_keyword(&w) || VALUES.contains(&&w[..]) => {
                self.take();
                Ok(Expr::new(Node::Symbol(w), at))
            }
            Tok::Number(n) => {
                self.take();
                Ok(Expr::new(Node::Symbol(n), at))
            }
            Tok::Quoted(text) => {
                self.take();
                Ok(Expr::new(text_node(&text), at))
            }
            Tok::Wild(text) => {
                self.take();
                Ok(Expr::new(text_node(&text), at))
            }
            Tok::Sign("$") => self.variable(),
            Tok::Sign("(") => {
                self.take();
                let mut inside = self.within(Self::values)?;
                self.need(")", "')'")?;
                inside.at = at.to(self.last);
                Ok(inside)
            }
            _ => self.fail(""),
        }
    }

    /// A field, a key, or a value.
    pub fn primary(&mut self) -> Result<Expr> {
        let at = self.here();
        let word = match self.tok().clone() {
            Tok::Word(w) => w,
            Tok::Sign("@") => {
                self.take();
                return self.raw(at, None);
            }
            Tok::Sign("(") => {
                self.take();
                let mut inside = self.within(Self::concat)?;
                self.need(")", "')'")?;
                inside.at = at.to(self.last);
                return Ok(inside);
            }
            _ => return self.primary_value(),
        };
        match &word[..] {
            "meta" => {
                self.take();
                let word = match self.tok() {
                    Tok::Word(w) => w.clone(),
                    _ => return self.fail(""),
                };
                let Some(key) = proto::meta(&word) else {
                    let known: Vec<_> = proto::META.iter().map(|k| k.word).collect();
                    let what = format!("syntax error, unexpected {word}, known keys are {}", known.join(", "));
                    return Err(Trouble::new(at.to(self.here()), what));
                };
                self.take();
                Ok(self.expr(Node::Meta(key), at))
            }
            "ipsec" if matches!(self.ahead(1), Tok::Word(w) if w == "in" || w == "out") => self.ipsec(),
            w if UNQUALIFIED.contains(&w) => {
                self.take();
                let key = proto::meta(w).unwrap_or(&proto::META[0]);
                Ok(self.expr(Node::Meta(key), at))
            }
            "ct" => self.ct(),
            "fib" => self.fib(),
            "socket" => {
                self.take();
                let Some(key) = proto::SOCKET.iter().find(|k| k.word == self.word()) else {
                    return self.fail("mark or transparent or wildcard or cgroupv2");
                };
                self.take();
                let mut level = 0;
                if key.number == 3 {
                    self.need_word("level")?;
                    level = self.number()?.0 as u32;
                }
                Ok(self.expr(Node::Socket(key, level), at))
            }
            "osf" => {
                self.take();
                let mut ttl = 0;
                if self.eat_word("ttl") {
                    ttl = match self.word() {
                        "loose" => 1,
                        "skip" => 2,
                        _ => return Err(Trouble::new(self.here(), "invalid ttl option")),
                    };
                    self.take();
                }
                let version = match self.word() {
                    "name" => false,
                    "version" => true,
                    _ => return self.fail("name or version"),
                };
                self.take();
                Ok(self.expr(Node::Osf { ttl, version }, at))
            }
            "ipsec" => self.ipsec(),
            "numgen" => {
                self.take();
                let random = match self.word() {
                    "inc" => false,
                    "random" => true,
                    _ => return self.fail("random or inc"),
                };
                self.take();
                let (modulus, offset) = self.modulus()?;
                Ok(self.expr(Node::Numgen { random, modulus, offset }, at))
            }
            "jhash" => {
                self.take();
                let of = self.concat()?;
                self.need_word("mod")?;
                let modulus = self.number()?.0 as u32;
                let seed = if self.eat_word("seed") { Some(self.number()?.0 as u32) } else { None };
                let offset = if self.eat_word("offset") { self.number()?.0 as u32 } else { 0 };
                Ok(self.expr(Node::Jhash { of: Box::new(of), modulus, seed, offset }, at))
            }
            "symhash" => {
                self.take();
                let (modulus, offset) = self.modulus()?;
                Ok(self.expr(Node::Symhash { modulus, offset }, at))
            }
            "rt" => self.rt(),
            "exthdr" => {
                self.take();
                let known = ["hbh", "frag", "rt", "dst", "mh"];
                if !known.contains(&self.word()) {
                    return self.fail("");
                }
                let word = self.word().to_string();
                self.take();
                let extra = Extra::named(proto::IPV6, &word);
                Ok(self.expr(extra.map_or(Node::Any, presence), at))
            }
            "hbh" | "rt0" | "rt2" | "srh" | "frag" | "dst" | "mh" => {
                self.take();
                self.extension(&word, at)
            }
            w => match Header::named(w) {
                Some(header) if self.names_protocols && matches!(w, "ip" | "ip6" | "arp" | "vlan" | "ether")
                    && !matches!(self.ahead(1), Tok::Word(w) if header.field(w).is_some() || w == "option") => self.primary_value(),
                Some(header) => {
                    self.take();
                    self.header(header, at, None)
                }
                None => self.primary_value(),
            },
        }
    }

    fn modulus(&mut self) -> Result<(u32, u32)> {
        self.need_word("mod")?;
        let modulus = self.number()?.0 as u32;
        let offset = if self.eat_word("offset") { self.number()?.0 as u32 } else { 0 };
        Ok((modulus, offset))
    }

    /// `nh,16,8` after an at sign.
    fn raw(&mut self, at: Span, tunnel: Option<&'static Header>) -> Result<Expr> {
        let name = self.word().to_string();
        let base = match &name[..] {
            "ll" => proto::LINK,
            "nh" => proto::NETWORK,
            "th" => proto::TRANSPORT,
            "ih" => proto::INNER,
            _ => {
                if name.is_empty() {
                    return self.fail("string or th");
                }
                let at = self.here();
                return Err(Trouble::new(at, "unknown raw payload base"));
            }
        };
        self.take();
        self.need(",", "comma")?;
        let offset = self.number()?.0 as u32;
        self.need(",", "comma")?;
        let bits = self.number()?.0 as u32;
        Ok(self.expr(Node::Payload(raw_payload(base, offset, bits, tunnel)), at))
    }

    /// A field of a header, or something inside a tunnel.
    fn header(&mut self, header: &'static Header, at: Span, tunnel: Option<&'static Header>) -> Result<Expr> {
        let word = self.word().to_string();
        let next_is_option = matches!((header.name, &word[..]), ("tcp" | "ip" | "dccp", "option"));
        if next_is_option {
            let start = self.take().at;
            return match header.name {
                "tcp" => self.tcp_option(at.to(start)),
                "dccp" => {
                    let kind = self.number()?.0 as u8;
                    Ok(self.expr(presence_of(None, proto::DCCP_OPTION, kind), at))
                }
                _ => {
                    let word = self.word().to_string();
                    let Some(extra) = Extra::named(proto::IP_OPTION, &word) else {
                        return self.fail("lsrr or rr or ssrr or ra");
                    };
                    self.take();
                    let field = extra.field(self.word());
                    if field.is_some() {
                        self.take();
                    }
                    Ok(self.expr(field.map_or_else(|| presence(extra), |f| extra_field(Some(extra), f)), at))
                }
            };
        }
        if header.name == "sctp" && word == "chunk" {
            self.take();
            let word = self.word().to_string();
            let Some(extra) = Extra::named(proto::SCTP_CHUNK, &word) else { return self.fail("") };
            self.take();
            let field = extra.field(self.word());
            if field.is_some() {
                self.take();
            }
            return Ok(self.expr(field.map_or_else(|| presence(extra), |f| extra_field(Some(extra), f)), at));
        }
        if header.name == "arp" && matches!(&word[..], "saddr" | "daddr") {
            self.take();
            let kind = match self.word() {
                "ip" => "ip",
                "ether" => "ether",
                _ => return self.fail("ether or ip"),
            };
            self.take();
            let field = header.field(&format!("{word} {kind}"));
            return Ok(self.expr(field_of(header, field.unwrap_or(0), tunnel), at));
        }
        if let Some(field) = header.field(&word) {
            self.take();
            return Ok(self.expr(field_of(header, field, tunnel), at));
        }
        if tunnel.is_none() && header.is_tunnel() {
            if let Some(inner) = Header::named(&word) {
                self.take();
                return self.header(inner, at, Some(header));
            }
        }
        let expecting = match header.name {
            "udp" => "length or checksum or sport or dport",
            "udplite" => "checksum or sport or dport or csumcov",
            "th" => "sport or dport",
            "esp" => "sequence or spi",
            "comp" => "nexthdr or flags or cpi",
            "igmp" => "type or checksum or mrt or group",
            "ether" => "type or saddr or daddr",
            _ => "",
        };
        self.fail(expecting)
    }

    /// What follows `tcp option`.
    fn tcp_option(&mut self, at: Span) -> Result<Expr> {
        let group = proto::TCP_OPTION;
        let raw = |kind: u8, at: u32, bits: u32, field: Option<usize>| {
            Node::Exthdr(Exthdr { extra: None, group, kind, field, at, bits, present: false })
        };
        if self.eat("@") {
            let kind = self.number()?.0 as u8;
            self.need(",", "comma")?;
            let offset = self.number()?.0 as u32;
            self.need(",", "comma")?;
            let bits = self.number()?.0 as u32;
            return Ok(self.expr(raw_option(kind, offset, bits), at));
        }
        if let Tok::Number(_) = self.tok() {
            let kind = self.number()?.0 as u8;
            if self.eat_word("length") {
                return Ok(self.expr(raw(kind, 8, 8, Some(1)), at));
            }
            let extra = proto::EXTRAS.iter().find(|e| e.group == group && e.kind == kind);
            return Ok(self.expr(presence_of(extra, group, kind), at));
        }
        let word = self.word().to_string();
        let Some(extra) = Extra::named(group, &word) else { return self.fail("") };
        self.take();
        let field = extra.field(self.word()).filter(|_| self.word() != "kind");
        if field.is_some() {
            self.take();
        }
        Ok(self.expr(field.map_or_else(|| presence(extra), |f| extra_field(Some(extra), f)), at))
    }

    /// A field of an extension header of IPv6.
    fn extension(&mut self, name: &str, at: Span) -> Result<Expr> {
        let extra = Extra::named(proto::IPV6, name);
        let mut field = self.word().to_string();
        let is_list = matches!((name, &field[..]), ("rt0", "addr") | ("srh", "sid"));
        let expecting = match name {
            "rt0" | "rt2" => "addr",
            "srh" => "flags or last-entry or tag or sid",
            "hbh" | "dst" => "nexthdr or hdrlength",
            _ => "",
        };
        if matches!(name, "rt0" | "rt2") && field != "addr" {
            return self.fail(expecting);
        }
        if is_list {
            self.take();
            self.need("[", "'['")?;
            let n = self.number()?.0;
            field = format!("{field}[{n}]");
            if !self.is("]") {
                return self.fail("']'");
            }
        }
        let Some(index) = extra.and_then(|e| e.field(&field)) else {
            return self.fail(expecting);
        };
        self.take();
        Ok(self.expr(extra_field(extra, index), at))
    }

    fn rt(&mut self) -> Result<Expr> {
        let at = self.take().at;
        let word = self.word().to_string();
        let key = match &word[..] {
            "classid" => 0,
            "nexthop" => 1,
            "mtu" => 3,
            "ipsec" => 4,
            "ip" | "ip6" => {
                self.take();
                if self.word() != "nexthop" {
                    return self.fail("nexthop");
                }
                self.take();
                let key = &proto::RT[if word == "ip" { 1 } else { 2 }];
                return Ok(self.expr(Node::Rt(key), at));
            }
            _ => return self.extension("rt", at),
        };
        self.take();
        let mut expr = self.expr(Node::Rt(&proto::RT[key]), at);
        if key == 1 {
            // Without a family, that of the table or the rule decides.
            expr.ty = Ty::one(&crate::types::INVALID, 0);
        }
        Ok(expr)
    }

    fn ct(&mut self) -> Result<Expr> {
        let at = self.take().at;
        let dir = match self.word() {
            "original" => Some(0),
            "reply" => Some(1),
            _ => None,
        };
        if dir.is_some() {
            self.take();
        }
        let mut word = self.word().to_string();
        if dir.is_some() && matches!(&word[..], "ip" | "ip6") {
            self.take();
            word = format!("{word} {}", self.word());
        }
        let expecting = match (dir, &word[..]) {
            (Some(_), w) if w.starts_with("ip") => "saddr or daddr",
            _ => "",
        };
        let with_way = ["saddr", "daddr", "proto-src", "proto-dst"];
        let either = ["l3proto", "protocol", "packets", "bytes", "avgpkt", "zone"];
        let known = CT.iter().find(|k| k.word == word).filter(|k| match dir {
            Some(_) => with_way.contains(&k.word) || either.contains(&k.word) || k.word.starts_with("ip"),
            None => k.word.starts_with("proto-") || !with_way.contains(&k.word) && !k.word.starts_with("ip"),
        });
        let Some(key) = known else { return self.fail(expecting) };
        self.take();
        Ok(self.expr(Node::Ct(key, dir), at))
    }

    fn fib(&mut self) -> Result<Expr> {
        let at = self.take().at;
        let words = [("saddr", 1), ("daddr", 2), ("mark", 4), ("iif", 8), ("oif", 16)];
        let mut flags = 0;
        loop {
            let Some(flag) = words.iter().find(|w| w.0 == self.word()) else { return self.fail("") };
            flags |= flag.1;
            self.take();
            if !self.eat(".") {
                break;
            }
        }
        let result = match self.word() {
            "oif" => 1,
            "oifname" => 2,
            "type" => 3,
            _ => return self.fail("type or oif or oifname"),
        };
        let bad = flags & 3 == 0 || flags & 3 == 3 || flags & 24 == 24;
        if bad {
            let what = if flags & 24 == 24 {
                "fib: cannot use both oif and iif"
            } else if flags & 3 == 3 {
                "fib: cannot use both daddr and saddr"
            } else {
                "fib: need either saddr or daddr"
            };
            return Err(Trouble::new(at.to(self.here()), what));
        }
        self.take();
        Ok(self.expr(Node::Fib { flags, result, check: false }, at))
    }

    fn ipsec(&mut self) -> Result<Expr> {
        let at = self.take().at;
        // `ipsec exists` is a key of `meta`.
        if matches!(self.word(), "exists" | "missing") {
            let key = proto::meta("ipsec").unwrap_or(&proto::META[0]);
            return Ok(self.expr(Node::Meta(key), at));
        }
        let out = match self.word() {
            "in" => false,
            "out" => true,
            _ => return self.fail("in or out"),
        };
        self.take();
        let spnum = if self.eat_word("spnum") { self.number()?.0 as u32 } else { 0 };
        let word = self.word().to_string();
        let key = match &word[..] {
            "reqid" => 5,
            "spi" => 6,
            "ip" | "ip6" => {
                self.take();
                let six = u32::from(word == "ip6");
                match self.word() {
                    "daddr" => 1 + six,
                    "saddr" => 3 + six,
                    _ => return self.fail("saddr or daddr"),
                }
            }
            _ => return self.fail("ip or ip6 or spi or reqid"),
        };
        self.take();
        Ok(self.expr(Node::Ipsec { out, spnum, key }, at))
    }
}

fn byte_factor(word: &str) -> Option<u64> {
    match word {
        "bytes" => Some(1),
        "kbytes" => Some(1 << 10),
        "mbytes" => Some(1 << 20),
        _ => None,
    }
}

/// Quoted text, or the beginning of a name that an asterisk ends.
pub fn text_node(text: &str) -> Node {
    if let Some(start) = text.strip_suffix("\\*") {
        return Node::Text(format!("{start}*"), false);
    }
    match text.strip_suffix('*') {
        Some(start) => Node::Text(start.into(), true),
        None => Node::Text(text.into(), false),
    }
}

pub fn field_of(header: &'static Header, field: usize, tunnel: Option<&'static Header>) -> Node {
    let f = &header.fields[field];
    Node::Payload(Payload { header: Some((header, field)), base: header.base, at: f.at, bits: f.bits, tunnel })
}

pub fn extra_field(extra: Option<&'static Extra>, field: usize) -> Node {
    let Some(extra) = extra else { return Node::Any };
    let f = &extra.fields[field];
    Node::Exthdr(Exthdr {
        extra: Some(extra),
        group: extra.group,
        kind: extra.kind,
        field: Some(field),
        at: f.at,
        bits: f.bits,
        present: false,
    })
}

/// Whether an extension header, an option, or a chunk is there at all, which its name without a
/// field asks.
pub fn presence(extra: &'static Extra) -> Node {
    presence_of(Some(extra), extra.group, extra.kind)
}
pub fn presence_of(extra: Option<&'static Extra>, group: u32, kind: u8) -> Node {
    Node::Exthdr(Exthdr { extra, group, kind, field: None, at: 0, bits: 8, present: true })
}

/// Bits of a packet by their place. Those of the two ports have names in every transport protocol.
pub fn raw_payload(base: u32, at: u32, bits: u32, tunnel: Option<&'static Header>) -> Payload {
    let header = match (base, at, bits) {
        (proto::TRANSPORT, 0 | 16, 16) => Some((&proto::TH, at as usize / 16)),
        _ => None,
    };
    Payload { header, base, at, bits, tunnel }
}

/// Bits of an option of TCP by their place, or the field that these bits are.
pub fn raw_option(kind: u8, at: u32, bits: u32) -> Node {
    let group = proto::TCP_OPTION;
    for extra in proto::EXTRAS.iter().filter(|e| e.group == group && e.kind == kind) {
        if let Some(field) = extra.fields.iter().position(|f| (f.at, f.bits) == (at, bits)) {
            return extra_field(Some(extra), field);
        }
    }
    Node::Exthdr(Exthdr { extra: None, group, kind, field: None, at, bits, present: false })
}
