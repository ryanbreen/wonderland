//! From the statements of a rule to the steps that the kernel runs. A field needs its header, so a
//! check of the protocol comes before it unless the rule has one already.
use crate::ast::*;
use crate::elems::{self, Item, Shape};
use crate::layers::*;
use crate::kx::{self, Bits, Data, Dynset, Goal, Kx, Nat, Verdict, Way};
use crate::names::Names;
use crate::proto::{self, family_word, Header, GENEVE, GRE, GRETAP, ICMP, IP, IP6, UDP, VLAN, VXLAN};
use crate::types::{self, bytes, Order, Ref, Value};

/// The fields of a tunnel's own header.
const TUNNEL: u32 = 4;

/// What a rule needs that has no name of its own. It is made before the rule.
#[derive(Clone, Debug)]
pub enum Made {
    Set(Box<Set>, u32, Vec<Item>),
    Chain(u32),
    /// A rule of the chain with this number.
    Rule(u32, Vec<Step>, Rule),
}

#[derive(Clone, Debug)]
pub struct Step {
    pub kx: Kx,
    pub at: Span,
    joins: Joins,
}

/// Whether a step belongs to a comparison that one of the bytes beside them may join.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Joins {
    No,
    Yes,
    /// The value says which header follows, so what joins it moves to its place.
    Key,
}

/// What the rest of the ruleset has, as far as a rule asks for it.
pub trait World {
    fn names(&self) -> &Names;
    fn set(&self, family: u8, table: &str, name: &str) -> Option<Set>;
    /// The words of a message about a set that is not there.
    fn no_set(&self, family: u8, table: &str, name: &str) -> String;
}

pub struct Maker<'a> {
    pub world: &'a dyn World,
    pub family: u8,
    pub table: String,
    layers: Layers,
    inner: Option<Layers>,
    pub steps: Vec<Step>,
    /// The steps where a statement stands that is not a match.
    breaks: Vec<usize>,
    /// Where the network and the transport protocol were said, for messages about them.
    net_at: Span,
    /// The fields that were compared with one value, and where.
    compared: Vec<(u32, u32, Span)>,
    transport_at: Span,
    stmt_at: Span,
    /// The rule has written to the packet, so a check of it stays where it is needed.
    wrote: bool,
    /// Fields stand for their types alone, as after `typeof`: no header has to be there.
    pub is_free: bool,
    /// The bits that the constants of a value may have, where it goes to a longer place.
    room: u32,
    pub made: Vec<Made>,
    /// The number of the next set and of the next chain without a name.
    pub next: &'a mut (u32, u32),
    at: Span,
}

/// Where a value goes: the first of its four-byte words, counted from register 1.
type Slot = u32;

fn register(slot: Slot) -> u32 {
    if slot % 4 == 0 { 1 + slot / 4 } else { 8 + slot }
}

/// A field in a register: what its bits are.
#[derive(Clone, Copy, Debug)]
struct Loaded {
    /// The bytes that were loaded.
    len: u32,
    /// How far the bits of a field that does not fill them are from the right end.
    shift: u32,
}

/// Bits that a match keeps and flips before it compares.
#[derive(Clone, Copy, Debug)]
struct Change {
    mask: u128,
    xor: u128,
}

impl Change {
    fn none(bits: u32) -> Self {
        Self { mask: types::most(bits), xor: 0 }
    }
    fn then(self, op: Op, n: u128) -> Self {
        match op {
            Op::And => Self { mask: self.mask & n, xor: self.xor & n },
            Op::Or => Self { mask: self.mask & !n, xor: self.xor & !n | n },
            _ => Self { mask: self.mask, xor: self.xor ^ n },
        }
    }
    fn keeps_all(self, bits: u32) -> bool {
        self.mask == types::most(bits)
    }
}

impl<'a> Maker<'a> {
    pub fn new(world: &'a dyn World, family: u8, table: &str, next: &'a mut (u32, u32)) -> Self {
        Self {
            world,
            family,
            table: table.into(),
            layers: Layers::new(family),
            inner: None,
            steps: Vec::new(),
            breaks: Vec::new(),
            net_at: Default::default(),
            compared: Vec::new(),
            transport_at: Span::default(),
            stmt_at: Span::default(),
            wrote: false,
            is_free: false,
            room: 0,
            made: Vec::new(),
            next,
            at: Span::default(),
        }
    }

    /// The steps of a rule.
    pub fn rule(&mut self, rule: &Rule) -> Result<Vec<Step>> {
        self.layers = Layers::new(self.family);
        self.inner = None;
        self.steps = Vec::new();
        self.breaks = vec![0];
        self.compared.clear();
        self.wrote = false;
        let mut end: Option<Span> = None;
        for stmt in &rule.stmts {
            if let Some(end) = end {
                return Err(Trouble::with(stmt.at, end, "Statement after terminal statement has no effect"));
            }
            self.at = stmt.at;
            self.stmt_at = stmt.at;
            self.inner = None;
            let is_match = matches!(stmt.act, Act::Match(..));
            if !is_match {
                self.breaks.push(self.steps.len());
            }
            self.act(&stmt.act)?;
            if let (false, Some(last)) = (is_match, self.breaks.last_mut()) {
                // The checks that a statement needs may join the comparisons before it.
                *last += self.steps[*last..].iter().take_while(|s| s.joins == Joins::Key).count();
            }
            if ends(&stmt.act) {
                end = Some(stmt.at);
            }
        }
        self.join();
        Ok(std::mem::take(&mut self.steps))
    }

    fn put(&mut self, kx: Kx) {
        self.steps.push(Step { kx, at: self.at, joins: Joins::No });
    }
    fn number(&mut self) -> u32 {
        self.next.0 += 1;
        self.next.0
    }

    /// One comparison instead of several where the bytes of the fields are neighbors. No other
    /// statement than a match stands between them.
    fn join(&mut self) {
        self.breaks.push(self.steps.len());
        let mut gone = Vec::new();
        for pair in self.breaks.clone().windows(2) {
            let mut fields: Vec<(u32, u32, u32, usize)> = Vec::new();
            for at in pair[0]..pair[1].saturating_sub(1) {
                let two = &self.steps[at..at + 2];
                if let (Kx::Payload { base, offset, len, .. }, Kx::Cmp { op: 0, .. }) = (&two[0].kx, &two[1].kx) {
                    if two[0].joins != Joins::No && two[1].joins != Joins::No {
                        fields.push((*base, *offset, *len, at));
                    }
                }
            }
            fields.sort_by_key(|f| (f.0, f.1));
            let mut last: Option<(u32, u32, u32, usize)> = None;
            for next in fields {
                let Some(first) = last.replace(next) else { continue };
                let len = first.2 + next.2;
                // Up to four bytes are compared fastest, so two short ones stay as they are.
                let fits = len <= 4 || (len <= 16 && (first.2 > 4 || next.2 > 4));
                if first.0 != next.0 || first.1 + first.2 != next.1 || !fits {
                    continue;
                }
                let value: Vec<u8> = [first.3, next.3].iter().flat_map(|at| match &self.steps[at + 1].kx {
                    Kx::Cmp { value, .. } => value.clone(),
                    _ => Vec::new(),
                }).collect();
                let (stays, goes) = if self.steps[next.3].joins == Joins::Key { (next.3, first.3) } else { (first.3, next.3) };
                self.steps[stays].kx = Kx::Payload { reg: 1, base: first.0, offset: first.1, len };
                self.steps[stays + 1].kx = Kx::Cmp { reg: 1, op: 0, value };
                gone.extend([goes, goes + 1]);
                last = Some((first.0, first.1, len, stays));
            }
        }
        let mut at = 0;
        self.steps.retain(|_| {
            at += 1;
            !gone.contains(&(at - 1))
        });
    }

    // The headers.

    fn layers(&mut self, tunnel: Option<&'static Header>) -> &mut Layers {
        match tunnel {
            Some(_) => self.inner.get_or_insert_with(|| Layers::new(7)),
            None => &mut self.layers,
        }
    }
    /// Load something small and compare it with a number.
    fn check(&mut self, load: Kx, value: Vec<u8>, tunnel: Option<&'static Header>) {
        self.put(within(tunnel, load));
        self.put(Kx::Cmp { reg: 1, op: 0, value });
        self.joined(Joins::Key);
    }
    /// The last two steps are a comparison that others may join.
    fn joined(&mut self, how: Joins) {
        let count = self.steps.len();
        self.steps[count - 2..].iter_mut().for_each(|s| s.joins = how);
    }
    /// A check of a field that an earlier statement compares with something else can't hold.
    fn agrees(&self, base: u32, at: u32, field_at: Span, tunnel: Option<&'static Header>) -> Result<()> {
        match self.compared.iter().find(|c| (c.0, c.1) == (base, at) && tunnel.is_none()) {
            Some(found) => Err(Trouble::with(found.2, field_at, "conflicting statements")),
            None => Ok(()),
        }
    }
    fn check_ether(&mut self, offset: u32, key: u32, tunnel: Option<&'static Header>) {
        let load = Kx::Payload { reg: 1, base: proto::LINK, offset, len: 2 };
        self.check(load, (key as u16).to_be_bytes().to_vec(), tunnel);
    }

    fn need_link(&mut self, header: &'static Header, at: Span, tunnel: Option<&'static Header>) -> Result<()> {
        if self.layers(tunnel).no_link() {
            let what = format!("conflicting link layer protocols specified: unknown vs. {}", header.name);
            return Err(Trouble::new(at, what));
        }
        if !self.layers(tunnel).has_link() {
            self.check(Kx::Meta(Way::To(1), IIFTYPE), 1u16.to_ne_bytes().to_vec(), tunnel);
            self.layers(tunnel).is_ethernet();
        }
        Ok(())
    }
    fn need_vlan(&mut self, at: Span, tunnel: Option<&'static Header>) -> Result<()> {
        self.need_link(&VLAN, at, tunnel)?;
        if !self.layers(tunnel).has_tag() {
            self.agrees(proto::LINK, 96, at, tunnel)?;
            self.check_ether(12, VLAN.key, tunnel);
            self.layers(tunnel).is_tagged();
        }
        Ok(())
    }
    fn need_net(&mut self, header: &'static Header, at: Span, by_type: bool, tunnel: Option<&'static Header>) -> Result<()> {
        let family = self.family;
        let family_of_rule = family;
        let layers = self.layers(tunnel).clone();
        if let Some(known) = layers.other_net(header) {
            let what = format!("conflicting network layer protocols specified: {} vs. {}", known.name, header.name);
            return Err(Trouble::new(at, what));
        }
        if layers.sure_net().is_some() {
            return Ok(());
        }
        if family != 7 && tunnel.is_none() && layers.no_link() {
            return Err(Trouble::new(at, format!("conflicting protocols specified: unknown vs. {}", header.name)));
        }
        let is_bridge = tunnel.is_some() || family == 7;
        let check = layers.check_of(family, header, by_type, tunnel);
        match check {
            Check::Tagged => {
                if !by_type {
                    self.agrees(proto::LINK, 128, at, tunnel)?;
                }
                self.check_ether(16, header.key, tunnel);
            }
            Check::Protocol => {
                let key = (header.key as u16).to_be_bytes().to_vec();
                self.check(Kx::Meta(Way::To(1), PROTOCOL), key, tunnel);
            }
            Check::Ether if is_bridge => {
                self.check_ether(12, header.key, tunnel);
                self.compared.push((proto::LINK, 96, at));
            }
            Check::Ether => {
                if !by_type {
                    self.agrees(proto::LINK, 96, at, tunnel)?;
                }
                self.check_ether(12, header.key, tunnel);
                self.compared.push((proto::LINK, 96, at));
            }
            Check::Family => {
                let family = match header.id {
                    12 => 2,
                    13 => 10,
                    _ => {
                        let what = format!("conflicting protocols specified: inet vs. {}", header.name);
                        return Err(Trouble::new(at, what));
                    }
                };
                self.check(Kx::Meta(Way::To(1), NFPROTO), vec![family], tunnel);
            }
        }
        self.layers(tunnel).is_checked(if is_bridge { 7 } else { family_of_rule }, header, check);
        self.net_at = at;
        Ok(())
    }
    fn need_transport(&mut self, header: &'static Header, at: Span, tunnel: Option<&'static Header>) -> Result<()> {
        if header.key == 0 {
            return Ok(());
        }
        if self.family == 3 && tunnel.is_none() {
            let what = format!("conflicting protocols specified: arp vs. {}", header.name);
            return Err(Trouble::new(at, what));
        }
        let layers = self.layers(tunnel).clone();
        let name = |n: u32| Header::transport(n).map_or("unknown", |h| h.name);
        if let Some(known) = layers.other_transport(header.key) {
            let what = if layers.has_several_transports() { "protocols" } else { "transport layer protocols" };
            return Err(Trouble::new(at, format!("conflicting {what} specified: {} vs. {}", name(known), header.name)));
        }
        if layers.sure_transport().is_some() {
            return Ok(());
        }
        if let Some(net) = layers.other_net(&IP).and(layers.other_net(&IP6)) {
            return Err(Trouble::new(at, format!("conflicting protocols specified: {} vs. {}", net.name, header.name)));
        }
        let below = match header.id {
            4 | 5 => Some(&IP),
            14 => Some(&IP6),
            _ => None,
        };
        if let (Some(below), None) = (below, layers.sure_net()) {
            self.need_net(below, at, true, tunnel).map_err(|trouble| {
                trouble.before(Trouble::new(at, "ambiguous payload specification: no network layer protocol specified"))
            })?;
        }
        self.check(Kx::Meta(Way::To(1), L4PROTO), vec![header.key as u8], tunnel);
        self.layers(tunnel).is_transport(header.key);
        self.transport_at = at;
        Ok(())
    }
    /// The checks that a field needs before it means what its name says.
    fn need(&mut self, p: &Payload, at: Span) -> Result<()> {
        if self.is_free {
            return Ok(());
        }
        if let Some(tunnel) = p.tunnel {
            self.need_tunnel(tunnel, at)?;
        }
        let Some((header, field)) = p.header else { return Ok(()) };
        if header.is_tunnel() && p.tunnel.is_none() {
            return self.need_tunnel(header, at);
        }
        match header.base {
            proto::LINK if header == &VLAN => self.need_vlan(at, p.tunnel)?,
            proto::LINK => self.need_link(header, at, p.tunnel)?,
            proto::NETWORK => self.need_net(header, at, false, p.tunnel)?,
            _ => self.need_transport(header, at, p.tunnel)?,
        }
        // Some fields of ICMP exist only in messages of some types.
        let types = icmp_types(header, field);
        if types.is_empty() {
            return Ok(());
        }
        let known = self.layers(p.tunnel).icmp.clone();
        if are_all(&known, types) {
            return Ok(());
        }
        if let Some(first) = known.first() {
            if !known.iter().any(|t| types.iter().any(|n| u32::from(*n) == *t)) {
                // An answer counts as its request.
                let has = match *first {
                    0 if header == &ICMP => 8,
                    129 if header != &ICMP => 128,
                    n => n,
                };
                return Err(Trouble::new(at, format!("incompatible icmp match: rule has {has}, need {}", types[0])));
            }
        }
        self.agrees(proto::TRANSPORT, 0, at, p.tunnel)?;
        let whole = std::mem::replace(&mut self.at, at);
        let done = self.need_types(p, header, types);
        self.at = whole;
        done
    }
    fn need_types(&mut self, p: &Payload, header: &'static Header, types: &'static [u8]) -> Result<()> {
        self.layers(p.tunnel).icmp = types.iter().map(|n| u32::from(*n)).collect();
        let load = Kx::Payload { reg: 1, base: proto::TRANSPORT, offset: 0, len: 1 };
        if let [one] = types {
            self.check(load, vec![*one], p.tunnel);
            return Ok(());
        }
        self.put(within(p.tunnel, load));
        let ty = Ty::one(if header == &ICMP { &types::ICMP_TYPE } else { &types::ICMPV6_TYPE }, 8);
        let key = Payload { header: Some((header, 0)), base: header.base, at: 0, bits: 8, tunnel: p.tunnel };
        let elems = types.iter().map(|n| Elem::new(Expr::typed(Node::Number(u128::from(*n)), ty.clone()))).collect();
        let key = Expr::typed(Node::Payload(key), ty);
        let (set, set_id) = self.nameless(Span::default(), &key, None, 0, elems, 0)?;
        self.put(Kx::Lookup { set, set_id, reg: 1, dreg: None, not: false });
        Ok(())
    }
    fn no_other(&self, wanted: &Header, at: Span) -> Result<()> {
        match self.layers.other_net(wanted) {
            Some(net) => Err(Trouble::new(at, format!("cannot use exthdr with {}", net.name))),
            None => Ok(()),
        }
    }
    /// Make the check of the network protocol before everything else in the rule. A type in the
    /// header of Ethernet, or behind the tag of a VLAN, is looked at where that header is known.
    fn first_net(&mut self, header: &'static Header, at: Span, by_type: bool) -> Result<()> {
        match self.layers.check_of(self.family, header, by_type, None) {
            Check::Tagged | Check::Ether if self.family != 7 => {
                // What the rule says of the type before stands beside this check.
                let compared = std::mem::take(&mut self.compared);
                let done = self.need_net(header, at, by_type, None);
                self.compared.splice(..0, compared);
                done
            }
            Check::Tagged => self.need_net(header, at, by_type, None),
            _ => self.first(|m| m.need_net(header, at, by_type, None)),
        }
    }
    /// Make a check that stands before everything else in the rule.
    fn first(&mut self, make: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        if self.wrote {
            return make(self);
        }
        let from = self.steps.len();
        make(self)?;
        let count = self.steps.len() - from;
        self.steps.rotate_right(count);
        self.breaks.iter_mut().skip(1).for_each(|b| *b += count);
        Ok(())
    }
    fn need_tunnel(&mut self, tunnel: &'static Header, at: Span) -> Result<()> {
        if tunnel == &GRE || tunnel == &GRETAP {
            return self.need_transport(&GRE, at, None);
        }
        if !self.layers.asks_transport {
            return Err(Trouble::new(at, "no transport protocol specified"));
        }
        self.need_transport(&UDP, at, None)
    }

    /// Remember what a comparison says about the headers.
    fn learn(&mut self, left: &Expr, right: &Expr) {
        let tunnel = match left.node {
            Node::Payload(p) => p.tunnel,
            _ => None,
        };
        let family = if tunnel.is_some() { 7 } else { self.family };
        let before = (self.layers.sure_net(), self.layers.sure_transport());
        self.layers(tunnel).asks(left);
        let values: Vec<u32> = match &right.node {
            Node::Number(n) => vec![*n as u32],
            Node::Set(elems) if left.ty.0.len() == 1 => {
                let values = elems.iter().map(|e| elems::key(self, &e.key, &left.ty).ok()?.number().map(|n| n as u32));
                values.collect::<Option<_>>().unwrap_or_default()
            }
            _ => Vec::new(),
        };
        if !values.is_empty() {
            self.layers(tunnel).learn(family, left, &values);
        }
        if self.layers.sure_net() != before.0 {
            self.net_at = self.stmt_at;
        }
        if self.layers.sure_transport() != before.1 {
            self.transport_at = self.stmt_at;
        }
    }

    // Expressions.

    /// Give an expression that a packet decides its type, and check the headers that it needs.
    pub fn field(&mut self, e: &Expr) -> Result<Expr> {
        let mut out = e.clone();
        let one = |ty: Ref, bits: u32| Ty::one(ty, bits);
        match &e.node {
            Node::Payload(p) => {
                self.need(p, e.at)?;
                out.ty = field_type(p);
            }
            Node::Exthdr(x) => {
                match x.group {
                    _ if self.is_free => {}
                    proto::IPV6 => {
                        self.no_other(&IP6, e.at)?;
                        self.first_net(&IP6, e.at, true)?;
                    }
                    proto::IP_OPTION => {
                        self.no_other(&IP, e.at)?;
                        self.first_net(&IP, e.at, true)?;
                    }
                    _ => {}
                }
                out.ty = exthdr_type(x);
            }
            Node::Meta(key) => {
                if key.number == NFPROTO && self.family != 1 {
                    return Err(Trouble::new(e.at, "meta nfproto is only useful in the inet family"));
                }
                out.ty = one(key.ty, key.bits);
            }
            Node::Ct(key, dir) => {
                out.ty = one(key.ty, key.bits);
                if matches!(key.number, 8 | 9) {
                    out.ty = match self.layers.sure_net() {
                        Some(net) if net == &IP => one(&types::IPV4_ADDR, 32),
                        Some(net) if net == &IP6 => one(&types::IPV6_ADDR, 128),
                        _ => {
                            let what = "cannot determine ip protocol version, use \"ip saddr\" or \"ip6 saddr\" instead";
                            return Err(Trouble::new(e.at, what));
                        }
                    };
                }
                let wanted = match key.number {
                    19 | 20 => &IP,
                    21 | 22 => &IP6,
                    _ => return Ok(out),
                };
                let _ = dir;
                if let Some(net) = self.layers.other_net(wanted).filter(|n| *n != Header::UNKNOWN) {
                    let what = format!("conflicting protocols specified: {} vs. {}", net.name, wanted.name);
                    return Err(Trouble::with(e.at, self.net_at, what));
                }
            }
            Node::Fib { result, check, .. } => out.ty = fib_type(*result, *check),
            Node::Rt(key) => {
                out.ty = one(key.ty, key.bits);
                // Without a word for the family, the parser leaves a type that is not valid.
                if key.word == "nexthop" && e.ty.0.len() == 1 && e.ty.first().bits == 0 {
                    let at = match self.layers.sure_net() {
                        Some(net) if net == &IP => 1,
                        Some(net) if net == &IP6 => 2,
                        _ => {
                            let what = "cannot determine ip protocol version, use \"ip nexthop\" or \"ip6 nexthop\" instead";
                            return Err(Trouble::new(e.at, what));
                        }
                    };
                    let key = &proto::RT[at];
                    out.node = Node::Rt(key);
                    out.ty = one(key.ty, key.bits);
                } else if key.word == "nexthop" {
                    if key.number == 2 && self.family == 2 {
                        return Err(Trouble::new(e.at, "ip6 nexthop will not match"));
                    }
                    // What the rule knows of the packet decides more than the word.
                    if self.layers.sure_net() == Some(&IP6) {
                        out.node = Node::Rt(&proto::RT[2]);
                        out.ty = one(&types::IPV6_ADDR, 128);
                    }
                }
            }
            Node::Jhash { of, modulus, seed, offset } => {
                let of = Box::new(self.field(of)?);
                out.node = Node::Jhash { of, modulus: *modulus, seed: *seed, offset: *offset };
                out.ty = one(&types::HOST_INTEGER, 32);
                self.fits_modulus(e, *modulus, *offset)?;
            }
            Node::Numgen { modulus, offset, .. } | Node::Symhash { modulus, offset } => {
                self.fits_modulus(e, *modulus, *offset)?;
                out.ty = one(&types::HOST_INTEGER, 32);
            }
            Node::Socket(..) | Node::Osf { .. } | Node::Ipsec { .. } => out.ty = plain_type(&e.node),
            Node::Binary(op, a, b) => {
                let a = self.field(a)?;
                if !b.is_constant() {
                    let b = self.field(b)?;
                    out.ty = a.ty.clone();
                    out.node = Node::Binary(*op, Box::new(a), Box::new(b));
                    return Ok(out);
                }
                let part = a.part();
                let by = matches!(op, Op::Left | Op::Right);
                let part = if by {
                    Part { ty: &types::HOST_INTEGER, bits: 32 }
                } else {
                    Part { bits: part.bits.max(if part.ty.is_text() { 0 } else { self.room }), ..part }
                };
                let b = constant_of(self.world.names(), b, part, true)?;
                if by && b.number().is_some_and(|n| n >= u128::from(a.part().bits.max(32))) {
                    let what = format!("{} shift of {} bits is undefined for type of {} bits width",
                        if *op == Op::Left { "Left" } else { "Right" }, b.number().unwrap_or(0), a.part().bits);
                    return Err(Trouble::new(e.at, what));
                }
                out.ty = a.ty.clone();
                // What moves bits works on all bytes that were read, as a number of this machine, and
                // any of their bits may be set then.
                if by && a.ty.0.len() == 1 {
                    let bits = room(&a) as u32 * 8;
                    let is_turned = bits > 8 && order_of(a.part()) == Order::Big || a.part().len() < room(&a);
                    out.ty = Ty::one(if is_turned { &types::HOST_INTEGER } else { a.part().ty }, bits);
                }
                out.node = Node::Binary(*op, Box::new(a), Box::new(b));
            }
            Node::Concat(parts) => {
                let parts = parts.iter().map(|p| self.field_for(p, None)).collect::<Result<Vec<_>>>()?;
                out.ty = Ty(parts.iter().map(Expr::part).collect());
                check_size(&out.ty, e.at)?;
                out.node = Node::Concat(parts);
            }
            Node::Map(..) => return Err(Trouble::new(e.at, "Mapping expression not allowed here")),
            _ => return Err(Trouble::new(e.at, "No symbol type information")),
        }
        Ok(out)
    }
    /// Work out a key. A constant in it has the type that the set has in that place.
    fn key_for(&mut self, e: &Expr, wanted: Option<&Ty>) -> Result<Expr> {
        let Node::Concat(parts) = &e.node else { return self.field_for(e, wanted.map(Ty::first)) };
        if !parts.iter().any(Expr::is_constant) {
            return self.field(e);
        }
        let part_of = |i: usize| wanted.and_then(|ty| ty.0.get(i).copied());
        let parts = parts.iter().enumerate().map(|(i, p)| self.field_for(p, part_of(i))).collect::<Result<Vec<_>>>()?;
        let ty = Ty(parts.iter().map(Expr::part).collect());
        check_size(&ty, e.at)?;
        Ok(Expr { node: Node::Concat(parts), at: e.at, ty })
    }
    fn field_for(&mut self, e: &Expr, wanted: Option<Part>) -> Result<Expr> {
        if !e.is_constant() {
            return self.field(e);
        }
        match wanted {
            Some(part) => self.constant(e, part),
            None => Err(Trouble::new(e.at, "Could not parse symbolic invalid expression")),
        }
    }
    fn fits_modulus(&self, e: &Expr, modulus: u32, offset: u32) -> Result<()> {
        if modulus == 0 {
            return Err(Trouble::new(e.at, "modulus cannot be 0"));
        }
        if offset.checked_add(modulus).is_none() {
            return Err(Trouble::new(e.at, "generator range overflow"));
        }
        Ok(())
    }

    /// Read a constant as a value of a type.
    pub fn constant(&self, e: &Expr, part: Part) -> Result<Expr> {
        constant(self.world.names(), e, part)
    }

    /// Fill the registers from this slot on.
    fn load(&mut self, e: &Expr, slot: Slot) -> Loaded {
        let part = e.part();
        let plain = Loaded { len: part.len() as u32, shift: 0 };
        let reg = register(slot);
        match &e.node {
            Node::Payload(p) => {
                let place = place(p.at, p.bits);
                let base = if p.tunnel.is_none() && p.header.is_some_and(|h| h.0 == &VXLAN || h.0 == &GENEVE) {
                    TUNNEL
                } else {
                    p.base
                };
                // The header of a VLAN follows the two addresses and the type of Ethernet.
                let skip = if p.header.is_some_and(|h| h.0 == &VLAN) { 14 } else { 0 };
                let load = Kx::Payload { reg, base, offset: place.0 + skip, len: place.1 };
                let tunnel = p.tunnel.or(p.header.map(|h| h.0).filter(|_| base == TUNNEL));
                self.put(within(tunnel, load));
                return self.masked(p.at, p.bits, reg);
            }
            Node::Exthdr(x) => {
                let (offset, len) = place(x.at, x.bits);
                self.put(Kx::Exthdr(kx::Exthdr {
                    way: Way::To(reg),
                    kind: x.kind,
                    offset,
                    len,
                    present: x.present,
                    op: x.group,
                }));
                if !x.present {
                    return self.masked(x.at, x.bits, reg);
                }
            }
            Node::Meta(key) => self.put(Kx::Meta(Way::To(reg), key.number)),
            Node::Ct(key, dir) => self.put(Kx::Ct { way: Way::To(reg), key: key.number, dir: *dir }),
            Node::Fib { flags, result, check } => {
                let flags = flags | if *check { 0x20 } else { 0 };
                self.put(Kx::Fib { dreg: reg, result: *result, flags });
            }
            Node::Rt(key) => self.put(Kx::Rt { dreg: reg, key: key.number }),
            Node::Socket(key, level) => self.put(Kx::Socket { dreg: reg, key: key.number, level: *level }),
            Node::Osf { ttl, version } => self.put(Kx::Osf { dreg: reg, ttl: *ttl, version: *version }),
            Node::Ipsec { out, spnum, key } => {
                self.put(Kx::Ipsec { dreg: reg, key: *key, out: *out, spnum: *spnum });
            }
            Node::Numgen { random, modulus, offset } => {
                self.put(Kx::Numgen { dreg: reg, modulus: *modulus, random: *random, offset: *offset });
            }
            Node::Symhash { modulus, offset } => {
                self.put(Kx::Symhash { dreg: reg, modulus: *modulus, offset: *offset });
            }
            Node::Jhash { of, modulus, seed, offset } => {
                // The result has a register of 16 bytes for itself.
                let from = slot + 4;
                self.load_value(of, from);
                self.put(Kx::Hash {
                    sreg: register(from),
                    dreg: reg,
                    len: of.ty.len() as u32,
                    modulus: *modulus,
                    seed: *seed,
                    offset: *offset,
                });
            }
            Node::Concat(_) => {
                self.load_value(e, slot);
            }
            _ if e.is_constant() => self.put(Kx::Immediate(reg, Data::Value(value_bytes(e, part)))),
            Node::Binary(op, a, b) => {
                if matches!(op, Op::Left | Op::Right) {
                    self.load_as(a, Part { ty: &types::HOST_INTEGER, bits: room(a) as u32 * 8 }, slot);
                } else {
                    self.load_value(a, slot);
                }
                if let Some(n) = b.number() {
                    let is_moved = matches!(op, Op::Left | Op::Right);
                    let part = match a.part() {
                        // All bytes that hold the field are moved.
                        p if is_moved && p.len() < room(a) => Part { ty: &types::HOST_INTEGER, bits: room(a) as u32 * 8 },
                        p => p,
                    };
                    let change = Change::none(part.bits).then(*op, n);
                    self.change(reg, part, *op, n as u32, change);
                } else {
                    let other = slot + 4;
                    self.load_value(b, other);
                    let op = match op {
                        Op::And => 3,
                        Op::Or => 4,
                        _ => 5,
                    };
                    let bits = Bits::With(op, register(other));
                    self.put(Kx::Bitwise { sreg: reg, dreg: reg, len: a.part().len() as u32, bits });
                }
            }
            _ => {}
        }
        plain
    }
    /// Keep the bits of a field that does not fill its bytes.
    fn masked(&mut self, at: u32, bits: u32, reg: u32) -> Loaded {
        let (_, len) = place(at, bits);
        if at % 8 == 0 && bits % 8 == 0 {
            return Loaded { len, shift: 0 };
        }
        let shift = len * 8 - at % 8 - bits;
        let mask = types::most(bits) << shift;
        self.put(mask_step(reg, len, mask, 0, Order::Big));
        Loaded { len, shift }
    }
    fn change(&mut self, reg: u32, part: Part, op: Op, by: u32, change: Change) {
        let len = part.len() as u32;
        match op {
            Op::Left | Op::Right => {
                let bits = if op == Op::Left { Bits::Left(by) } else { Bits::Right(by) };
                self.put(Kx::Bitwise { sreg: reg, dreg: reg, len, bits });
            }
            _ => self.put(mask_step(reg, len, change.mask, change.xor, order_of(part))),
        }
    }
    /// Fill registers with the value itself, in the order that its type has.
    fn load_value(&mut self, e: &Expr, slot: Slot) {
        self.load_moved(e, slot);
        if is_turned(bottom(e)) && !moves(e) && e.part().len() > 1 {
            let len = e.part().len() as u32;
            self.put(Kx::Byteorder { sreg: register(slot), dreg: register(slot), to_net: true, len, size: len });
        }
    }
    /// The same, but a field that shares its bytes moves to their right end, and if there are
    /// several, it is a number of this machine then.
    fn load_moved(&mut self, e: &Expr, slot: Slot) {
        if let Node::Concat(parts) = &e.node {
            let mut slot = slot;
            for part in parts {
                self.load_value(part, slot);
                slot += (part.part().room() / 4) as u32;
            }
            return;
        }
        // Two masks in a row are one.
        if let Some((base, change)) = Self::masks(e) {
            let part = base.part();
            if self.is_one_mask(base) {
                self.load(base, slot);
                self.steps.pop();
                let (len, all) = (part.len() as u32, types::most(part.bits));
                self.put(mask_step(register(slot), len, change.mask & all, change.xor & all, Order::Big));
                return;
            }
            let order = if is_turned(base) { Order::Host } else { order_of(part) };
            self.load_moved(base, slot);
            self.put(mask_step(register(slot), part.len() as u32, change.mask, change.xor, order));
            return;
        }
        let loaded = self.load(e, slot);
        if loaded.shift > 0 {
            let reg = register(slot);
            if loaded.len > 1 {
                self.turn(reg, loaded.len);
            }
            let bits = Bits::Right(loaded.shift);
            self.put(Kx::Bitwise { sreg: reg, dreg: reg, len: loaded.len, bits });
        }
    }
    /// Whether a field shares its bytes with others but stands at their right end, so that its
    /// mask and that of the rule are one.
    fn is_one_mask(&self, e: &Expr) -> bool {
        let (Node::Payload(Payload { at, bits, .. }) | Node::Exthdr(Exthdr { at, bits, .. })) = e.node else { return false };
        bits % 8 != 0 && (at + bits) % 8 == 0
    }
    /// The same for a key: in a set of ranges, a number of this machine is turned around.
    fn load_ordered(&mut self, e: &Expr, slot: Slot, big: bool) {
        let mut slot = slot;
        let parts = if let Node::Concat(parts) = &e.node { &parts[..] } else { std::slice::from_ref(e) };
        for part in parts {
            self.load_value(part, slot);
            if big {
                self.network_order(part.part(), slot);
            }
            slot += (part.part().room() / 4) as u32;
        }
    }
    /// The bits that are kept and flipped by the constants of an expression, and what is under it.
    fn masks(e: &Expr) -> Option<(&Expr, Change)> {
        let Node::Binary(op, a, b) = &e.node else { return None };
        if matches!(op, Op::Left | Op::Right) {
            return None;
        }
        let n = b.number()?;
        let (base, change) = Self::masks(a).unwrap_or((a, Change::none(a.part().bits)));
        Some((base, change.then(*op, n)))
    }

    // Comparisons.

    fn relation(&mut self, rel: Rel, left: &Expr, right: &Expr) -> Result<()> {
        let mut left = left.clone();
        ask_presence(&mut left, right);
        let wanted = match (&left.node, &right.node) {
            (Node::Concat(_), Node::Named(name)) => self.world.set(self.family, &self.table, name).map(|s| s.key),
            _ => None,
        };
        let left = if wanted.is_some() { self.key_for(&left, wanted.as_ref())? } else { self.field(&left)? };
        let is_whole = matches!(left.node, Node::Meta(k) if k.number == 14) || matches!(left.node, Node::Ct(k, _) if k.number == 4);
        if is_whole && right.is_constant() {
            return Err(Trouble::with(right.at, left.at, "Cannot be used with right hand side constant value"));
        }
        if rel == Rel::Not {
            let is_one = !matches!(right.node, Node::Set(_) | Node::Named(_) | Node::Concat(_) | Node::Range(..) | Node::Prefix(..));
            if !is_one || left.ty.0.len() != 1 || !left.part().ty.is_mask() || matches!(left.node, Node::Binary(..)) {
                let what = match left.node {
                    Node::Binary(..) => "cannot combine negation with binary expression",
                    _ => "negation can only be used with singleton bitmask values.  Did you mean \"!=\"?",
                };
                return Err(Trouble::with(left.at, right.at, what));
            }
        }
        match &right.node {
            Node::Named(name) => self.look_in(rel, &left, name, right),
            Node::Set(elems) => {
                if let ([one], false) = (&elems[..], left.ty.0.len() > 1) {
                    let is_plain = one.data.is_none() && !matches!(one.key.node, Node::Any | Node::Concat(_));
                    // A set may hold a value that the moved bits never have, and a list with it is read back.
                    let is_lost = match (&left.node, one.key.number()) {
                        (Node::Binary(Op::Left, _, by), Some(n)) => n & types::most(by.number().unwrap_or(0) as u32) != 0,
                        _ => false,
                    };
                    if is_plain && one.counters.is_empty() && !is_lost {
                        let rel = if rel == Rel::Implicit && left.part().ty.id != types::CT_STATE.id { Rel::Eq } else { rel };
                        return self.compare(rel, &left, &one.key);
                    }
                }
                if let Some(pair) = elems.iter().find(|e| e.data.is_some()) {
                    return Err(Trouble::new(pair.key.at, "mapping outside of map context"));
                }
                let elems = self.narrow(elems, &left.ty, None);
                let shift = self.load_key(&left, &elems, 0);
                let (set, set_id) = self.nameless(right.at, &left, None, 0, elems.clone(), shift)?;
                self.put(Kx::Lookup { set, set_id, reg: 1, dreg: None, not: rel == Rel::Ne });
                if matches!(rel, Rel::Implicit | Rel::Eq) {
                    let of = Expr { node: Node::Set(elems), ..right.clone() };
                    self.learn(&left, &of);
                }
                Ok(())
            }
            Node::Concat(_) if left.ty.0.len() > 1 => Err(Trouble::with(
                left.at,
                right.at,
                "Use concatenations with sets and maps, not singleton values",
            )),
            Node::Concat(parts) => {
                let at = parts.first().map_or(right.at, |p| p.at);
                Err(Trouble::new(at, "Could not parse symbolic invalid expression"))
            }
            _ => self.compare(rel, &left, right),
        }
    }
    /// Load the key of a lookup in a set without a name. Its elements are compared with the bits
    /// where the packet has them, so the distance from the right end is returned.
    fn load_key(&mut self, left: &Expr, elems: &[Elem], slot: Slot) -> u32 {
        let big = elems.iter().any(|e| is_wide(&e.key));
        if left.ty.0.len() > 1 || Self::masks(left).is_some() {
            self.load_ordered(left, slot, big);
            return 0;
        }
        let Loaded { len, shift } = self.load(left, slot);
        if big {
            if shift > 0 && len == 1 {
                let reg = register(slot);
                self.put(Kx::Bitwise { sreg: reg, dreg: reg, len, bits: Bits::Right(shift) });
                return 0;
            }
            self.network_order(left.part(), slot);
        }
        shift
    }
    /// Turn a number of this machine around, so that the kernel can say which is larger.
    fn network_order(&mut self, part: Part, slot: Slot) {
        if part.ty.order == Order::Host && part.len() > 1 && !part.ty.is_text() {
            let reg = register(slot);
            let len = part.len() as u32;
            self.put(Kx::Byteorder { sreg: reg, dreg: reg, to_net: true, len, size: len.min(8) });
        }
    }
    fn look_in(&mut self, rel: Rel, left: &Expr, name: &str, right: &Expr) -> Result<()> {
        let set = self.named_set(name, right)?;
        self.same_type(left, &set.key, right)?;
        fits(left, &set.key, name, right)?;
        self.load_ordered(left, 0, set.flags & INTERVAL != 0);
        if rel != Rel::Implicit && rel != Rel::Eq && rel != Rel::Ne {
            let what = format!("Binary operation ({}) is undefined for set lookups", rel.sign());
            return Err(Trouble::new(left.at, what));
        }
        self.put(Kx::Lookup { set: name.into(), set_id: 0, reg: 1, dreg: None, not: rel == Rel::Ne });
        self.layers.asks(left);
        Ok(())
    }
    fn named_set(&self, name: &str, e: &Expr) -> Result<Set> {
        self.world
            .set(self.family, &self.table, name)
            .ok_or_else(|| Trouble::new(e.at, self.world.no_set(self.family, &self.table, name)))
    }
    fn same_type(&self, left: &Expr, wanted: &Ty, right: &Expr) -> Result<()> {
        // A plain number is as good as a value that the packet has in the same order.
        let one = |t: &Ty, other: &Ty| t.0.len() == 1 && t.first().ty.is_integer() && other.0.iter().all(|p| p.ty.order != Order::Host);
        let bits = |t: &Ty| t.0.iter().map(|p| p.bits).sum::<u32>();
        let same = left.ty.matches(wanted) || bits(&left.ty) == bits(wanted) && (one(&left.ty, wanted) || one(wanted, &left.ty));
        if same {
            return Ok(());
        }
        let what = format!("datatype mismatch, expected {}, expression has type {}", left.ty.about(), wanted.about());
        Err(Trouble::with(right.at, left.at, what))
    }

    /// Compare a field with one value, a range, or the bits of a mask.
    fn compare(&mut self, rel: Rel, left: &Expr, right: &Expr) -> Result<()> {
        let part = left.part();
        if left.ty.0.len() > 1 {
            if matches!(right.node, Node::Symbol(_)) {
                return Err(Trouble::new(right.at, format!("invalid data type, expected {}", left.ty.about())));
            }
            let what = "Use concatenations with sets and maps, not singleton values";
            return Err(Trouble::with(left.at, right.at, what));
        }
        if !right.is_constant() {
            let what = "Right hand side of relational expression must be constant";
            return Err(Trouble::with(right.at, left.at, what));
        }
        if let Node::Symbol(word) = &right.node {
            // These words are values of one type only.
            let own = match &word[..] {
                "tcp" | "udp" | "udplite" | "esp" | "ah" | "icmp" | "igmp" | "icmpv6" | "comp" | "dccp" | "sctp" => {
                    Some(&types::INET_PROTO)
                }
                "redirect" => Some(&types::ICMP_TYPE),
                _ => None,
            };
            if let Some(own) = own.filter(|t| t.id != part.ty.id && !part.ty.is_integer()) {
                let what = format!("datatype mismatch, expected {}, expression has type {}", part.ty.about, own.about);
                return Err(Trouble::with(right.at, left.at, what));
            }
        }
        let mut right = self.constant(right, part)?;
        if let Node::Prefix(value, length) = &right.node {
            if *length == part.bits {
                right = (**value).clone();
            }
        }
        self.at = self.at_of(left);
        // Any of some bits.
        let is_bits = part.ty.is_mask() && !matches!(right.node, Node::Range(..) | Node::Prefix(..));
        if is_bits && matches!(rel, Rel::Implicit | Rel::Not) && !matches!(left.node, Node::Binary(..)) {
            // Bits that no word names are compared as they are.
            if rel != Rel::Not && part.ty.words.is_empty() && !matches!(part.ty.id, 30) {
                return self.compare_value(Rel::Eq, left, &right);
            }
            let bits = right.number().unwrap_or(0);
            self.load(left, 0);
            let len = part.len() as u32;
            self.put(mask_step(1, len, bits, 0, order_of(part)));
            let op = if rel == Rel::Not { 0 } else { 1 };
            self.put(Kx::Cmp { reg: 1, op, value: vec![0; part.len()] });
            return Ok(());
        }
        let rel = if rel == Rel::Implicit { Rel::Eq } else { rel };
        self.compare_value(rel, left, &right)
    }
    fn at_of(&self, left: &Expr) -> Span {
        if left.at.line == 0 { self.at } else { left.at }
    }
    fn compare_value(&mut self, rel: Rel, left: &Expr, right: &Expr) -> Result<()> {
        let part = left.part();
        let order = order_of(part);
        let op = match rel {
            Rel::Ne => 1,
            Rel::Lt => 2,
            Rel::Le => 3,
            Rel::Gt => 4,
            Rel::Ge => 5,
            _ => 0,
        };
        let is_equal = op < 2;
        match &right.node {
            Node::Text(text, more) => {
                self.load(left, 0);
                let mut value = text.as_bytes().to_vec();
                if !more {
                    value.resize(part.len(), 0);
                }
                self.put(Kx::Cmp { reg: 1, op, value });
                return Ok(());
            }
            Node::Prefix(value, length) => {
                let n = value.number().unwrap_or(0);
                if !is_equal {
                    return Err(Trouble::new(right.at, "Operator does not support prefixes"));
                }
                let whole = length / 8;
                let shorter = match &left.node {
                    _ if order != Order::Big || length % 8 != 0 || *length == 0 || *length == part.bits => None,
                    Node::Payload(p) if p.at % 8 == 0 => Some(Node::Payload(Payload { bits: *length, ..*p })),
                    Node::Ct(..) => Some(left.node.clone()),
                    _ => None,
                };
                if let Some(node) = shorter {
                    self.load(&Expr { node, ..left.clone() }, 0);
                    let mut value = bytes(n, part.len(), order);
                    value.truncate(whole as usize);
                    self.put(Kx::Cmp { reg: 1, op, value });
                    return Ok(());
                }
                self.load(left, 0);
                let mask = types::most(part.bits) & !types::most(part.bits - length);
                self.put(mask_step(1, part.len() as u32, mask, 0, order));
                self.put(Kx::Cmp { reg: 1, op, value: bytes(n & mask, part.len(), order) });
                return Ok(());
            }
            Node::Range(from, to) => {
                if !is_equal {
                    let what = "Operator does not support ranges";
                    return Err(Trouble::new(right.at, what));
                }
                let shift = self.load_masked(left);
                self.network_order(part, 0);
                let end = |e: &Expr| bytes(e.number().unwrap_or(0) << shift, room(left), Order::Big);
                self.put(Kx::Range { reg: 1, not: op == 1, from: end(from), to: end(to) });
                return Ok(());
            }
            _ => {}
        }
        let mut n = right.number().unwrap_or(0);
        let mut left = left;
        let is_plain = !matches!(left.node, Node::Binary(..));
        // What only flips bits is done to the constant instead. Moved bits stay: some fall off the
        // end, so the field may have other values than the one that is moved back.
        if is_equal {
            if let Some((base, change)) = Self::masks(left).filter(|(e, c)| c.keeps_all(e.part().bits)) {
                n ^= change.xor;
                left = base;
            }
            if let Node::Binary(Op::Left, _, by) = &left.node {
                let by = by.number().unwrap_or(0) as u32;
                if n & types::most(by) != 0 {
                    return Err(Trouble::with(right.at, left.at, "Comparison is always false"));
                }
            }
        }
        if let (0, Node::Payload(Payload { header: Some(_), base, at, tunnel: None, .. })) = (op, &left.node) {
            // The header of a VLAN follows the two addresses and the type of Ethernet.
            let skip = if matches!(left.node, Node::Payload(Payload { header: Some((h, _)), .. }) if h == &VLAN) { 112 } else { 0 };
            self.compared.push((*base, at + skip, self.stmt_at));
        }
        let part = left.part();
        let order = order_of(part);
        let shift = self.load_masked(left);
        if !is_equal {
            self.network_order(part, 0);
        }
        let order = if is_equal { order } else { Order::Big };
        self.put(Kx::Cmp { reg: 1, op, value: bytes(n << shift, room(left), order) });
        let is_field = matches!(&left.node, Node::Payload(p) if p.at % 8 == 0 && p.bits % 8 == 0 && p.header.is_some() && p.tunnel.is_none());
        if op == 0 && is_field && !is_tunnel_field(left) {
            self.joined(if is_key(left) { Joins::Key } else { Joins::Yes });
        }
        // What is said of a field whose bits are changed first is not said of the field.
        if op == 0 && is_plain {
            self.learn(left, right);
        }
        Ok(())
    }
    /// Load a field and mask it where it is, and say how far it is from the right end.
    fn load_masked(&mut self, left: &Expr) -> u32 {
        let Some((base, change)) = Self::masks(left) else { return self.load(left, 0).shift };
        let part = base.part();
        if let Node::Payload(Payload { at, bits, .. }) | Node::Exthdr(Exthdr { at, bits, .. }) = base.node {
            if (at + bits) % 8 != 0 && place(at, bits).1 == 1 {
                self.load_value(left, 0);
                return 0;
            }
            if at % 8 != 0 || bits % 8 != 0 {
                // The mask of the field and that of the rule are one.
                let shift = self.load(base, 0).shift;
                self.steps.pop();
                let (_, len) = place(at, bits);
                let (mask, xor) = (change.mask & types::most(bits), change.xor & types::most(bits));
                self.put(mask_step(1, len, mask << shift, xor << shift, Order::Big));
                return shift;
            }
        }
        self.load_value(base, 0);
        if !(change.keeps_all(part.bits) && change.xor == 0) {
            self.put(mask_step(1, part.len() as u32, change.mask, change.xor, order_of(part)));
        }
        0
    }

    // Sets without a name, and maps.

    /// A range from a value to itself is that value.
    fn narrow(&self, elems: &[Elem], key: &Ty, data: Option<&Ty>) -> Vec<Elem> {
        let mut elems = elems.to_vec();
        let one = |e: &mut Expr, ty: &Ty| {
            if is_wide(e) {
                if let Ok(value) = elems::key(self, e, ty) {
                    if !is_wide(&value) {
                        *e = value;
                    }
                }
            }
        };
        for elem in &mut elems {
            one(&mut elem.key, key);
            if let (Some(value), Some(ty)) = (&mut elem.data, data) {
                one(value, ty);
            }
        }
        elems
    }
    /// Make a set for this rule alone. Its name and its number are returned.
    fn nameless(&mut self, at: Span, key: &Expr, data: Option<&Ty>, object: u32, elems: Vec<Elem>, shift: u32) -> Result<(String, u32)> {
        let id = self.number();
        let mut set = Set { flags: ANONYMOUS | CONSTANT, key: key.ty.clone(), key_of: Some(key.clone()), at, ..Set::default() };
        set.object = object;
        set.is_map = data.is_some() || object != 0;
        set.name = if object != 0 { "__objmap%d" } else if set.is_map { "__map%d" } else { "__set%d" }.into();
        if object != 0 {
            set.flags |= OBJECTS;
        } else if set.is_map {
            set.flags |= MAP;
        }
        set.merge = !set.is_map;
        if elems.iter().any(|e| is_wide(&e.key)) {
            set.flags |= INTERVAL;
            if key.ty.0.len() > 1 {
                set.flags |= CONCAT;
            }
        }
        set.data = data.cloned();
        set.data_ranges = data.is_some() && elems.iter().any(|e| e.data.as_ref().is_some_and(is_wide));
        set.shift = shift;
        let shape = Shape { set: &set, created: true };
        let items = elems::items(self, &shape, &elems)?;
        self.made.push(Made::Set(Box::new(set.clone()), id, items));
        Ok((set.name, id))
    }

    /// Load a key and look it up in a map: what it gives goes to the register `to`.
    fn map(&mut self, key: &Expr, target: &Expr, data: &Ty, to: u32) -> Result<()> {
        let key = self.field(key)?;
        let from = if to == 0 { 0 } else { (to - 1) * 4 };
        match &target.node {
            Node::Named(name) => {
                let set = self.named_set(name, target)?;
                if set.data.is_none() {
                    return Err(Trouble::new(target.at, "Expression is not a map"));
                }
                if !key.ty.matches(&set.key) && key.ty.len() != set.key.len() {
                    let what = format!("datatype mismatch, map expects {}, mapping expression has type {}",
                        set.key.about(), key.ty.about());
                    return Err(Trouble::with(target.at, key.at, what));
                }
                fits(&key, &set.key, name, target)?;
                self.load_ordered(&key, from, set.flags & INTERVAL != 0);
                self.put(Kx::Lookup { set: name.clone(), set_id: 0, reg: register(from), dreg: Some(to), not: false });
            }
            Node::Set(elems) => {
                let elems = self.narrow(elems, &key.ty, Some(data));
                let shift = self.load_key(&key, &elems, from);
                let (set, set_id) = self.nameless(target.at, &key, Some(data), 0, elems, shift)?;
                self.put(Kx::Lookup { set, set_id, reg: register(from), dreg: Some(to), not: false });
            }
            _ => return Err(Trouble::new(target.at, "Expression is not a map")),
        }
        Ok(())
    }

    // Statements.

    fn act(&mut self, act: &Act) -> Result<()> {
        match act {
            Act::Match(rel, left, right) => self.relation(*rel, left, right)?,
            Act::Verdict(e) => self.verdict(e)?,
            Act::Object(kind, name) => match &name.node {
                Node::Map(key, target) => {
                    let key = self.field(key)?;
                    let (set, set_id) = match &target.node {
                        Node::Named(name) => {
                            let set = self.named_set(name, target)?;
                            if set.object == 0 {
                                return Err(Trouble::new(target.at, "Expression is not a map"));
                            }
                            fits(&key, &set.key, name, target)?;
                            self.load_ordered(&key, 0, set.flags & INTERVAL != 0);
                            (name.clone(), 0)
                        }
                        Node::Set(elems) => {
                            let elems = self.narrow(elems, &key.ty, None);
                            let shift = self.load_key(&key, &elems, 0);
                            self.nameless(target.at, &key, None, *kind, elems, shift)?
                        }
                        _ => return Err(Trouble::new(target.at, "Expression is not a map")),
                    };
                    self.put(Kx::ObjectMap { set, set_id, reg: 1 });
                }
                Node::Text(text, _) | Node::Symbol(text) => {
                    self.at = name.at;
                    self.put(Kx::Object { kind: *kind, name: text.clone() });
                }
                _ => return Err(Trouble::new(name.at, "invalid object name")),
            },
            Act::Log(log, _) => {
                if log.prefix.as_ref().is_some_and(|p| p.len() > 127) {
                    return Err(Trouble::new(self.at_word(3), "log prefix is too long"));
                }
                if log.level.is_some() && log.group.is_some() {
                    return Err(Trouble::new(self.at, "level and group are mutually exclusive"));
                }
                let mut log = log.clone();
                if log.group.is_none() && (log.snaplen.is_some() || log.threshold.is_some()) {
                    log.group = Some(0);
                }
                self.put(Kx::Log(log));
            }
            Act::Reject(how) => self.reject(how)?,
            Act::Nat(kind, target) => self.nat(*kind, target)?,
            Act::Tproxy(target) => self.tproxy(target)?,
            Act::Dup(to, dev) => self.dup(to.as_ref(), dev.as_ref())?,
            Act::Fwd { family, addr, dev } => {
                if self.family != 5 {
                    return Err(Trouble::new(self.at, "unsupported family"));
                }
                self.argument(dev, &Ty::one(&types::IFACE_INDEX, 32), 1)?;
                let mut reg = None;
                if let Some(addr) = addr {
                    self.argument(addr, &address_type(*family == Some(10)), 2)?;
                    reg = Some(2);
                }
                let family = u32::from(family.unwrap_or(0));
                self.put(Kx::Fwd { dev: 1, addr: reg, family });
            }
            Act::Queue { to, flags } => {
                let ty = Ty::one(&types::HOST_INTEGER, 16);
                // Without a word for the queue it is the first.
                let is_given = !matches!(to.node, Node::Number(_));
                if to.is_constant() {
                    let to = self.constant(to, ty.first())?;
                    let (from, end) = match &to.node {
                        Node::Range(a, b) => (a.number().unwrap_or(0), b.number().unwrap_or(0)),
                        _ => (to.number().unwrap_or(0), to.number().unwrap_or(0)),
                    };
                    let total = (end - from + 1) as u16;
                    if flags & 2 != 0 && total < 2 && is_given {
                        return Err(Trouble::new(to.at, "fanout requires a range to be specified"));
                    }
                    self.put(Kx::Queue { from: from as u16, total, flags: *flags });
                } else {
                    let wide = Ty::one(&types::HOST_INTEGER, 32);
                    self.argument(to, if matches!(to.node, Node::Map(..)) { &ty } else { &wide }, 1)?;
                    self.put(Kx::QueueReg { reg: 1, flags: *flags });
                }
            }
            Act::Set(to, value) => {
                // A map can give the name of a security mark instead of a number.
                let gives_name = match (&to.node, &value.node) {
                    (Node::Meta(key), Node::Map(_, target)) if key.word == "secmark" => match &target.node {
                        Node::Named(name) => self.named_set(name, target)?.object == SECMARK,
                        Node::Set(elems) => {
                            let text = elems.iter().find_map(|e| e.data.as_ref());
                            text.is_some_and(|e| matches!(e.node, Node::Text(..)))
                        }
                        _ => false,
                    },
                    _ => false,
                };
                if gives_name {
                    return self.act(&Act::Object(SECMARK, value.clone()));
                }
                self.assign(to, value)?;
                self.forget(to);
            }
            Act::Dynset { op, set, key, data, timeout, with } => {
                let Node::Named(name) = &set.node else { return Ok(()) };
                let found = self.named_set(name, set)?;
                self.dynset(*op, name, 0, &found, key, data.as_ref(), *timeout, with, set)?;
            }
            Act::Meter { name, size, key, timeout, with } => {
                let Node::Named(text) = &name.node else { return Ok(()) };
                if let Some(set) = self.meter(text, *size, timeout.is_some(), key)? {
                    self.dynset(u32::from(timeout.is_some()), text, 0, &set, key, None, *timeout, with, name)?;
                    return Ok(());
                }
                let key_field = self.field(key)?;
                let id = self.number();
                let mut set = Set {
                    name: text.clone(),
                    flags: DYNAMIC,
                    is_meter: true,
                    key: key_field.ty.clone(),
                    // A number has no type that a listing could name.
                    key_of: key_field.ty.0.iter().any(|p| p.ty.is_integer()).then_some(key_field),
                    size: (*size != 0).then_some(*size),
                    ..Set::default()
                };
                if timeout.is_some() {
                    set.flags |= TIMEOUT;
                }
                self.made.push(Made::Set(Box::new(set.clone()), id, Vec::new()));
                self.dynset(u32::from(timeout.is_some()), text, id, &set, key, None, *timeout, with, name)?;
            }
            Act::Flow(name) => {
                if let Node::Named(name) = &name.node {
                    self.put(Kx::Flow(name.clone()));
                }
            }
            Act::Reset(e) => {
                if let Node::Exthdr(x) = &e.node {
                    self.put(Kx::ExthdrReset(x.kind));
                    self.forget(e);
                }
            }
            other => {
                let step = counting(other).ok_or_else(|| Trouble::new(self.at, "unsupported statement"))?;
                self.put(step);
            }
        }
        Ok(())
    }
    /// The set of a meter that another rule has too.
    fn meter(&self, name: &str, size: u32, lasts: bool, key: &Expr) -> Result<Option<Set>> {
        let made = self.made.iter().find_map(|m| match m {
            Made::Set(set, ..) if set.name == name => Some((**set).clone()),
            _ => None,
        });
        let Some(set) = made.or_else(|| self.world.set(self.family, &self.table, name)) else { return Ok(None) };
        if set.is_map || set.flags & DYNAMIC == 0 {
            let (kind, family) = (if set.is_map { "map" } else { "set" }, family_word(self.family));
            let what = format!("File exists; meter '{name}' overlaps an existing {kind} '{name}' in family {family}");
            return Err(Trouble::new(self.at, what));
        }
        let is_timed = set.flags & TIMEOUT != 0;
        if is_timed != lasts {
            let word = if is_timed { "has" } else { "lacks" };
            return Err(Trouble::new(key.at, format!("existing set '{name}' {word} timeout flag")));
        }
        let held = set.size.unwrap_or(0);
        if size != 0 && size != held {
            return Err(Trouble::new(key.at, format!("existing set '{name}' has size {held}, meter has {size}")));
        }
        Ok(Some(set))
    }
    /// This was written, so what the rule knew of it no longer holds.
    fn forget(&mut self, to: &Expr) {
        if let Some(base) = written(to) {
            self.wrote = true;
            self.layers.forget(base, self.family);
            self.compared.retain(|c| c.0 < base);
        }
    }
    /// The first letters of the statement.
    fn at_word(&self, letters: u32) -> Span {
        Span { last: self.at.first + letters - 1, ..self.at }
    }

    fn verdict(&mut self, e: &Expr) -> Result<()> {
        match &e.node {
            Node::Verdict(..) => {
                let verdict = self.verdict_of(e)?;
                self.put(Kx::Immediate(0, Data::Verdict(verdict)));
                Ok(())
            }
            Node::Map(key, target) => self.map(key, target, &Ty::one(&types::VERDICT, 0), 0),
            _ => Err(Trouble::new(e.at, "datatype mismatch, expected netfilter verdict")),
        }
    }
    /// A verdict, with the chain that it names or that it holds.
    pub fn verdict_of(&mut self, e: &Expr) -> Result<Verdict> {
        let Node::Verdict(code, chain) = &e.node else {
            let what = match &e.node {
                Node::Symbol(name) | Node::Text(name, _) => {
                    format!("Could not parse netfilter verdict; did you mean `jump {name}'?")
                }
                Node::Number(n) => format!("Could not parse netfilter verdict; did you mean `jump {n}'?"),
                _ => format!("datatype mismatch, expected netfilter verdict, expression has type {}", e.ty.about()),
            };
            return Err(Trouble::new(e.at, what));
        };
        let goal = match chain.as_deref() {
            None => Goal::None,
            Some(Expr { node: Node::Symbol(name) | Node::Text(name, _), at, .. }) => {
                // The kernel says which name it does not know by the place of the step.
                if self.steps.is_empty() || at.line != 0 {
                    self.at = *at;
                }
                Goal::Name(name.clone())
            }
            Some(Expr { node: Node::Block(rules), .. }) => {
                self.next.1 += 1;
                let id = self.next.1;
                let mut inside = Vec::new();
                for rule in rules {
                    let mut maker = Maker::new(self.world, self.family, &self.table, self.next);
                    let steps = maker.rule(rule)?;
                    let made = std::mem::take(&mut maker.made);
                    inside.push((made, steps, rule.clone()));
                }
                self.made.push(Made::Chain(id));
                for (made, steps, rule) in inside {
                    self.made.extend(made);
                    self.made.push(Made::Rule(id, steps, rule));
                }
                Goal::Id(id)
            }
            Some(other) => return Err(Trouble::new(other.at, "invalid verdict chain expression")),
        };
        Ok(Verdict(*code, goal))
    }

    fn reject(&mut self, how: &Refusal) -> Result<()> {
        let at = self.at;
        // Of neither protocol that has messages for this.
        let strange = self.layers.other_net(&IP).and(self.layers.other_net(&IP6));
        match self.family {
            3 => return Err(Trouble::new(at, "cannot use reject with arp")),
            1 | 2 | 10 | 5 | 7 => {}
            _ => return Err(Trouble::new(at, "cannot reject this network family")),
        }
        if self.family == 7 && strange.is_some() {
            return Err(Trouble::with(at, self.net_at, "cannot reject this network family"));
        }
        if strange == Some(Header::UNKNOWN) && !matches!(how, Refusal::Reset | Refusal::Icmp("icmpx", _)) {
            let word = self.at_word(6);
            return Err(Trouble::new(word, "cannot infer ICMP reject variant to use: explicit value required.\n"));
        }
        let (kind, code) = match how {
            Refusal::Reset => {
                if self.layers.other_transport(6).is_some() {
                    return Err(Trouble::with(at, self.transport_at, "you cannot use tcp reset with this protocol"));
                }
                // A set allows more than this.
                if self.layers.asks_transport {
                    self.need_transport(&proto::TCP, at, None)?;
                } else {
                    self.first(|m| m.need_transport(&proto::TCP, at, None))?;
                }
                (1, 0)
            }
            Refusal::Default => match self.layers.sure_net() {
                Some(n) if n == &IP => (0, 3),
                Some(n) if n == &IP6 => (0, 4),
                _ => (2, 1),
            },
            Refusal::Icmp(kind, code) => {
                let (words, wanted): (_, Option<&'static Header>) = match *kind {
                    "icmp" => (types::ICMP_CODES, Some(&IP)),
                    "icmpv6" => (types::ICMPV6_CODES, Some(&IP6)),
                    _ => (types::ICMPX_CODES, None),
                };
                let text = match &code.node {
                    Node::Symbol(t) | Node::Text(t, _) => t.clone(),
                    _ => String::new(),
                };
                let found = words.iter().find(|w| w.0 == text).map(|w| w.1 as u32);
                let found = found.or_else(|| types::number(&text).and_then(|n| u8::try_from(n).ok()).map(u32::from));
                let Some(number) = found else {
                    return Err(Trouble::new(code.at, format!("Could not parse reject {kind} code")));
                };
                let word = Span { last: at.first + 5, ..at };
                let before = if self.net_at.line == 0 { word } else { self.net_at };
                match wanted {
                    None if matches!(self.family, 2 | 10) => {
                        return Err(Trouble::with(code.at, word, "abstracted ICMP unreachable not supported"));
                    }
                    None => (2, number),
                    Some(wanted) => {
                        if self.layers.other_net(wanted).is_some() {
                            return Err(Trouble::with(code.at, before, "conflicting protocols specified: ip vs ip6"));
                        }
                        self.first_net(wanted, at, false)?;
                        (0, number)
                    }
                }
            }
        };
        self.put(Kx::Reject { kind, code: code as u8 });
        Ok(())
    }

    /// Put a value of a statement into a register: a constant, a field, or what a map gives.
    fn argument(&mut self, e: &Expr, ty: &Ty, reg: u32) -> Result<()> {
        if let Node::Map(key, target) = &e.node {
            return self.map(key, target, ty, reg);
        }
        if e.is_constant() {
            let value = self.constant(e, ty.first())?;
            self.put(Kx::Immediate(reg, Data::Value(value_bytes(&value, ty.first()))));
            return Ok(());
        }
        self.room = ty.first().bits;
        let value = self.field(e)?;
        self.room = 0;
        self.load_as(&value, ty.first(), (reg - 1) * 4);
        Ok(())
    }
    /// Load a value as a number of the kind that a statement wants. A mark has more bits than most
    /// fields, so what changes its bits has as many.
    fn load_as(&mut self, e: &Expr, to: Part, slot: Slot) {
        let is_short = bottom(e).part().len() < 4 || order_of(bottom(e).part()) == Order::Big && moves(e);
        if let (Node::Binary(op, a, b), Order::Host, 32) = (&e.node, to.ty.order, to.bits) {
            if let Some(n) = b.number().filter(|_| is_short) {
                let wide = Part { ty: &types::HOST_INTEGER, bits: 32 };
                let reg = register(slot);
                if let Some((base, _)) = Self::masks(e) {
                    self.load_as(base, to, slot);
                    let mut change = Change::none(32);
                    for (op, n) in constants(e) {
                        change = change.then(op, n);
                    }
                    self.change(reg, wide, Op::And, 0, change);
                } else {
                    self.load_as(a, to, slot);
                    self.change(reg, wide, *op, n as u32, Change::none(32));
                }
                return;
            }
        }
        if to.ty.order == Order::Host && is_turned(bottom(e)) && !moves(e) {
            return self.load_moved(e, slot);
        }
        self.load_value(e, slot);
        self.convert(e, to, slot);
    }
    fn turn(&mut self, reg: u32, len: u32) {
        self.put(Kx::Byteorder { sreg: reg, dreg: reg, to_net: false, len, size: len.min(8) });
    }
    /// Turn a number around where the packet has it in another order than the kernel wants.
    fn convert(&mut self, value: &Expr, to: Part, slot: Slot) {
        let from = value.part();
        let (a, b) = (order_of(from), order_of(to));
        let field = if moves(value) { value } else { bottom(value) };
        if let Node::Payload(Payload { at, bits, .. }) | Node::Exthdr(Exthdr { at, bits, .. }) = field.node {
            if at % 8 != 0 || bits % 8 != 0 {
                let (_, len) = place(at, bits);
                if from.len() < len as usize {
                    // It was moved to the end of its bytes, and is turned already.
                    if b == Order::Big && to.len() > 1 {
                        self.put(Kx::Byteorder { sreg: register(slot), dreg: register(slot), to_net: true, len, size: len });
                    }
                } else if len > 1 && b == Order::Host {
                    self.turn(register(slot), len);
                }
                return;
            }
        }
        if a != b && a != Order::None && b != Order::None && from.len() > 1 {
            let reg = register(slot);
            let len = from.len().min(to.len()) as u32;
            self.put(Kx::Byteorder { sreg: reg, dreg: reg, to_net: b == Order::Big, len, size: len.min(8) });
        }
    }

    fn nat(&mut self, kind: Translation, target: &Target) -> Result<()> {
        let word = match kind {
            Translation::Snat => "snat",
            Translation::Dnat => "dnat",
            Translation::Masquerade => "masquerade",
            Translation::Redirect => "redirect",
        };
        let at = self.at;
        let word_at = self.at_word(word.len() as u32);
        let gives_port = |e: &Expr| matches!(&e.node, Node::Map(_, t) if matches!(&t.node, Node::Set(es)
            if es.iter().any(|e| e.data.as_ref().is_some_and(|d| matches!(d.node, Node::Concat(_))))));
        let port_known = |m: &Self| m.layers.asks_transport;
        if let Some(port) = &target.port {
            let is_map = matches!(port.node, Node::Map(..));
            if !port_known(self) && !is_map {
                let what = "transport protocol mapping is only valid after transport protocol match";
                return Err(Trouble::with(port.at, word_at, what));
            }
        }
        let mut family = target.family;
        let mut ports = Vec::new();
        let mut addrs = Vec::new();
        let mut reg = 1;
        if let Some(addr) = &target.addr {
            if self.family == 1 && family.is_none() {
                family = match self.layers.sure_net() {
                    Some(n) if n == &IP => Some(2),
                    Some(n) if n == &IP6 => Some(10),
                    _ => self.family_of_map(addr),
                };
                if family.is_none() {
                    let what = format!("specify `{word} ip' or '{word} ip6' in inet table to disambiguate");
                    return Err(Trouble::new(word_at, what));
                }
            }
            if let (Some(wanted), Some(net)) = (family, self.layers.sure_net()) {
                let is_six = net == &IP6;
                if is_six != (wanted == 10) {
                    let (a, b) = if is_six { ("ip6", "ip") } else { ("ip", "ip6") };
                    let what = format!("conflicting protocols specified: {a} vs. {b}. You must specify ip or ip6 family in {word} statement");
                    return Err(Trouble::with(word_at, self.net_at, what));
                }
            }
            let is_six = family.unwrap_or(self.family) == 10;
            let ty = address_type(is_six);
            if let Node::Map(key, to) = &addr.node {
                let with_port = gives_port(addr) || self.map_data(to).is_some_and(|d| d.0.len() > 1);
                let mut data = ty.clone();
                if with_port {
                    data.0.push(Part::of(&types::INET_SERVICE));
                }
                let ranges = match &to.node {
                    Node::Set(es) => {
                        let es = self.narrow(es, &Ty::default(), Some(&data));
                        es.iter().any(|e| e.data.as_ref().is_some_and(is_wide))
                    }
                    Node::Named(name) => self.named_set(name, to)?.data_ranges,
                    _ => false,
                };
                self.map(key, to, &data, 1)?;
                if with_port && !port_known(self) {
                    let what = "transport protocol mapping is only valid after transport protocol match";
                    return Err(Trouble::with(addr.at, word_at, what));
                }
                addrs.push(1);
                let after = ty.first().room() as u32 / 4;
                if ranges {
                    let width = if with_port { after + 1 } else { after };
                    addrs.push(register(width));
                    if with_port {
                        ports.push(register(after));
                        ports.push(register(width + after));
                    }
                } else if with_port {
                    ports.push(register(after));
                }
                reg = 2;
            } else {
                for value in self.ends(addr, &ty)? {
                    addrs.push(reg);
                    self.put_argument(value, reg)?;
                    reg += 1;
                }
            }
        }
        if let Some(port) = &target.port {
            let ty = Ty::one(&types::INET_SERVICE, 16);
            if matches!(port.node, Node::Map(..)) {
                self.argument(port, &ty, reg)?;
                ports.push(reg);
            } else {
                for value in self.ends(port, &ty)? {
                    ports.push(reg);
                    self.put_argument(value, reg)?;
                    reg += 1;
                }
            }
        }
        self.at = at;
        let pair = |list: &[u32]| (list.first().copied(), list.get(1).copied());
        let mut flags = target.flags;
        if target.port.is_some() {
            flags |= 2;
        }
        self.put(match kind {
            Translation::Snat | Translation::Dnat => Kx::Nat(Nat {
                source: kind == Translation::Snat,
                family: u32::from(family.unwrap_or(self.family)),
                addr: pair(&addrs),
                port: pair(&ports),
                flags,
            }),
            Translation::Masquerade => Kx::Masq { port: pair(&ports), flags },
            Translation::Redirect => Kx::Redir { port: pair(&ports), flags },
        });
        Ok(())
    }
    /// The family of the addresses that a map with a name gives, or that its key has.
    fn family_of_map(&mut self, e: &Expr) -> Option<u8> {
        let Node::Map(key, to) = &e.node else { return None };
        if let Some(data) = self.map_data(to) {
            match data.first().ty.id {
                7 => return Some(2),
                8 => return Some(10),
                _ => {}
            }
        }
        fn find(e: &Expr) -> Option<u8> {
            match &e.node {
                Node::Payload(Payload { header: Some((h, _)), tunnel: None, .. }) if *h == &IP => Some(2),
                Node::Payload(Payload { header: Some((h, _)), tunnel: None, .. }) if *h == &IP6 => Some(10),
                Node::Concat(parts) => parts.iter().find_map(find),
                _ => None,
            }
        }
        find(key)
    }
    fn map_data(&self, to: &Expr) -> Option<Ty> {
        match &to.node {
            Node::Named(name) => self.world.set(self.family, &self.table, name)?.data,
            _ => None,
        }
    }
    /// The one value or the two ends of a range, as a statement takes them.
    fn ends(&mut self, e: &Expr, ty: &Ty) -> Result<Vec<Expr>> {
        if !e.is_constant() {
            let field = self.field(e)?;
            if field.ty.len() != ty.len() {
                let what = format!("datatype mismatch: expected {}, expression has type {}", ty.about(), field.ty.about());
                return Err(Trouble::with(e.at, self.at, what));
            }
            return Ok(vec![field]);
        }
        let value = self.constant(e, ty.first())?;
        Ok(match wide_ends(&value, ty.first()) {
            Some((a, b)) if a != b => vec![number(a, ty), number(b, ty)],
            Some((a, _)) => vec![number(a, ty)],
            None => vec![value],
        })
    }
    fn put_argument(&mut self, value: Expr, reg: u32) -> Result<()> {
        if value.is_constant() {
            let part = value.part();
            self.put(Kx::Immediate(reg, Data::Value(value_bytes(&value, part))));
        } else {
            self.load_value(&value, (reg - 1) * 4);
        }
        Ok(())
    }

    fn tproxy(&mut self, target: &Target) -> Result<()> {
        let at = self.at;
        if !self.layers.asks_transport {
            return Err(Trouble::new(at, "Transparent proxy support requires transport protocol match"));
        }
        let mut family = target.family.unwrap_or(if self.family == 1 { 0 } else { self.family });
        if let (Some(net), 0) = (self.layers.sure_net(), family) {
            let what = format!("conflicting protocols specified: {} vs. unknown. You must specify ip or ip6 family in tproxy statement", net.name);
            return Err(Trouble::with(at, self.net_at, what));
        }
        if target.addr.is_some() && family == 0 {
            return Err(Trouble::new(at, "specify `tproxy ip' or 'tproxy ip6' in inet table to disambiguate"));
        }
        if matches!(family, 2 | 10) {
            if let Some(net) = self.layers.other_net(if family == 10 { &IP6 } else { &IP }) {
                let what = format!("conflicting protocols specified: {} vs. {}. You must specify ip or ip6 family in tproxy statement",
                    net.name, proto::family_word(family));
                return Err(Trouble::with(at, self.net_at, what));
            }
        }
        if !matches!(self.family, 1 | 2 | 10) {
            return Err(Trouble::new(at, "transparent proxying is only supported for IPv4/IPv6/INET"));
        }
        let mut reg = 1;
        let (mut addr, mut port) = (None, None);
        if let Some(value) = &target.addr {
            self.argument(value, &address_type(family == 10), reg)?;
            addr = Some(reg);
            reg += 1;
        }
        if let Some(value) = &target.port {
            self.argument(value, &Ty::one(&types::INET_SERVICE, 16), reg)?;
            port = Some(reg);
        }
        self.at = at;
        if family == 1 {
            family = 0;
        }
        self.put(Kx::Tproxy { family: u32::from(family), addr, port });
        Ok(())
    }

    fn dup(&mut self, to: Option<&Expr>, dev: Option<&Expr>) -> Result<()> {
        let at = self.at;
        let Some(to) = to else { return Ok(()) };
        let device = Ty::one(&types::IFACE_INDEX, 32);
        match self.family {
            5 => {
                if dev.is_some() {
                    return Err(Trouble::new(at, "cannot specify device"));
                }
                self.argument(to, &device, 1)?;
                self.put(Kx::Dup { addr: None, dev: Some(1) });
            }
            2 | 10 => {
                self.argument(to, &address_type(self.family == 10), 1)?;
                let mut reg = None;
                if let Some(dev) = dev {
                    self.argument(dev, &device, 2)?;
                    reg = Some(2);
                }
                self.put(Kx::Dup { addr: Some(1), dev: reg });
            }
            _ => return Err(Trouble::new(at, "unsupported family")),
        }
        Ok(())
    }

    /// Write a field of the packet, or a mark of it.
    fn assign(&mut self, to: &Expr, value: &Expr) -> Result<()> {
        let at = self.at;
        let to_field = self.field(to)?;
        let ty = to_field.ty.clone();
        let part = ty.first();
        if !value.is_constant() && !matches!(value.node, Node::Map(..)) {
            self.room = part.bits;
            let from = self.field(value)?;
            self.room = 0;
            let number = |p: Part| !matches!(p.ty.id, 7..=9);
            let is_mark = part.ty.order == Order::Host && !part.ty.is_text() && part.ty.id != types::CLASSID.id;
            let is_drawn = matches!(from.node, Node::Numgen { .. } | Node::Symhash { .. } | Node::Jhash { .. }) && part.ty.is_integer();
            let same = from.part().ty.id == part.ty.id;
            let fits = is_drawn || from.part().len() <= part.len() && (same || is_mark || number(from.part()) && number(part));
            if !fits || from.ty.0.len() > 1 {
                let what = format!("datatype mismatch: expected {}, expression has type {}", ty.about(), from.ty.about());
                return Err(Trouble::with(value.at, Span { last: at.last.min(value.at.first.saturating_sub(1)), ..at }, what));
            }
        }
        match &to_field.node {
            Node::Payload(p) if p.at % 8 != 0 || p.bits % 8 != 0 || p.bits == 8 && has_sum(p) => {
                return self.assign_bits(p, value, part);
            }
            Node::Payload(p) => {
                self.argument(value, &ty, 1)?;
                self.at = at;
                let (offset, len) = place(p.at, p.bits);
                self.put(payload_set(p, offset + skip(p), len, 1));
            }
            Node::Exthdr(x) => {
                self.argument(value, &ty, 1)?;
                self.at = at;
                let (offset, len) = place(x.at, x.bits);
                self.put(Kx::Exthdr(kx::Exthdr { way: Way::From(1), kind: x.kind, offset, len, present: false, op: x.group }));
            }
            Node::Meta(key) => {
                self.argument(value, &ty, 1)?;
                self.at = at;
                self.put(Kx::Meta(Way::From(1), key.number));
            }
            Node::Ct(key, dir) => {
                self.argument(value, &ty, 1)?;
                self.at = at;
                self.put(Kx::Ct { way: Way::From(1), key: key.number, dir: *dir });
            }
            _ => return Err(Trouble::new(to.at, "expression cannot be written")),
        }
        Ok(())
    }
    /// What constants do to a field that a statement writes back to its place.
    fn changes(&mut self, p: &Payload, value: &Expr) -> Result<Option<Change>> {
        let value = self.field(value)?;
        let found = Self::masks(&value).filter(|(base, _)| matches!(&base.node, Node::Payload(q) if q == p));
        Ok(found.map(|(_, change)| change))
    }
    /// Write a field that shares its bytes with others. The checksum counts by twos, so an even
    /// number of bytes is read, changed, and written back.
    fn assign_bits(&mut self, p: &Payload, value: &Expr, part: Part) -> Result<()> {
        let at = self.at;
        let (mut offset, mut len) = place(p.at, p.bits);
        let skip = skip(p);
        if len == 1 && (p.header.is_some() || p.base == proto::INNER) {
            if (offset + skip) % 2 == 1 {
                offset -= 1;
            }
            len = 2;
        }
        let shift = (offset + len) * 8 - p.at - p.bits;
        let bits = types::most(p.bits) << shift;
        let keep = types::most(len * 8) & !bits;
        let load = Kx::Payload { reg: 1, base: p.base, offset: offset + skip, len };
        if value.is_constant() {
            let n = self.constant(value, part)?.number().unwrap_or(0) << shift;
            self.put(load);
            self.put(mask_step(1, len, keep, n, Order::Big));
        } else if let Some(change) = if matches!(value.node, Node::Map(..)) { None } else { self.changes(p, value)? } {
            self.put(load);
            self.put(mask_step(1, len, keep | (change.mask << shift & bits), change.xor << shift & bits, Order::Big));
        } else {
            return Err(Trouble::new(value.at, "payload statement for this expression is not supported"));
        }
        self.at = at;
        self.put(payload_set(p, offset + skip, len, 1));
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn dynset(&mut self, op: u32, name: &str, set_id: u32, set: &Set, key: &Expr, data: Option<&Expr>, timeout: Option<u64>, with: &[Stmt], at: &Expr) -> Result<()> {
        let key = self.key_for(key, Some(&set.key))?;
        self.same_type(&key, &set.key, at)?;
        fits(&key, &set.key, name, at)?;
        let mut to = None;
        let value = match (data, &set.data) {
            (Some(value), Some(ty)) => Some((value, ty.clone())),
            (Some(value), None) => return Err(Trouble::new(value.at, "Expression is not a map")),
            _ => None,
        };
        let field = match &value {
            Some((value, ty)) if ty.0.len() > 1 => Some(self.key_for(value, Some(ty))?),
            Some((value, _)) if !value.is_constant() && !matches!(value.node, Node::Map(..)) => Some(self.field(value)?),
            _ => None,
        };
        if let (Some(field), Some(ty)) = (&field, &set.data) {
            fits(field, ty, name, at)?;
        }
        self.load_ordered(&key, 0, set.flags & INTERVAL != 0);
        if let Some((value, ty)) = value {
            // The value follows the parts of the key. A key of one part has whole registers.
            let slot = match key.ty.0.len() {
                1 => 4 * key.ty.len().div_ceil(16),
                _ => key.ty.0.iter().map(|p| p.room()).sum::<usize>() / 4,
            } as Slot;
            let reg = register(slot);
            match field {
                Some(field) if ty.0.len() > 1 => self.load_ordered(&field, slot, false),
                Some(field) => {
                    self.load_as(&field, ty.first(), slot);
                }
                None => self.argument(value, &ty, reg)?,
            }
            to = Some(reg);
        }
        let exprs = with.iter().filter_map(|s| counting(&s.act)).collect();
        self.put(Kx::Dynset(Dynset { set: name.into(), set_id, op, key: 1, data: to, timeout, exprs }));
        Ok(())
    }
}

/// A value whose bits were moved may be larger than its field, or have more bytes. No element of a
/// set with a name says such a value where the type of the set is narrower.
fn fits(value: &Expr, wanted: &Ty, name: &str, at: &Expr) -> Result<()> {
    fn goes_left(e: &Expr) -> bool {
        matches!(&e.node, Node::Binary(op, a, _) if *op == Op::Left || goes_left(a))
    }
    let parts = if let Node::Concat(parts) = &value.node { &parts[..] } else { std::slice::from_ref(value) };
    for (part, wanted) in parts.iter().zip(&wanted.0) {
        let has = part.part();
        let is_narrower = goes_left(part) && has.bits > wanted.bits || has.len() > wanted.len();
        if moves(part) && is_narrower {
            let what = format!("The shifted value has {} bits, and @{name} takes values of {} bits", has.bits, wanted.bits);
            return Err(Trouble::with(part.at, at.at, what));
        }
    }
    Ok(())
}

/// The step that a statement is by itself.
pub fn counting(act: &Act) -> Option<Kx> {
    Some(match act {
        Act::Counter { packets, bytes } => Kx::Counter { packets: *packets, bytes: *bytes },
        Act::Limit(l) => Kx::Limit(*l),
        Act::Quota(q) => Kx::Quota(*q),
        Act::Count { count, over } => Kx::Connlimit { count: *count, over: *over },
        Act::Last(at) => Kx::Last(*at),
        Act::Notrack => Kx::Notrack,
        Act::Synproxy { mss, wscale, flags } => Kx::Synproxy { mss: *mss, wscale: *wscale, flags: *flags },
        _ => return None,
    })
}

fn ends(act: &Act) -> bool {
    match act {
        Act::Verdict(e) => matches!(e.node, Node::Verdict(code, _) if code != kx::CONTINUE),
        Act::Reject(_) | Act::Nat(..) | Act::Queue { .. } => true,
        _ => false,
    }
}

/// A field that says which header follows.
fn is_key(e: &Expr) -> bool {
    matches!(&e.node, Node::Payload(Payload { header: Some((h, f)), .. })
        if matches!(h.fields[*f].name, "protocol" | "nexthdr" | "type"))
}

/// The bytes that hold some bits: the first of them, and how many.
pub fn place(at: u32, bits: u32) -> (u32, u32) {
    (at / 8, (at % 8 + bits).div_ceil(8))
}
/// The bytes that a register has of a field.
fn room(e: &Expr) -> usize {
    match &e.node {
        Node::Payload(p) => place(p.at, p.bits).1 as usize,
        Node::Exthdr(x) if !x.present => place(x.at, x.bits).1 as usize,
        Node::Binary(_, a, _) => room(a),
        _ => e.part().len(),
    }
}

pub fn order_of(part: Part) -> Order {
    match part.ty.order {
        Order::None if part.len() > 1 => Order::Big,
        other => other,
    }
}

fn mask_step(reg: u32, len: u32, mask: u128, xor: u128, order: Order) -> Kx {
    let value = |n| bytes(n, len as usize, order);
    Kx::Bitwise { sreg: reg, dreg: reg, len, bits: Bits::Mask(value(mask), value(xor)) }
}

fn is_tunnel_field(e: &Expr) -> bool {
    matches!(&e.node, Node::Payload(Payload { header: Some((h, _)), .. }) if *h == &VXLAN || *h == &GENEVE)
}

/// A step that looks at the packet inside a tunnel.
fn within(tunnel: Option<&'static Header>, step: Kx) -> Kx {
    let Some(tunnel) = tunnel else { return step };
    let (kind, head, flags) = match tunnel.id {
        18 => (1, 8, 0xf),
        19 => (2, 8, 0xf),
        21 => (4, 4, 0xe),
        _ => (3, 4, 0xc),
    };
    Kx::Inner { kind, head, flags, inside: Box::new(step) }
}

/// The value under everything that changes its bits.
pub fn bottom(e: &Expr) -> &Expr {
    match &e.node {
        Node::Binary(_, a, _) => bottom(a),
        _ => e,
    }
}
/// Whether a field is moved to the right end of its bytes, and those are turned around for it.
fn is_turned(e: &Expr) -> bool {
    match e.node {
        Node::Payload(Payload { at, bits, .. }) | Node::Exthdr(Exthdr { at, bits, present: false, .. }) => {
            (at + bits) % 8 != 0 && place(at, bits).1 > 1
        }
        _ => false,
    }
}
/// Whether something in a value moves its bits.
fn moves(e: &Expr) -> bool {
    matches!(&e.node, Node::Binary(op, a, _) if matches!(op, Op::Left | Op::Right) || moves(a))
}
/// The masks that follow each other, the first one first.
fn constants(e: &Expr) -> Vec<(Op, u128)> {
    match &e.node {
        Node::Binary(op @ (Op::And | Op::Or | Op::Xor), a, b) => {
            let mut all = constants(a);
            all.extend(b.number().map(|n| (*op, n)));
            all
        }
        _ => Vec::new(),
    }
}

/// Whether a header that is written has a checksum to keep right.
fn has_sum(p: &Payload) -> bool {
    p.base == proto::INNER || matches!(payload_set(p, 0, 0, 1), Kx::PayloadSet { sum, .. } if sum != 0)
}
/// The bytes before a tag in the header of its frame.
fn skip(p: &Payload) -> u32 {
    if p.header.is_some_and(|h| h.0 == &VLAN) { 14 } else { 0 }
}

/// The step that writes a register to the packet, with what the checksum needs.
pub fn payload_set(p: &Payload, offset: u32, len: u32, reg: u32) -> Kx {
    let (sum, sum_at) = match p.header {
        Some((h, _)) if h == &IP => (1, 10),
        Some((h, _)) => match h.id {
            4 | 5 | 14 => (1, 2),
            8 => (1, 16),
            10 => (2, 8),
            _ => (0, 0),
        },
        _ => (0, 0),
    };
    // Some fields count in the checksum of the transport protocol too, and a packet of UDP may have none.
    let flags = match p.header {
        Some((h, f)) => u32::from(matches!((h.id, h.fields[f].name), (12 | 13, "saddr" | "daddr" | "length" | "protocol" | "nexthdr")) || h == &UDP),
        None => u32::from(p.base == proto::INNER),
    };
    Kx::PayloadSet { reg, base: p.base, offset, len, sum, sum_at, flags }
}

/// `exists` and `missing` ask whether a header or a route is there at all.
fn ask_presence(left: &mut Expr, right: &Expr) {
    fn is_presence(e: &Expr) -> bool {
        match &e.node {
            Node::Symbol(w) => w == "exists" || w == "missing",
            Node::Set(elems) => elems.iter().any(|e| is_presence(&e.key)),
            _ => false,
        }
    }
    if !is_presence(right) {
        return;
    }
    match &mut left.node {
        Node::Exthdr(x) => {
            x.present = true;
            (x.at, x.bits) = (0, 8);
        }
        Node::Fib { check, .. } => *check = true,
        _ => {}
    }
}

pub fn field_type(p: &Payload) -> Ty {
    match p.header {
        Some((header, field)) => Ty::one(header.fields[field].ty, p.bits),
        None => Ty::one(&types::INTEGER, p.bits),
    }
}
pub fn exthdr_type(x: &Exthdr) -> Ty {
    if x.present {
        return Ty::one(&types::BOOLEAN, 8);
    }
    let ty = match (x.extra, x.field) {
        (Some(extra), Some(field)) => extra.fields[field].ty,
        _ => &types::INTEGER,
    };
    Ty::one(ty, x.bits)
}
pub fn fib_type(result: u32, check: bool) -> Ty {
    match result {
        _ if check => Ty::one(&types::FOUND, 32),
        1 => Ty::one(&types::IFACE_INDEX, 32),
        2 => Ty::one(&types::IFNAME, 128),
        _ => Ty::one(&types::FIB_ADDRTYPE, 32),
    }
}
/// The type of an expression that needs nothing else.
pub fn plain_type(node: &Node) -> Ty {
    match node {
        Node::Payload(p) => field_type(p),
        Node::Exthdr(x) => exthdr_type(x),
        Node::Meta(key) | Node::Ct(key, _) | Node::Rt(key) | Node::Socket(key, _) => Ty::one(key.ty, key.bits),
        Node::Fib { result, check, .. } => fib_type(*result, *check),
        Node::Osf { .. } => Ty::one(&types::STRING, 128),
        Node::Ipsec { key, .. } => match key {
            1 | 3 => Ty::one(&types::IPV4_ADDR, 32),
            2 | 4 => Ty::one(&types::IPV6_ADDR, 128),
            5 => Ty::one(&types::HOST_INTEGER, 32),
            _ => Ty::one(&types::INTEGER, 32),
        },
        Node::Numgen { .. } | Node::Jhash { .. } | Node::Symhash { .. } => Ty::one(&types::HOST_INTEGER, 32),
        Node::Binary(_, a, _) => plain_type(&a.node),
        Node::Concat(parts) => Ty(parts.iter().map(|p| plain_type(&p.node).first()).collect()),
        _ => Ty::default(),
    }
}
pub fn address_type(is_six: bool) -> Ty {
    if is_six { Ty::one(&types::IPV6_ADDR, 128) } else { Ty::one(&types::IPV4_ADDR, 32) }
}

pub fn check_size(ty: &Ty, at: Span) -> Result<()> {
    let bits: usize = ty.0.iter().map(|p| p.room() * 8).sum();
    if bits > 512 {
        return Err(Trouble::new(at, format!("Concatenation of size {bits} exceeds maximum size of 512")));
    }
    Ok(())
}

pub fn number(n: u128, ty: &Ty) -> Expr {
    Expr::typed(Node::Number(n), ty.clone())
}

/// Whether a key stands for more than one value.
pub fn is_wide(e: &Expr) -> bool {
    match &e.node {
        Node::Prefix(..) | Node::Range(..) | Node::Text(_, true) => true,
        Node::Concat(parts) => parts.iter().any(is_wide),
        _ => false,
    }
}

/// The first and the last value of what a constant stands for.
pub fn wide_ends(e: &Expr, part: Part) -> Option<(u128, u128)> {
    match &e.node {
        Node::Number(n) => Some((*n, *n)),
        Node::Range(a, b) => Some((a.number()?, b.number()?)),
        Node::Prefix(a, length) => {
            let host = types::most(part.bits - (*length).min(part.bits));
            let host = if part.bits == *length { 0 } else { host };
            let n = a.number()?;
            Some((n & !host, n | host))
        }
        // Names of interfaces are ordered by their letters.
        Node::Text(text, more) => {
            let mut low = text.as_bytes().to_vec();
            let mut high = low.clone();
            low.resize(16, 0);
            high.resize(16, if *more { 0xff } else { 0 });
            Some((types::value_of(&low, Order::Big), types::value_of(&high, Order::Big)))
        }
        _ => None,
    }
}

/// The bytes of a constant in a register.
pub fn value_bytes(e: &Expr, part: Part) -> Vec<u8> {
    match &e.node {
        Node::Text(text, _) => {
            let mut bytes = text.as_bytes().to_vec();
            bytes.resize(part.len(), 0);
            bytes
        }
        _ => bytes(e.number().unwrap_or(0), part.len(), order_of(part)),
    }
}

/// Read a constant as a value of a type: words become numbers, and signs between them are worked
/// out.
pub fn constant(names: &Names, e: &Expr, part: Part) -> Result<Expr> {
    constant_of(names, e, part, false)
}
/// The same, where a mask of a type that is no number may be made of moved bits.
fn constant_of(names: &Names, e: &Expr, part: Part, free: bool) -> Result<Expr> {
    let typed = |node: Node| Expr { node, at: e.at, ty: Ty(vec![part]) };
    let ty = part.ty;
    Ok(match &e.node {
        Node::Symbol(text) => {
            if ty.id == 0 {
                return Err(Trouble::new(e.at, "Could not parse symbolic invalid expression"));
            }
            symbol(names, text, part, e.at).map(typed)?
        }
        Node::Text(text, more) => {
            if !ty.is_text() {
                if *more {
                    return Err(Trouble::new(e.at, format!("Could not parse {}", ty.about)));
                }
                return symbol(names, text, part, e.at).map(typed);
            }
            if text.is_empty() {
                let what = if *more { "All-wildcard strings are not supported" } else { "Empty string is not allowed" };
                return Err(Trouble::new(e.at, what));
            }
            if text.len() >= 16 {
                return Err(Trouble::new(e.at, "String exceeds maximum length of 16"));
            }
            typed(Node::Text(text.clone(), *more))
        }
        Node::Number(n) => typed(Node::Number(*n)),
        Node::Prefix(inside, length) => {
            let value = constant(names, inside, part)?;
            if *length > part.bits {
                let what = format!("Prefix length {length} is invalid for type of {} bits width", part.bits);
                return Err(Trouble::new(e.at, what));
            }
            if ty.is_text() {
                return Err(Trouble::new(e.at, "Prefix expression is undefined for type"));
            }
            let host = if *length == part.bits { 0 } else { types::most(part.bits - length) };
            let n = value.number().unwrap_or(0) & !host;
            typed(Node::Prefix(Box::new(typed(Node::Number(n))), *length))
        }
        Node::Range(a, b) => {
            let (from, to) = (constant(names, a, part)?, constant(names, b, part)?);
            match (from.number(), to.number()) {
                (Some(a), Some(b)) if a > b => return Err(Trouble::new(e.at, "Range negative size")),
                (Some(a), Some(b)) if a == b => typed(Node::Number(a)),
                _ => typed(Node::Range(Box::new(from), Box::new(to))),
            }
        }
        Node::List(items) => {
            let mut bits = 0;
            for item in items {
                let value = constant(names, item, part)?;
                if !ty.is_mask() {
                    let what = format!("Basetype of type {} is not bitmask", ty.about);
                    return Err(Trouble::new(item.at, what));
                }
                bits |= value.number().unwrap_or(0);
            }
            typed(Node::Number(bits))
        }
        Node::Binary(op, a, b) => {
            let is_shift = matches!(op, Op::Left | Op::Right);
            let by = if is_shift { Part { ty: &types::HOST_INTEGER, bits: 32 } } else { part };
            let left = constant_of(names, a, part, free)?.number().unwrap_or(0);
            let right = constant_of(names, b, by, free)?.number().unwrap_or(0);
            if is_shift && !ty.is_integer() && !free {
                let what = format!("datatype mismatch, expected {}, expression has type integer", ty.about);
                return Err(Trouble::with(a.at.to(b.at), a.at, what));
            }
            typed(Node::Number(match op {
                Op::And => left & right,
                Op::Or => left | right,
                Op::Xor => left ^ right,
                Op::Left => left.checked_shl(right as u32).unwrap_or(0) & types::most(part.bits),
                Op::Right => left.checked_shr(right as u32).unwrap_or(0),
            }))
        }
        Node::Any => typed(Node::Any),
        Node::Set(_) => return Err(Trouble::new(e.at, "Set reference cannot be part of another set")),
        Node::Concat(parts) => {
            let at = parts.first().map_or(e.at, |p| p.at);
            return Err(Trouble::new(at, "Could not parse symbolic invalid expression"));
        }
        _ => return Err(Trouble::new(e.at, format!("Could not parse {}", ty.about))),
    })
}

fn symbol(names: &Names, text: &str, part: Part, at: Span) -> Result<Node> {
    if part.ty.is_text() && text.len() >= 16 {
        return Err(Trouble::new(at, "String exceeds maximum length of 16"));
    }
    match types::parse(part.ty, text, part.bits, names) {
        Ok(Value::Number(n)) => Ok(Node::Number(n)),
        Ok(Value::Text(text)) => Ok(Node::Text(text, false)),
        Err(why) => Err(Trouble::new(at, why)),
    }
}
