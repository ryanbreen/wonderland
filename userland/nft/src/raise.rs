//! From the steps that the kernel holds back to the statements of a rule. What the steps say and
//! no statement can say again becomes a statement of its own, which the listing shows as unknown.
use crate::ast::*;
use crate::elems::{Item, CATCH_ALL, END};
use crate::kx::{self, Bits, Data, Goal, Kx, Verdict, Way};
use crate::layers::*;
use crate::make::{address_type, bottom, exthdr_type, fib_type, number, order_of, payload_set, place, plain_type};
use crate::proto::{self, Extra, Header, GENEVE, GRE, GRETAP, IP6, VXLAN};
use crate::types::{self, value_of, Order};

/// How much a listing leaves out. Only `proof` knows whether a form says all that a rule does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    /// Without the checks that a later field brings, and with the shortest words.
    Short,
    /// Every match, with the names of the fields.
    Checked,
    /// The same, with every comparison as it is made.
    Full,
    /// Every match, with the places of the fields in the packet, and with numbers.
    Raw,
}

/// What a register holds.
#[derive(Clone, Debug)]
enum Held {
    /// The bytes of a constant.
    Bytes(Vec<u8>),
    /// A value of the packet, and the order that its bytes were turned to.
    Value(Expr, Option<Order>),
}

/// Where the checks stand that a field after them may stand for.
#[derive(Clone, Debug, Default)]
struct Pending {
    link: Option<usize>,
    vlan: Option<usize>,
    net: Option<Net>,
    transport: Option<usize>,
    icmp: Option<usize>,
    /// This match stands for the check that the packet has an Ethernet header.
    link_by: Option<usize>,
}

/// A check of the network protocol. A field stands for it only where it brings the same one.
#[derive(Clone, Debug)]
struct Net {
    at: usize,
    check: Check,
    /// What was known of the packet before.
    before: Layers,
}

struct Raiser<'a> {
    table: &'a Table,
    form: Form,
    held: Vec<Option<Held>>,
    layers: Layers,
    inner: Layers,
    pending: Pending,
    pending_inner: Pending,
    /// The checks of the network and of the transport protocol that the rule begins with.
    front: (Option<Net>, Option<usize>),
    /// The last of IPv4 and IPv6 that a match has named.
    said: Option<&'static Header>,
    /// A later part of the same key is a field of the header of Ethernet, whose check stands before
    /// the key and comes only with that part.
    is_link_ahead: bool,
    out: Vec<Option<Stmt>>,
}

/// Read a rule of a table back.
pub fn rule(table: &Table, raw: &Raw, form: Form) -> Rule {
    let mut raiser = Raiser {
        table,
        form,
        held: vec![None; 20],
        layers: Layers::new(table.family),
        inner: Layers::new(7),
        pending: Pending::default(),
        pending_inner: Pending::default(),
        front: (None, None),
        said: None,
        is_link_ahead: false,
        out: Vec::new(),
    };
    for step in &raw.steps {
        if raiser.step(step).is_none() {
            raiser.push(Act::Foreign(kx::describe(step).trim_end().into()));
        }
    }
    let stmts = raiser.out.into_iter().flatten().collect();
    let comment = Reader8(&raw.user).find(0).map(crate::wire::text);
    Rule { stmts, comment, handle: Some(raw.handle), ..Rule::default() }
}

/// The attributes that a program leaves with a thing for itself: a byte for the type, a byte for
/// the length, and the value.
#[derive(Clone, Copy)]
pub struct Reader8<'a>(pub &'a [u8]);

impl<'a> Iterator for Reader8<'a> {
    type Item = (u8, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let (kind, length) = (*self.0.first()?, usize::from(*self.0.get(1)?));
        let value = self.0.get(2..2 + length)?;
        self.0 = &self.0[2 + length..];
        Some((kind, value))
    }
}

impl<'a> Reader8<'a> {
    pub fn find(self, kind: u8) -> Option<&'a [u8]> {
        for (other, value) in self {
            if other == kind {
                return Some(value);
            }
        }
        None
    }
    pub fn u32(self, kind: u8) -> Option<u32> {
        Some(u32::from_ne_bytes(self.find(kind)?.try_into().ok()?))
    }
}

/// The first four-byte word of a register.
fn slot(reg: u32) -> Option<usize> {
    match reg {
        1..=4 => Some((reg as usize - 1) * 4),
        8..=23 => Some(reg as usize - 8),
        _ => None,
    }
}

impl Net {
    /// Whether a field of this protocol would bring this check, had it not been there: at the place
    /// of the field, with all that the rule says up to it.
    fn is_of(&self, now: &Layers, family: u8, header: &Header, by_type: bool, tunnel: Option<&'static Header>) -> bool {
        let is_known = self.before.sure_net().is_none() && self.before.other_net(header).is_none();
        let then = self.before.with_link(now, self.check);
        tunnel.is_some() || is_known && then.check_of(family, header, by_type, tunnel) == self.check
    }
}

impl Pending {
    /// The check of the network protocol that a field brings itself.
    fn brought(&mut self, now: &Layers, family: u8, header: &Header, by_type: bool, tunnel: Option<&'static Header>) -> Option<usize> {
        let by = self.link_by;
        // The field stands behind the tag, so a field of the tag after it can't bring that check.
        if now.has_tag() {
            self.vlan = None;
        }
        self.net.take_if(|n| n.is_of(now, family, header, by_type, tunnel) && (tunnel.is_some() || by != Some(n.at))).map(|n| n.at)
    }
}

impl Raiser<'_> {
    fn push(&mut self, act: Act) {
        // Only matches in a row stand for each other.
        if !matches!(act, Act::Match(..)) {
            // A header that is an extension brings its check to the start of the rule, before a map.
            if !matches!(act, Act::Verdict(_)) {
                self.front = (None, None);
            }
            let pending = std::mem::take(&mut self.pending);
            self.pending_inner = Pending::default();
            if matches!(act, Act::Verdict(_)) {
                let is_first = |at: usize| self.out[..at].iter().all(Option::is_none);
                if let Some(net) = pending.net.filter(|n| is_first(n.at)) {
                    self.front.0 = Some(net);
                }
                if let Some(at) = pending.transport.filter(|at| is_first(*at)) {
                    self.front.1 = Some(at);
                }
            }
        }
        if let Act::Set(to, _) | Act::Reset(to) = &act {
            if let Some(base) = written(to) {
                self.layers.forget(base, self.table.family);
            }
        }
        self.out.push(Some(Stmt { act, at: Span::default() }));
    }
    fn hold(&mut self, reg: u32, held: Held) -> Option<()> {
        *self.held.get_mut(slot(reg)?)? = Some(held);
        Some(())
    }
    fn value(&mut self, reg: u32, node: Node, ty: Ty) -> Option<()> {
        self.hold(reg, Held::Value(Expr::typed(node, ty), None))
    }
    fn at(&self, reg: u32) -> Option<&Held> {
        self.held.get(slot(reg)?)?.as_ref()
    }

    /// One step. None says that it makes no sense here.
    fn step(&mut self, step: &Kx) -> Option<()> {
        match step {
            Kx::Immediate(0, Data::Verdict(verdict)) => {
                let verdict = self.verdict(verdict);
                self.push(Act::Verdict(verdict));
            }
            Kx::Immediate(reg, Data::Value(bytes)) => self.hold(*reg, Held::Bytes(bytes.clone()))?,
            Kx::Immediate(..) => return None,
            Kx::Payload { reg, base, offset, len } => {
                let node = Node::Payload(Payload { header: None, base: *base, at: offset * 8, bits: len * 8, tunnel: None });
                self.value(*reg, node, Ty::one(&types::INTEGER, len * 8))?;
            }
            Kx::Inner { kind, inside, .. } => self.inside(*kind, inside)?,
            Kx::Meta(Way::To(reg), key) => {
                let key = proto::META.iter().find(|k| k.number == *key)?;
                self.value(*reg, Node::Meta(key), Ty::one(key.ty, key.bits))?;
            }
            Kx::Ct { way: Way::To(reg), key, dir } => {
                let key = proto::CT.iter().find(|k| k.number == *key)?;
                let mut ty = Ty::one(key.ty, key.bits);
                if matches!(key.number, 8 | 9) {
                    let is_six = self.layers.sure_net() == Some(&IP6);
                    ty = address_type(is_six);
                    if self.form != Form::Short {
                        return self.value(*reg, Node::Ct(key, *dir), ty);
                    }
                    // The word for it names the family.
                    let number = key.number + if is_six { 13 } else { 11 };
                    let named = proto::CT.iter().find(|k| k.number == number)?;
                    self.value(*reg, Node::Ct(named, *dir), ty)?;
                    self.has_family();
                    return Some(());
                }
                self.value(*reg, Node::Ct(key, *dir), ty)?;
            }
            Kx::Exthdr(x) if matches!(x.way, Way::To(_)) => {
                let Way::To(reg) = x.way else { return None };
                let found = exthdr(x);
                self.value(reg, Node::Exthdr(found), exthdr_type(&found))?;
            }
            Kx::Fib { dreg, result, flags } => {
                let check = flags & 0x20 != 0;
                self.value(*dreg, Node::Fib { flags: flags & 0x1f, result: *result, check }, fib_type(*result, check))?;
            }
            Kx::Rt { dreg, key } => {
                let key = proto::RT.iter().find(|k| k.number == *key)?;
                self.value(*dreg, Node::Rt(key), Ty::one(key.ty, key.bits))?;
            }
            Kx::Socket { dreg, key, level } => {
                let key = proto::SOCKET.iter().find(|k| k.number == *key)?;
                self.value(*dreg, Node::Socket(key, *level), Ty::one(key.ty, key.bits))?;
            }
            Kx::Osf { dreg, ttl, version } => {
                let node = Node::Osf { ttl: *ttl, version: *version };
                let ty = plain_type(&node);
                self.value(*dreg, node, ty)?;
            }
            Kx::Ipsec { dreg, key, out, spnum } => {
                let node = Node::Ipsec { out: *out, spnum: *spnum, key: *key };
                let ty = plain_type(&node);
                self.value(*dreg, node, ty)?;
            }
            Kx::Numgen { dreg, modulus, random, offset } => {
                let node = Node::Numgen { random: *random, modulus: *modulus, offset: *offset };
                self.value(*dreg, node, Ty::one(&types::HOST_INTEGER, 32))?;
            }
            Kx::Symhash { dreg, modulus, offset } => {
                let node = Node::Symhash { modulus: *modulus, offset: *offset };
                self.value(*dreg, node, Ty::one(&types::HOST_INTEGER, 32))?;
            }
            Kx::Hash { sreg, dreg, len, modulus, seed, offset } => {
                let of = Box::new(self.gather(*sreg, *len as usize, &Ty::default(), false)?);
                let node = Node::Jhash { of, modulus: *modulus, seed: *seed, offset: *offset };
                self.value(*dreg, node, Ty::one(&types::HOST_INTEGER, 32))?;
            }
            Kx::Bitwise { sreg, dreg, len, bits } => self.bitwise(*sreg, *dreg, *len, bits)?,
            Kx::Byteorder { sreg, dreg, to_net, .. } => {
                // A value of the packet that is turned for a mark reads as itself.
                let held = match self.at(*sreg)?.clone() {
                    Held::Value(e, _) => Held::Value(e, Some(if *to_net { Order::Big } else { Order::Host })),
                    Held::Bytes(b) => Held::Bytes(b.into_iter().rev().collect()),
                };
                self.hold(*dreg, held)?;
            }
            Kx::Cmp { reg, op, value } => self.compare(*reg, *op, value)?,
            Kx::Range { reg, not, from, to } => {
                let (left, _) = self.one(*reg)?;
                let is_moved = shift_of(&left) != 0;
                let (left, shift) = self.masked(left, [from, to].map(|b| value_of(b, Order::Big)));
                let left = self.whole(left);
                let shift = if is_moved { 0 } else { shift };
                let ends = [from, to].map(|b| number(value_of(b, Order::Big) >> shift, &left.ty));
                let [a, b] = ends;
                let right = Expr::typed(Node::Range(Box::new(a), Box::new(b)), left.ty.clone());
                self.compared(if *not { Rel::Ne } else { Rel::Implicit }, left, right);
            }
            Kx::Lookup { set, reg, dreg, not, .. } => self.lookup(set, *reg, *dreg, *not)?,
            Kx::Object { kind, name } => {
                self.push(Act::Object(*kind, Expr::new(Node::Text(name.clone(), false), Span::default())));
            }
            Kx::ObjectMap { set, reg, .. } => {
                let found = self.table.sets.iter().find(|s| s.name == *set)?;
                let map = self.map(found, *reg)?;
                self.push(Act::Object(found.object, map));
            }
            Kx::PayloadSet { reg, base, offset, len, .. } => self.write(*reg, *base, *offset, *len, step)?,
            Kx::Meta(Way::From(reg), key) => {
                let key = proto::META.iter().find(|k| k.number == *key)?;
                let value = self.argument(*reg, &Ty::one(key.ty, key.bits))?;
                self.push(Act::Set(Expr::typed(Node::Meta(key), Ty::one(key.ty, key.bits)), value));
            }
            Kx::Ct { way: Way::From(reg), key, dir } => {
                let key = proto::CT.iter().find(|k| k.number == *key)?;
                let value = self.argument(*reg, &Ty::one(key.ty, key.bits))?;
                self.push(Act::Set(Expr::typed(Node::Ct(key, *dir), Ty::one(key.ty, key.bits)), value));
            }
            Kx::Exthdr(x) => {
                let Way::From(reg) = x.way else { return None };
                let to = exthdr(x);
                let ty = exthdr_type(&to);
                let value = self.argument(reg, &ty)?;
                self.push(Act::Set(Expr::typed(Node::Exthdr(to), ty), value));
            }
            Kx::ExthdrReset(kind) => {
                let extra = option(proto::TCP_OPTION, *kind);
                let x = Exthdr { extra, group: proto::TCP_OPTION, kind: *kind, field: None, at: 0, bits: 8, present: true };
                self.push(Act::Reset(Expr::typed(Node::Exthdr(x), Ty::default())));
            }
            Kx::Dynset(d) => {
                let set = self.table.sets.iter().find(|s| s.name == d.set)?;
                let key = self.gather(d.key, set.key.len(), &set.key, true)?;
                let data = match d.data {
                    Some(reg) => Some(match &set.data {
                        Some(ty) if ty.0.len() > 1 => self.gather(reg, ty.len(), ty, true)?,
                        ty => self.argument(reg, &ty.clone().unwrap_or_default())?,
                    }),
                    None => None,
                };
                let with = d.exprs.iter().map(uncount).collect::<Option<Vec<_>>>()?;
                let with = with.into_iter().map(|act| Stmt { act, at: Span::default() }).collect();
                let set = Expr::new(Node::Named(d.set.clone()), Span::default());
                self.push(Act::Dynset { op: d.op, set, key, data, timeout: d.timeout, with });
            }
            Kx::Reject { kind, code } => self.reject(*kind, *code),
            Kx::Nat(n) => {
                let kind = if n.source { Translation::Snat } else { Translation::Dnat };
                let ty = address_type(n.family == 10);
                let addr = self.pair(n.addr, &ty)?;
                // The port of a map that gives both is not in a register that something else filled.
                let port = if gives_two(addr.as_ref()) { None } else { self.pair(n.port, &Ty::one(&types::INET_SERVICE, 16))? };
                let shows = self.table.family == 1 || gives_ranges(addr.as_ref());
                let family = shows.then_some(n.family as u8);
                self.push(Act::Nat(kind, Target { family, addr, port, flags: n.flags & !2 }));
            }
            Kx::Masq { port, flags } | Kx::Redir { port, flags } => {
                let is_masq = matches!(step, Kx::Masq { .. });
                let kind = if is_masq { Translation::Masquerade } else { Translation::Redirect };
                let port = self.pair(*port, &Ty::one(&types::INET_SERVICE, 16))?;
                self.push(Act::Nat(kind, Target { family: None, addr: None, port, flags: flags & !2 }));
            }
            Kx::Tproxy { family, addr, port } => {
                let addr = self.pair((*addr, None), &address_type(*family == 10))?;
                let port = self.pair((*port, None), &Ty::one(&types::INET_SERVICE, 16))?;
                let family = (self.table.family == 1 && *family != 0 && *family != 1).then_some(*family as u8);
                self.push(Act::Tproxy(Target { family, addr, port, flags: 0 }));
            }
            Kx::Dup { addr, dev } => {
                let device = Ty::one(&types::IFACE_INDEX, 32);
                let dev = self.pair((*dev, None), &device)?;
                let addr = self.pair((*addr, None), &address_type(self.table.family == 10))?;
                self.push(if addr.is_some() { Act::Dup(addr, dev) } else { Act::Dup(dev, None) });
            }
            Kx::Fwd { dev, addr, family } => {
                let dev = self.argument(*dev, &Ty::one(&types::IFACE_INDEX, 32))?;
                let addr = self.pair((*addr, None), &address_type(*family == 10))?;
                let family = addr.is_some().then_some(*family as u8);
                self.push(Act::Fwd { family, addr, dev });
            }
            Kx::Queue { from, total, flags } => {
                let ty = Ty::one(&types::HOST_INTEGER, 16);
                let first = number(u128::from(*from), &ty);
                let to = match total {
                    0 | 1 => first,
                    n => {
                        let last = number(u128::from(*from).saturating_add(u128::from(*n)).saturating_sub(1), &ty);
                        Expr::typed(Node::Range(Box::new(first), Box::new(last)), ty)
                    }
                };
                self.push(Act::Queue { to, flags: *flags });
            }
            Kx::QueueReg { reg, flags } => {
                let to = self.argument(*reg, &Ty::one(&types::HOST_INTEGER, 16))?;
                self.push(Act::Queue { to, flags: *flags });
            }
            Kx::Log(log) => self.push(Act::Log(log.clone(), None)),
            Kx::Flow(name) => {
                self.push(Act::Flow(Expr::new(Node::Named(name.clone()), Span::default())));
            }
            Kx::Extension(..) | Kx::Unknown(_) => return None,
            other => {
                let act = uncount(other)?;
                self.push(act);
            }
        }
        Some(())
    }

    fn inside(&mut self, kind: u32, step: &Kx) -> Option<()> {
        let tunnel: &'static Header = match kind {
            1 => &VXLAN,
            2 => &GENEVE,
            3 => &GRE,
            4 => &GRETAP,
            _ => return None,
        };
        match step {
            Kx::Payload { reg, base, offset, len } => {
                let (at, bits) = (offset * 8, len * 8);
                // The tunnel's own header is behind this base.
                let own = *base == 4;
                let raw = Payload { header: None, base: *base, at, bits, tunnel: (!own).then_some(tunnel) };
                let (node, ty) = if own {
                    let field = tunnel.fields.iter().position(|f| place(f.at, f.bits) == (*offset, *len))?;
                    let header = Some((tunnel, field));
                    let f = &tunnel.fields[field];
                    // The type and the flags are shown as numbers.
                    (Payload { header, base: proto::INNER, at: f.at, bits: f.bits, tunnel: None }, Ty::one(&types::INTEGER, f.bits))
                } else {
                    (raw, Ty::one(&types::INTEGER, bits))
                };
                self.value(*reg, Node::Payload(node), ty)
            }
            Kx::Meta(Way::To(reg), key) => {
                // Only the checks before a field look at these, so a payload stands in for them.
                let (base, at, bits) = match *key {
                    PROTOCOL => (proto::LINK, 96, 16),
                    L4PROTO => (99, 0, 8),
                    _ => return None,
                };
                let node = Node::Payload(Payload { header: None, base, at, bits, tunnel: Some(tunnel) });
                self.value(*reg, node, Ty::one(&types::INTEGER, bits))
            }
            _ => None,
        }
    }

    // Values.

    fn one(&self, reg: u32) -> Option<(Expr, Order)> {
        match self.at(reg)? {
            Held::Value(e, turned) => {
                let order = turned.unwrap_or_else(|| order_of(e.part()));
                Some((e.clone(), order))
            }
            Held::Bytes(_) => None,
        }
    }
    /// The value of so many bytes from a register on, which may have several parts.
    fn gather(&mut self, reg: u32, len: usize, ty: &Ty, is_named: bool) -> Option<Expr> {
        let first = slot(reg)?;
        // Some bits of the packet can be in more bytes than they fill.
        let len = if ty.0.len() == 1 { len.min(4) } else { len };
        let (mut at, mut parts) = (0, Vec::new());
        while at < len {
            let mut later = self.held.iter().take(first + len.div_ceil(4)).skip(first + at / 4 + 1).flatten();
            self.is_link_ahead = later.any(|h| matches!(h, Held::Value(e, _) if is_link(e)));
            let e = match self.held.get(first + at / 4)?.clone()? {
                Held::Value(e, turned) => {
                    let e = self.named(e);
                    let mut e = self.whole(as_port(e, ty.0.get(parts.len()).filter(|_| is_named)));
                    // One of several parts is a number of this machine if it was turned around.
                    let is_turned = turned == Some(Order::Host) && ty.0.len() > 1 && e.ty.0.len() == 1;
                    if is_turned && e.part().len() > 1 && order_of(e.part()) == Order::Big {
                        e.ty = Ty::one(&types::HOST_INTEGER, e.part().bits);
                    }
                    e
                }
                Held::Bytes(bytes) => {
                    let part = *ty.0.get(parts.len())?;
                    let mut e = constant(bytes.get(..part.len())?, part, order_of(part));
                    e.ty = Ty(vec![part]);
                    e
                }
            };
            at += e.ty.len().max(1).next_multiple_of(4);
            parts.push(e);
        }
        self.is_link_ahead = false;
        if parts.len() == 1 {
            return parts.pop();
        }
        let ty = Ty(parts.iter().map(Expr::part).collect());
        Some(Expr::typed(Node::Concat(parts), ty))
    }
    /// What a statement takes from a register: a constant of this type, or a value.
    fn argument(&mut self, reg: u32, ty: &Ty) -> Option<Expr> {
        match self.at(reg)?.clone() {
            Held::Bytes(bytes) => Some(constant(&bytes, ty.first(), order_of(ty.first()))),
            Held::Value(e, _) => {
                // The place of a value in the packet is told by a match only.
                let own = self.form;
                if own == Form::Raw {
                    self.form = Form::Full;
                }
                let e = self.named(e);
                let e = self.whole(e);
                self.form = own;
                Some(e)
            }
        }
    }
    /// The two registers of a range, which may hold the same.
    fn pair(&mut self, regs: (Option<u32>, Option<u32>), ty: &Ty) -> Option<Option<Expr>> {
        let Some(first) = regs.0 else { return Some(None) };
        let from = self.argument(first, ty)?;
        let Some(second) = regs.1.filter(|r| Some(*r) != regs.0) else { return Some(Some(from)) };
        if matches!(from.node, Node::Map(..)) {
            return Some(Some(from));
        }
        let to = self.argument(second, ty)?;
        Some(Some(span(from.number()?, to.number()?, ty)))
    }

    fn bitwise(&mut self, sreg: u32, dreg: u32, len: u32, bits: &Bits) -> Option<()> {
        let (e, order) = self.one(sreg)?;
        let Held::Value(_, turned) = *self.at(sreg)? else { return None };
        // A value that was made longer than its field is a number of this machine.
        let is_longer = matches!(bottom(&e).node, Node::Payload(_) | Node::Exthdr(_)) && len as usize > e.part().len();
        let order = if is_longer { Order::Host } else { order };
        let moves = matches!(bits, Bits::Left(_) | Bits::Right(_));
        // A value whose bits are moved has all bits of the register.
        let ty = if moves && e.ty.0.len() == 1 { Ty::one(e.part().ty, len * 8) } else { e.ty.clone() };
        let whole = types::most(len * 8);
        let with = |op: Op, e: Expr, n: u128, by: &Ty| {
            Expr::typed(Node::Binary(op, Box::new(e), Box::new(number(n, by))), ty.clone())
        };
        let count = Ty::one(&types::HOST_INTEGER, 32);
        // What was turned around to move its bits is a plain number from then on.
        let is_plain = moves && order == Order::Host
            && len > 1 && e.ty.0.len() == 1 && (is_longer || order_of(e.part()) == Order::Big);
        let is_moved = matches!(&e.node, Node::Binary(Op::Left | Op::Right, ..));
        let masks = if is_moved { Ty::one(&types::HEXADECIMAL, len * 8) } else { ty.clone() };
        let out = match bits {
            Bits::Mask(mask, xor) => {
                let (mask, xor) = (value_of(mask, order), value_of(xor, order));
                let (or, flips) = (xor & !mask, xor & mask);
                let keeps = (mask | or) & whole;
                let mut e = e;
                if keeps != whole {
                    e = with(Op::And, e, keeps, &masks);
                }
                if flips != 0 {
                    e = with(Op::Xor, e, flips, &masks);
                }
                if or != 0 {
                    e = with(Op::Or, e, or, &masks);
                }
                e
            }
            Bits::Left(n) => with(Op::Left, e, u128::from(*n), &count),
            Bits::Right(n) => {
                // A field that shares its bytes was moved to their right end.
                if let Node::Binary(Op::And, base, mask) = &e.node {
                    if let (Node::Payload(_) | Node::Exthdr(_), Some(mask)) = (&base.node, mask.number()) {
                        if let Some(field) = self.narrow(base, mask).filter(|f| shift_of(f) == *n) {
                            return self.hold(dreg, Held::Value(field, turned));
                        }
                    }
                }
                with(Op::Right, e, u128::from(*n), &count)
            }
            Bits::With(op, reg) => {
                let (other, _) = self.one(*reg)?;
                let op = match op {
                    3 => Op::And,
                    4 => Op::Or,
                    5 => Op::Xor,
                    _ => return None,
                };
                let (left, right) = (self.named(e), self.named(other));
                let (left, right) = (self.whole(left), self.whole(right));
                let ty = left.ty.clone();
                Expr::typed(Node::Binary(op, Box::new(left), Box::new(right)), ty)
            }
        };
        let out = if is_plain { Expr { ty: Ty::one(&types::HOST_INTEGER, len * 8), ..out } } else { out };
        self.hold(dreg, Held::Value(out, turned))
    }

    // Fields.

    fn layers_of(&mut self, tunnel: Option<&'static Header>) -> (&mut Layers, &mut Pending) {
        match tunnel {
            Some(_) => (&mut self.inner, &mut self.pending_inner),
            None => (&mut self.layers, &mut self.pending),
        }
    }
    /// The field that some bits of the packet are, where a header is known that has it.
    fn field(&self, e: &Expr, mask: Option<u128>) -> Option<Expr> {
        match &e.node {
            Node::Payload(p) if p.header.is_none() => {
                if self.form == Form::Raw {
                    return None;
                }
                let (at, bits) = match mask {
                    Some(mask) => run(mask, p.bits).map(|r| (p.at + r.0, r.1))?,
                    None => (p.at, p.bits),
                };
                let layers = if p.tunnel.is_some() { &self.inner } else { &self.layers };
                let (header, before) = header_at(layers, p.base, at)?;
                let fits = |i: &usize| allowed(layers, header, *i);
                let field = header.fields.iter().enumerate().filter(|(_, f)| f.at + before == at && f.bits == bits);
                let field = field.map(|f| f.0).find(fits)?;
                let ty = Ty::one(header.fields[field].ty, bits);
                let found = Payload { header: Some((header, field)), base: header.base, at: at - before, bits, tunnel: p.tunnel };
                Some(Expr::typed(Node::Payload(found), ty))
            }
            Node::Exthdr(x) if mask.is_some() && x.field.is_none() => {
                let (skip, bits) = run(mask?, x.bits)?;
                let found = with_field(Exthdr { at: x.at + skip, bits, ..*x });
                found.field?;
                Some(Expr::typed(Node::Exthdr(found), exthdr_type(&found)))
            }
            Node::Payload(p) => {
                // A field of a tunnel's header has its name already.
                let (header, field) = p.header?;
                let f = &header.fields[field];
                let whole = match mask {
                    None => true,
                    Some(mask) => mask == types::most(f.bits) << shift_of(e),
                };
                whole.then(|| e.clone())
            }
            _ => None,
        }
    }
    /// A name for the bits that a mask leaves, where the values that they are compared with have
    /// no others. If they do, the mask and its bytes stay as they are, or the rule would change.
    /// How far the bits are from the right end is returned with their name.
    fn masked(&self, e: Expr, values: impl IntoIterator<Item = u128>) -> (Expr, u32) {
        let (base, steps) = steps_of(&e);
        let is_bare = matches!(base.node, Node::Payload(Payload { header: None, .. }) | Node::Exthdr(Exthdr { field: None, .. }));
        let mut steps = steps;
        let mut field = match steps.first() {
            Some((Op::And, mask)) if is_bare => self.narrow(base, *mask),
            _ => None,
        };
        // Some bits of a field of an extension, whose bytes have no other name.
        if let (None, Node::Exthdr(x), Some((Op::And, mask)), true) = (&field, &base.node, steps.first(), is_bare) {
            let fills = |f: &Expr| matches!(&f.node, Node::Exthdr(f) if place(f.at, f.bits) == place(x.at, x.bits));
            let all = proto::EXTRAS.iter().filter(|e| e.group == x.group && e.kind == x.kind).flat_map(|e| e.fields);
            let mut masks = all.filter_map(|f| {
                let end = (x.at + x.bits).checked_sub(f.at + f.bits).filter(|_| f.at >= x.at)?;
                Some(types::most(f.bits) << end)
            });
            let found = masks.find_map(|m| Some((self.narrow(base, m).filter(|f| mask & !m == 0 && fills(f))?, m)));
            if let Some((found, whole)) = found {
                steps.insert(1, (Op::And, *mask));
                steps[0].1 = whole;
                field = Some(found);
            }
        }
        let Some(field) = field else {
            let shift = if steps.is_empty() { shift_of(&e) } else { 0 };
            return (self.named(e), shift);
        };
        let (shift, most) = (shift_of(&field), types::most(field.part().bits));
        let fits = |n: u128| n & types::most(shift) == 0 && n >> shift <= most;
        let of = |base: Expr, steps: &[(Op, u128)], shift: u32| {
            let ty = base.ty.clone();
            steps.iter().fold(base, |e, (op, n)| {
                Expr::typed(Node::Binary(*op, Box::new(e), Box::new(number(n >> shift, &ty))), ty.clone())
            })
        };
        if values.into_iter().all(fits) && steps[1..].iter().all(|s| fits(s.1)) {
            return (of(field, &steps[1..], shift), shift);
        }
        let ty = Ty::one(&types::HEXADECIMAL, base.part().bits);
        (of(Expr { ty, ..base.clone() }, &steps, 0), 0)
    }
    /// The field, or the bits of the packet, that a mask leaves of some bytes.
    fn narrow(&self, base: &Expr, mask: u128) -> Option<Expr> {
        // They are read as so many bytes, and a match of the part alone would read no more than its own.
        let part = match &base.node {
            Node::Payload(p) if p.header.is_none() => {
                let (skip, bits) = run(mask, p.bits)?;
                Some((p.at + skip, bits)).filter(|r| place(r.0, r.1) == place(p.at, p.bits))?
            }
            _ => (0, 0),
        };
        if let Some(found) = self.field(base, Some(mask)) {
            return Some(found).filter(|f| f.part().bits < base.part().bits);
        }
        let Node::Payload(p) = &base.node else { return None };
        if p.header.is_some() || self.form == Form::Raw || self.field(base, None).is_some() {
            return None;
        }
        let (at, bits) = Some(part).filter(|r| r.1 < p.bits)?;
        let found = Payload { at, bits, ..*p };
        Some(Expr::typed(Node::Payload(found), Ty::one(&types::HEXADECIMAL, bits)))
    }
    /// Give the fields in an expression their names, where one covers all its bytes.
    fn named(&self, e: Expr) -> Expr {
        self.named_in(e, false)
    }
    fn named_in(&self, e: Expr, is_masked: bool) -> Expr {
        match &e.node {
            Node::Payload(_) | Node::Exthdr(_) => match self.field(&e, None) {
                Some(found) => found,
                None if matches!(&e.node, Node::Payload(p) if p.header.is_none()) => {
                    let bits = e.part().bits;
                    // Several fields together are a plain number.
                    let is_whole = !is_masked && matches!(&e.node, Node::Payload(p) if self.split(p).len() > 1);
                    Expr { ty: Ty::one(if is_whole { &types::INTEGER } else { &types::HEXADECIMAL }, bits), ..e }
                }
                None => e,
            },
            Node::Binary(op, a, b) => {
                let mask = b.number().filter(|_| *op == Op::And);
                if let (Some(mask), Node::Payload(_) | Node::Exthdr(_)) = (mask, &a.node) {
                    if let Some(found) = self.narrow(a, mask) {
                        return found;
                    }
                }
                let a = self.named_in((**a).clone(), true);
                let is_shift = matches!(op, Op::Left | Op::Right);
                let is_plain = is_shift && e.part().ty.order == Order::Host && e.part().ty.is_integer();
                let ty = if is_plain { e.ty.clone() } else if is_shift { Ty::one(a.part().ty, e.part().bits) } else { a.ty.clone() };
                let mut b = (**b).clone();
                let is_moved = matches!(&a.node, Node::Binary(Op::Left | Op::Right, ..));
                if b.is_constant() && !matches!(op, Op::Left | Op::Right) && !is_moved {
                    b.ty = ty.clone();
                }
                Expr::typed(Node::Binary(*op, Box::new(a), Box::new(b)), ty)
            }
            _ => e,
        }
    }
    /// Bits that no header names are shown as numbers of so many digits. The checks before the
    /// headers of what is used are no longer needed.
    fn whole(&mut self, e: Expr) -> Expr {
        self.uses(&e);
        e
    }
    fn uses(&mut self, e: &Expr) {
        match &e.node {
            Node::Payload(p) => {
                let Some((header, field)) = p.header else { return };
                match header.base {
                    proto::NETWORK if p.tunnel.is_none() => self.front = (None, None),
                    proto::TRANSPORT if p.tunnel.is_none() => self.front.1 = None,
                    _ => {}
                }
                let needs_one_type = icmp_types(header, field).len() == 1;
                let net = self.layers.sure_net();

                let (next, family) = (self.out.len(), self.table.family);
                let is_ahead = self.is_link_ahead;
                let (layers, pending) = self.layers_of(p.tunnel);
                let mut now = layers.clone();
                if is_ahead {
                    now.without_link(pending.link.is_some(), pending.vlan.is_some());
                }
                let mut gone = Vec::new();
                match header.base {
                    proto::LINK => {
                        // Another field of the header brings the check too, and then the type may go.
                        pending.link_by = pending.link.is_some().then_some(next);
                        gone.push(pending.link.take());
                        if header == &proto::VLAN && header.fields[field].name != "type" {
                            gone.push(pending.vlan.take());
                        }
                    }
                    proto::NETWORK => {
                        gone.push(pending.brought(&now, family, header, false, p.tunnel));
                        // This field needs the check as it stands.
                        pending.net = None;
                    }
                    proto::TRANSPORT if layers.sure_transport() == Some(header.key) => {
                        let transport = pending.transport.take();
                        // A field of ICMP brings the check of the network with its own.
                        if (transport.is_some() || p.tunnel.is_some()) && matches!(header.id, 4 | 14) {
                            let below = if header.id == 4 { &proto::IP } else { &IP6 };
                            if p.tunnel.is_none() && net.is_none() {
                                return;
                            }
                            if p.tunnel.is_none() && net != Some(below) {
                                // It would bring the other protocol's.
                                pending.net = None;
                            } else {
                                gone.push(pending.brought(&now, family, below, true, p.tunnel));
                            }
                        }
                        gone.push(transport);
                        if needs_one_type && layers.icmp.len() == 1 {
                            gone.push(pending.icmp.take());
                        }
                    }
                    _ => {}
                }
                if p.tunnel.is_some_and(|t| t == &GRE || t == &GRETAP) {
                    gone.push(self.pending.transport.take());
                }
                self.drop(&gone);
            }
            Node::Exthdr(x) if matches!(x.group, proto::IPV6 | proto::IP_OPTION) => {
                let header = if x.group == proto::IPV6 { &IP6 } else { &proto::IP };
                self.brings_first(header, true);
            }
            Node::Ct(key, _) if matches!(key.number, 8 | 9) => {
                self.front.0 = None;
                self.has_family();
            }
            Node::Binary(_, a, b) => {
                self.uses(a);
                self.uses(b);
            }
            Node::Concat(parts) => parts.iter().for_each(|p| self.uses(p)),
            Node::Jhash { of, .. } => self.uses(of),
            _ => {}
        }
    }
    /// What needs a network protocol puts the check before everything else in the rule.
    fn brings_first(&mut self, header: &Header, by_type: bool) {
        let (family, now) = (self.table.family, &self.layers);
        let front = self.front.0.take().filter(|n| n.is_of(now, family, header, by_type, None)).map(|n| n.at);
        let brought = self.pending.brought(now, family, header, by_type, None);
        self.pending.net = None;
        let is_in_place = family != 7 && matches!(now.check_of(family, header, by_type, None), Check::Ether | Check::Tagged);
        let gone = [brought.filter(|at| is_in_place || self.is_early(*at)), front];
        self.drop(&gone);
    }
    /// Whether a check here says the same at the start of the rule: only matches are before it.
    fn is_early(&self, at: usize) -> bool {
        self.out[..at].iter().flatten().all(|s| matches!(s.act, Act::Match(..)))
    }
    /// An address of a connection that names its family needs no check of the packet's.
    fn has_family(&mut self) {
        let net = self.pending.net.take().filter(|n| matches!(n.check, Check::Family | Check::Protocol));
        self.drop(&[net.map(|n| n.at)]);
    }
    fn drop(&mut self, gone: &[Option<usize>]) {
        if self.form != Form::Short {
            return;
        }
        for at in gone.iter().flatten() {
            self.out[*at] = None;
        }
    }

    // Comparisons.

    fn compare(&mut self, reg: u32, op: u32, value: &[u8]) -> Option<()> {
        let (left, order) = self.one(reg)?;
        let rel = match op {
            0 => Rel::Implicit,
            1 => Rel::Ne,
            2 => Rel::Lt,
            3 => Rel::Le,
            4 => Rel::Gt,
            5 => Rel::Ge,
            _ => return None,
        };
        // Several fields beside each other were compared at once.
        if let (Node::Payload(p), true) = (&left.node, self.form != Form::Raw) {
            if p.header.is_none() && op == 0 && self.form != Form::Full {
                let fields = self.split(p);
                if fields.len() > 1 {
                    let mut value = value;
                    for field in fields {
                        let len = field.part().len();
                        let field = self.whole(field);
                        let part = field.part();
                        let right = constant(value.get(..len)?, part, order_of(part));
                        value = &value[len..];
                        let is_mask = part.ty.is_mask() && !part.ty.words.is_empty();
                        self.compared(if is_mask { Rel::Eq } else { Rel::Implicit }, field, right);
                    }
                    return Some(());
                }
            }
            if let Some((field, length)) = self.shorter(p) {
                let whole = field.part().bits;
                let field = self.whole(field);
                let n = value_of(value, Order::Big) << (whole - length);
                let ty = field.ty.clone();
                let right = Expr::typed(Node::Prefix(Box::new(number(n, &ty)), length), ty);
                self.compared(rel, field, right);
                return Some(());
            }
        }
        if let (Node::Ct(..), true) = (&left.node, matches!(left.part().ty.id, 7 | 8)) {
            let bits = value.len() as u32 * 8;
            let whole = left.part().bits;
            if bits > 0 && bits < whole {
                let n = value_of(value, Order::Big) << (whole - bits);
                let ty = left.ty.clone();
                let right = Expr::typed(Node::Prefix(Box::new(number(n, &ty)), bits), ty);
                self.compared(rel, left, right);
                return Some(());
            }
        }
        // A check inside a tunnel, which its field stands for.
        if let Node::Payload(Payload { base: 99, .. }) = &left.node {
            self.inner.is_transport(value_of(value, Order::Big) as u32);
            return (self.form == Form::Short).then_some(());
        }
        let order = if op > 1 && !matches!(left.node, Node::Binary(..)) { Order::Big } else { order };
        let n = value_of(value, if op > 1 { Order::Big } else { order });
        let (left, shift) = self.masked(left, [n]);
        let left = self.whole(left);
        let part = left.part();
        if part.ty.is_text() {
            return self.text(rel, left, value);
        }
        let n = n >> shift;
        // Any of some bits, none of them, or an address with a length.
        let is_field = |e: &Expr| matches!(self.form, Form::Short | Form::Checked) && !matches!(e.node, Node::Binary(..));
        if let Some((base, mask)) = match &left.node {
            Node::Binary(Op::And, base, mask) if is_field(base) => Some((base, mask)),
            _ => None,
        } {
            let mask = mask.number().unwrap_or(0);
            let is_mask = part.ty.is_mask();
            if is_mask && n == 0 && op < 2 {
                let rel = if op == 0 { Rel::Not } else { Rel::Implicit };
                let (base, ty) = ((**base).clone(), left.ty.clone());
                self.compared(rel, base, number(mask, &ty));
                return Some(());
            }
            let length = (!mask & types::most(part.bits)).leading_zeros() as i64 - (128 - i64::from(part.bits));
            let is_prefix = length >= 0 && mask == types::most(part.bits) & !types::most(part.bits - length as u32);
            if is_prefix && matches!(part.ty.id, 7 | 8) && op < 2 && n & !mask == 0 {
                let ty = left.ty.clone();
                let right = Expr::typed(Node::Prefix(Box::new(number(n, &ty)), length as u32), ty);
                let base = (**base).clone();
                self.compared(rel, base, right);
                return Some(());
            }
        }
        let is_binary = matches!(left.node, Node::Binary(..));
        let rel = match rel {
            Rel::Implicit if is_binary || part.ty.is_mask() && !part.ty.words.is_empty() || part.ty.id == 30 => Rel::Eq,
            other => other,
        };
        let right = number(n, &left.ty);
        self.compared(rel, left, right);
        Some(())
    }
    fn text(&mut self, rel: Rel, left: Expr, value: &[u8]) -> Option<()> {
        let is_whole = value.len() >= left.part().len();
        let text = crate::wire::text(value);
        let right = Expr::typed(Node::Text(text, !is_whole), left.ty.clone());
        self.compared(rel, left, right);
        Some(())
    }

    /// The fields whose bytes a payload covers one after the other.
    fn split(&self, p: &Payload) -> Vec<Expr> {
        let mut out = Vec::new();
        let (mut at, end) = (p.at, p.at + p.bits);
        while at < end {
            // As long as it goes, because a field may begin where a longer one does.
            let found = (1..=(end - at) / 8).rev().find_map(|bytes| {
                let part = Payload { at, bits: bytes * 8, ..*p };
                self.field(&Expr::typed(Node::Payload(part), Ty::default()), None)
            });
            let Some(found) = found else { return Vec::new() };
            at += found.part().bits;
            out.push(found);
        }
        out
    }
    /// The field that a payload is the beginning of, when an address has a length.
    fn shorter(&self, p: &Payload) -> Option<(Expr, u32)> {
        if p.header.is_some() || self.field(&Expr::typed(Node::Payload(*p), Ty::default()), None).is_some() {
            return None;
        }
        [32, 48, 128].into_iter().filter(|bits| *bits > p.bits).find_map(|bits| {
            let longer = Payload { bits, ..*p };
            let found = self.field(&Expr::typed(Node::Payload(longer), Ty::default()), None)?;
            matches!(found.part().ty.id, 7..=9).then_some((found, p.bits))
        })
    }

    /// A comparison is a match of the rule, and may be a check that a later field stands for.
    fn compared(&mut self, rel: Rel, left: Expr, right: Expr) {
        let at = self.out.len();
        let family = self.table.family;
        let (tunnel, name) = match &left.node {
            Node::Payload(p) => (p.tunnel, p.header.map(|(h, f)| (h, h.fields[f].name))),
            _ => (None, None),
        };
        let value = right.number().map(|n| n as u32).filter(|_| rel == Rel::Implicit);
        let is_net = |value| Header::network(value).is_some_and(|h| h != &proto::VLAN);
        let mut said = None;
        {
            let (layers, pending) = self.layers_of(tunnel);
            if let Some(value) = value {
                let was_bare = layers.no_link();
                let before = layers.clone();
                // A field brings the check of its protocol only if no other was named before.
                let is_first = !before.asks_transport;
                let net = |check| Some(Net { at, check, before: before.clone() });
                layers.asks(&left);
                layers.learn(if tunnel.is_some() { 7 } else { family }, &left, &[value]);
                if tunnel.is_none() {
                    said = layers.sure_net().filter(|n| *n == &proto::IP || *n == &IP6);
                }
                // Behind such a device, and for such a protocol, a field does not bring its check.
                let is_bare = layers.no_link() && tunnel.is_none();
                let is_strange = layers.other_net(&proto::IP).and(layers.other_net(&IP6)).is_some();
                if is_bare {
                    pending.net = None;
                }
                match (&left.node, name) {
                    // In IPv6 the next header may be an extension that the protocol comes after, so
                    // there it says more than the check of the protocol.
                    (_, Some((_, "protocol"))) if family == 2 && tunnel.is_none() => {
                        pending.transport = is_first.then_some(at);
                    }
                    (_, Some((h, "type"))) if matches!(h.name, "ether" | "vlan") => {
                        let check = if h.name == "ether" { Check::Ether } else { Check::Tagged };
                        // The word "vlan" stands for the usual tag alone.
                        if is_vlan(value) {
                            pending.vlan = (value == 0x8100 && h.name == "ether").then_some(at);
                            pending.net = pending.net.take().filter(|n| n.check != check);
                        } else if is_net(value) && !is_bare {
                            pending.net = net(check);
                        }
                    }
                    (_, Some((h, "type"))) if matches!(h.name, "icmp" | "icmpv6") => {
                        pending.icmp = before.icmp.is_empty().then_some(at);
                    }
                    (Node::Meta(key), _) => match key.number {
                        L4PROTO => pending.transport = (!is_strange && is_first).then_some(at),
                        NFPROTO => pending.net = net(Check::Family).filter(|_| !is_bare),
                        PROTOCOL if matches!(family, 5 | 7) && is_net(value) && !is_bare => {
                            pending.net = net(Check::Protocol);
                        }
                        IIFTYPE if value == 1 && !was_bare && !before.has_link() => pending.link = Some(at),
                        _ => {}
                    },
                    _ => {}
                }
            } else if let (Node::Set(elems), Rel::Implicit) = (&right.node, rel) {
                // Another look at the same field says that the first one is no check of a header.
                match (&left.node, name) {
                    (_, Some((_, "protocol" | "nexthdr"))) => pending.transport = None,
                    (Node::Meta(key), _) if key.number == L4PROTO => pending.transport = None,
                    (_, Some((h, "type"))) if matches!(h.name, "ether" | "vlan") => pending.net = None,
                    (Node::Meta(key), _) if matches!(key.number, NFPROTO | PROTOCOL) => pending.net = None,
                    _ => {}
                }
                layers.asks(&left);
                let values: Option<Vec<u32>> = elems.iter().map(|e| Some(e.key.number()? as u32)).collect();
                if let Some(values) = values.filter(|v| !v.is_empty()) {
                    layers.learn(if tunnel.is_some() { 7 } else { family }, &left, &values);
                }
            } else {
                layers.asks(&left);
            }
        }
        self.said = said.or(self.said);
        self.push(Act::Match(rel, left, right));
    }

    // Sets.

    fn lookup(&mut self, name: &str, reg: u32, dreg: Option<u32>, not: bool) -> Option<()> {
        let table = self.table;
        let set = table.sets.iter().find(|s| s.name == name)?;
        if let Some(dreg) = dreg {
            let map = self.map(set, reg)?;
            if dreg == 0 {
                self.push(Act::Verdict(map));
                return Some(());
            }
            return self.hold(dreg, Held::Value(map, None));
        }
        let (left, right) = self.sides(set, reg)?;
        let is_binary = matches!(left.node, Node::Binary(..));
        self.compared(if not { Rel::Ne } else if is_binary { Rel::Eq } else { Rel::Implicit }, left, right);
        Some(())
    }
    fn map(&mut self, set: &Set, reg: u32) -> Option<Expr> {
        let (left, right) = self.sides(set, reg)?;
        let ty = set.data.clone().unwrap_or_default();
        Some(Expr::typed(Node::Map(Box::new(left), Box::new(right)), ty))
    }
    /// A key and the set that it is looked up in, as its name or as its elements.
    fn sides(&mut self, set: &Set, reg: u32) -> Option<(Expr, Expr)> {
        let is_nameless = set.flags & ANONYMOUS != 0;
        let (left, shift) = match self.at(reg)?.clone() {
            // A field that shares its bytes may have been moved to their right end already.
            Held::Value(e, turned) if set.key.0.len() == 1 && is_nameless && matches!(e.node, Node::Binary(..)) => {
                let order = if set.flags & INTERVAL != 0 { Order::Big } else { turned.unwrap_or_else(|| order_of(e.part())) };
                // The end of a range is the first value behind it.
                let below = match steps_of(&e).1.first() {
                    Some((Op::And, mask)) => types::most(mask.trailing_zeros().min(127)),
                    _ => 0,
                };
                let values = set.items.iter().filter(|i| i.flags & CATCH_ALL == 0).map(|i| {
                    let n = value_of(&i.key, order);
                    match n.checked_sub(1) {
                        // A range has all values below the bits of its last one.
                        Some(last) if i.flags & END != 0 => if last & below == below { last & !below } else { n },
                        _ => n,
                    }
                });
                let (e, shift) = self.masked(e, values);
                (self.whole(e), shift)
            }
            _ => (self.gather(reg, set.key.len(), &set.key, !is_nameless)?, 0),
        };
        if set.flags & ANONYMOUS == 0 {
            return Some((left, Expr::typed(Node::Named(set.name.clone()), set.key.clone())));
        }
        let elems = elements(self.table, set, Some(&left.ty), shift, self.form);
        let right = Expr::typed(Node::Set(elems), left.ty.clone());
        Some((left, right))
    }
    fn verdict(&self, verdict: &Verdict) -> Expr {
        verdict_expr(self.table, verdict, self.form)
    }

    // Statements.

    fn reject(&mut self, kind: u32, code: u8) {
        let how = match (kind, code) {
            (1, _) => {
                if matches!(self.table.family, 2 | 10) {
                    let gone = [self.pending.transport.take().filter(|at| self.is_early(*at)), self.front.1.take()];
                    self.drop(&gone);
                }
                Refusal::Reset
            }
            // Behind a check of the protocol, "reject" alone is one of that protocol's messages.
            (2, 1) if self.form == Form::Short => Refusal::Default,
            (2, code) => Refusal::Icmp("icmpx", number(u128::from(code), &Ty::one(&types::ICMPX_CODE, 8))),
            (_, code) => {
                // Beside a type of Ethernet that is neither, the check of the packet's protocol says it.
                let net = self.layers.sure_net().filter(|n| *n == &proto::IP || *n == &IP6).or(self.said);
                let is_six = net == Some(&IP6);
                let (word, ty) = if is_six { ("icmpv6", &types::ICMPV6_CODE) } else { ("icmp", &types::ICMP_CODE) };
                self.brings_first(if is_six { &IP6 } else { &proto::IP }, false);
                let is_plain = matches!((self.table.family, code), (2, 3) | (10, 4));
                if is_plain { Refusal::Default } else { Refusal::Icmp(word, number(u128::from(code), &Ty::one(ty, 8))) }
            }
        };
        self.push(Act::Reject(how));
    }

    fn write(&mut self, reg: u32, base: u32, offset: u32, len: u32, sum: &Kx) -> Option<()> {
        // A field has a checksum that is kept right with it. Where the kernel's step keeps another
        // one, or none, the bytes have no name.
        let own = self.form;
        let mut found = None;
        for form in [own, Form::Full, Form::Raw] {
            self.form = form;
            found = self.writes(reg, base, offset, len);
            if matches!(&found, Some((Expr { node: Node::Payload(p), .. }, _)) if payload_set(p, offset, len, reg) == *sum) {
                break;
            }
        }
        self.form = own;
        let (field, value) = found?;
        self.push(Act::Set(field, value));
        Some(())
    }
    /// What is written, and its new value.
    fn writes(&mut self, reg: u32, base: u32, offset: u32, len: u32) -> Option<(Expr, Expr)> {
        let raw = Payload { header: None, base, at: offset * 8, bits: len * 8, tunnel: None };
        let whole = Expr::typed(Node::Payload(raw), Ty::one(&types::INTEGER, len * 8));
        // Some bits of what was there before were kept.
        if let Held::Value(e, _) = self.at(reg)?.clone() {
            if let Some((keep, flip)) = kept(&e, &raw) {
                let changed = !keep & types::most(len * 8) | flip;
                if let Some(field) = self.field(&whole, Some(changed)).filter(|_| keep & changed == 0) {
                    let field = self.whole(field);
                    let value = number((flip & changed) >> changed.trailing_zeros(), &field.ty);
                    return Some((field, value));
                }
                // Some bits of a field, or all of them, are changed by their own value.
                let around = self.around(&whole, changed);
                let is_known = |e: &Expr| !matches!(&e.node, Node::Payload(p) if p.header.is_some_and(|h| h.0 == &proto::TH));
                let Some((field, shift)) = around.filter(|a| is_known(&a.0) || keep & changed != 0) else {
                    // No field has them, so they are counted from the start of the header.
                    let (skip, bits) = run(changed, len * 8).filter(|_| keep & changed == 0)?;
                    let node = Node::Payload(Payload { at: raw.at + skip, bits, ..raw });
                    let ty = Ty::one(&types::HEXADECIMAL, bits);
                    let value = number((flip & changed) >> changed.trailing_zeros(), &ty);
                    return Some((Expr::typed(node, ty), value));
                };
                let field = self.whole(field);
                let bits = types::most(field.part().bits);
                let (keep, flip) = (keep >> shift & bits, flip >> shift & bits);
                let mut value = field.clone();
                let or = flip & !keep;
                for (op, n, idle) in [(Op::And, keep | or, bits), (Op::Xor, flip & keep, 0), (Op::Or, or, 0)] {
                    if n != idle {
                        let by = number(n, &field.ty);
                        value = Expr::typed(Node::Binary(op, Box::new(value), Box::new(by)), field.ty.clone());
                    }
                }
                return Some((field, value));
            }
        }
        let field = self.named(whole);
        let field = self.whole(field);
        let value = self.argument(reg, &field.ty.clone())?;
        Some((field, value))
    }
    /// The shortest field that has all these bits, and how far it is from the right end.
    fn around(&self, whole: &Expr, bits: u128) -> Option<(Expr, u32)> {
        if bits == 0 {
            return None;
        }
        let len = whole.part().bits;
        let last = bits.trailing_zeros();
        let least = 128 - bits.leading_zeros() - last;
        (least..=len).find_map(|size| {
            let ends = (last + least).saturating_sub(size)..=last.min(len - size);
            ends.rev().find_map(|end| Some((self.field(whole, Some(types::most(size) << end))?, end)))
        })
    }
}

/// Where a set with a name has ports, the bytes of a port are one, also behind a header that has
/// other fields there.
fn as_port(e: Expr, wanted: Option<&Part>) -> Expr {
    let Node::Payload(p) = e.node else { return e };
    let is_port = wanted.is_some_and(|w| w.ty.id == types::INET_SERVICE.id) && e.part().ty.id != types::INET_SERVICE.id;
    let field = proto::TH.fields.iter().position(|f| (f.at, f.bits) == (p.at, p.bits) && f.ty.id == types::INET_SERVICE.id);
    match field.filter(|_| is_port && p.base == proto::TRANSPORT && p.tunnel.is_none()) {
        Some(field) => {
            let node = Node::Payload(Payload { header: Some((&proto::TH, field)), ..p });
            Expr::typed(node, Ty::one(&types::INET_SERVICE, p.bits))
        }
        None => e,
    }
}

/// Whether a value is a field of the header of Ethernet or of a VLAN.
fn is_link(e: &Expr) -> bool {
    matches!(&bottom(e).node, Node::Payload(Payload { base: proto::LINK, tunnel: None, .. }))
}

/// The bits that stay of the bytes that a value was read from, and those that are flipped then.
fn kept(e: &Expr, raw: &Payload) -> Option<(u128, u128)> {
    let whole = types::most(raw.bits);
    let (mut keep, mut flip) = (whole, 0);
    let mut steps = Vec::new();
    let mut e = e;
    while let Node::Binary(op, a, b) = &e.node {
        steps.push((*op, b.number()?));
        e = a;
    }
    for (op, n) in steps.into_iter().rev() {
        (keep, flip) = match op {
            Op::And => (keep & n, flip & n),
            Op::Or => (keep & !n, flip & !n | n),
            Op::Xor => (keep, flip ^ n),
            _ => return None,
        };
    }
    let same = matches!(&e.node, Node::Payload(p) if (p.base, p.at, p.bits) == (raw.base, raw.at, raw.bits));
    (same && (keep != whole || flip != 0)).then_some((keep, flip))
}

/// The constants that change a value one after the other, and what is under them.
fn steps_of(e: &Expr) -> (&Expr, Vec<(Op, u128)>) {
    if let Node::Binary(op @ (Op::And | Op::Or | Op::Xor), a, b) = &e.node {
        if let Some(n) = b.number() {
            let (base, mut steps) = steps_of(a);
            steps.push((*op, n));
            return (base, steps);
        }
    }
    (e, Vec::new())
}

/// Where the ones of a mask begin, counted from its left end, and how many there are in a row.
fn run(mask: u128, bits: u32) -> Option<(u32, u32)> {
    if bits > 128 || mask == 0 || mask > types::most(bits) {
        return None;
    }
    let ones = mask.count_ones();
    let first = mask.leading_zeros() - (128 - bits);
    (mask >> mask.trailing_zeros() == types::most(ones)).then_some((first, ones))
}

/// How far a field is from the right end of the bytes that hold it.
fn shift_of(e: &Expr) -> u32 {
    let (at, bits) = match &e.node {
        Node::Payload(p) => (p.at, p.bits),
        Node::Exthdr(x) if !x.present => (x.at, x.bits),
        _ => return 0,
    };
    place(at, bits).1 * 8 - at % 8 - bits
}

/// Whether the types of ICMP that are left have this field.
fn allowed(layers: &Layers, header: &Header, field: usize) -> bool {
    let types = icmp_types(header, field);
    types.is_empty() || are_all(&layers.icmp, types)
}

/// The option of a number.
fn option(group: u32, kind: u8) -> Option<&'static Extra> {
    proto::EXTRAS.iter().find(|e| e.group == group && e.kind == kind)
}

fn exthdr(x: &kx::Exthdr) -> Exthdr {
    let raw = Exthdr {
        extra: option(x.op, x.kind),
        group: x.op,
        kind: x.kind,
        field: None,
        at: x.offset * 8,
        bits: x.len * 8,
        present: x.present,
    };
    if x.present { raw } else { with_field(raw) }
}
/// The field that some bits of an option are.
fn with_field(x: Exthdr) -> Exthdr {
    for extra in proto::EXTRAS.iter().filter(|e| e.group == x.group && e.kind == x.kind) {
        if let Some(field) = extra.fields.iter().position(|f| (f.at, f.bits) == (x.at, x.bits)) {
            return Exthdr { extra: Some(extra), field: Some(field), ..x };
        }
    }
    x
}

fn gives_two(addr: Option<&Expr>) -> bool {
    addr.is_some_and(|a| matches!(a.node, Node::Map(..)) && a.ty.0.len() > 1)
}

fn gives_ranges(addr: Option<&Expr>) -> bool {
    let wide = |e: &Elem| e.data.as_ref().is_some_and(crate::make::is_wide);
    gives_two(addr)
        || addr.is_some_and(|a| matches!(&a.node, Node::Map(_, to) if matches!(&to.node, Node::Set(all) if all.iter().any(wide))))
}

/// The statement that counts or limits.
fn uncount(step: &Kx) -> Option<Act> {
    Some(match step {
        Kx::Counter { packets, bytes } => Act::Counter { packets: *packets, bytes: *bytes },
        Kx::Limit(l) => Act::Limit(*l),
        Kx::Quota(q) => Act::Quota(*q),
        Kx::Connlimit { count, over } => Act::Count { count: *count, over: *over },
        Kx::Last(at) => Act::Last(*at),
        Kx::Notrack => Act::Notrack,
        Kx::Synproxy { mss, wscale, flags } => Act::Synproxy { mss: *mss, wscale: *wscale, flags: *flags },
        _ => return None,
    })
}
pub fn uncounts(steps: &[Kx]) -> Vec<Stmt> {
    let stmt = |act| Stmt { act, at: Span::default() };
    steps.iter().map(|s| stmt(uncount(s).unwrap_or_else(|| Act::Foreign(kx::describe(s).trim_end().into())))).collect()
}

/// A verdict, with the rules of a chain that has no name.
pub fn verdict_expr(table: &Table, verdict: &Verdict, form: Form) -> Expr {
    let chain = match &verdict.1 {
        Goal::Name(name) => {
            let nameless = table.chains.iter().find(|c| c.name == *name && c.flags & 4 != 0);
            Some(Box::new(match nameless {
                Some(chain) => {
                    let rules = chain.raw.iter().map(|r| rule(table, r, form)).collect();
                    Expr::new(Node::Block(rules), Span::default())
                }
                None => Expr::new(Node::Symbol(name.clone()), Span::default()),
            }))
        }
        _ => None,
    };
    Expr::typed(Node::Verdict(verdict.0, chain), Ty::one(&types::VERDICT, 0))
}

/// The bytes of a register as a value of a type.
pub fn constant(bytes: &[u8], part: Part, order: Order) -> Expr {
    let ty = Ty(vec![part]);
    if part.ty.is_text() {
        return Expr::typed(Node::Text(crate::wire::text(bytes), false), ty);
    }
    let len = part.len().max(1).min(bytes.len());
    number(value_of(&bytes[..len], order), &ty)
}

/// Two ends as one value, as an address with a length, or as a range.
fn span(low: u128, high: u128, ty: &Ty) -> Expr {
    if low == high {
        return number(low, ty);
    }
    let size = (high - low.min(high)).wrapping_add(1);
    let is_address = matches!(ty.first().ty.id, 7 | 8);
    if is_address && high > low && (size.is_power_of_two() || size == 0) && low & size.wrapping_sub(1) == 0 {
        let host = if size == 0 { 128 } else { size.trailing_zeros() };
        let length = ty.first().bits - host;
        return Expr::typed(Node::Prefix(Box::new(number(low, ty)), length), ty.clone());
    }
    Expr::typed(Node::Range(Box::new(number(low, ty)), Box::new(number(high, ty))), ty.clone())
}

/// Two texts that begin the same way, as the letters that they share.
fn texts(low: &[u8], high: &[u8], ty: &Ty) -> Expr {
    if low == high || high.last() != Some(&0xff) {
        return Expr::typed(Node::Text(crate::wire::text(low), false), ty.clone());
    }
    Expr::typed(Node::Text(crate::wire::text(low), true), ty.clone())
}

/// The elements of a set as a listing has them, in order. A key without a name of its own has the
/// type of what is looked up, whose bits are so far from the right end.
pub fn elements(table: &Table, set: &Set, of: Option<&Ty>, shift: u32, form: Form) -> Vec<Elem> {
    let ty = of.unwrap_or(&set.key).clone();
    let is_interval = set.flags & INTERVAL != 0;
    let is_concat = set.key.0.len() > 1;
    let mut out = Vec::new();
    let mut add = |key: Expr, item: &Item| {
        let user = Reader8(&item.user);
        let data = match (&item.data, &item.object) {
            (_, Some(name)) => Some(Expr::new(Node::Text(name.clone(), false), Span::default())),
            (Some(data), _) => Some(data_expr(table, set, data, form)),
            _ => None,
        };
        out.push(Elem {
            key,
            data,
            timeout: item.timeout,
            expires: item.expires,
            comment: user.find(0).map(crate::wire::text),
            counters: uncounts(&item.exprs),
        });
    };
    let part = ty.first();
    let is_text = part.ty.is_text();
    let mut any = None;
    if is_interval && !is_concat {
        let mut items: Vec<&Item> = set.items.iter().collect();
        items.sort_by(|a, b| a.key.cmp(&b.key).then((b.flags & END).cmp(&(a.flags & END))));
        let mut open: Option<&Item> = None;
        let mut close = |start: &Item, end: Option<&[u8]>| {
            let width = start.key.len() as u32 * 8;
            let low = value_of(&start.key, Order::Big);
            let high = end.map_or(types::most(width), |e| value_of(e, Order::Big).wrapping_sub(1));
            // A range up to the end has every bit of the bytes, and the type may have fewer.
            let high = if is_text { high } else { high.min(types::most(part.bits.max(1)) << shift | types::most(shift)).max(low) };
            let key = if is_text {
                let len = start.key.len();
                texts(&start.key, &types::bytes(high, len, Order::Big), &ty)
            } else {
                span(low >> shift, high >> shift, &ty)
            };
            add(key, start);
        };
        for item in items {
            if item.flags & CATCH_ALL != 0 {
                any = Some(item);
                continue;
            }
            if let Some(start) = open.take() {
                close(start, Some(&item.key));
            }
            if item.flags & END == 0 {
                open = Some(item);
            }
        }
        if let Some(start) = open {
            close(start, None);
        }
        if let Some(item) = any {
            add(Expr::typed(Node::Any, ty.clone()), item);
        }
        return out;
    }
    let mut items: Vec<&Item> = set.items.iter().collect();
    if is_concat && !is_interval {
        items.sort_by(|a, b| a.key.iter().rev().cmp(b.key.iter().rev()));
    }
    for item in items {
        if item.flags & CATCH_ALL != 0 {
            any = Some(item);
            continue;
        }
        let key = if is_concat {
            parts(&item.key, item.end.as_deref(), &ty, is_interval)
        } else if is_text {
            constant(&item.key, part, order_of(part))
        } else {
            // Some bits of a field stand at the right end of all of its bytes.
            number(value_of(&item.key, order_of(part)) >> shift, &ty)
        };
        add(key, item);
    }
    if !is_concat {
        out.sort_by(|a, b| compare(&a.key, &b.key));
    }
    if let Some(item) = any {
        let mut last = Vec::new();
        std::mem::swap(&mut last, &mut out);
        let mut only = Set { items: vec![item.clone()], flags: set.flags & !INTERVAL, ..set.clone() };
        only.items[0].flags = 0;
        only.items[0].key = vec![0; set.key.len()];
        let found = elements(table, &only, of, shift, form).pop();
        out = last;
        out.extend(found.map(|e| Elem { key: Expr::typed(Node::Any, ty.clone()), ..e }));
    }
    out
}

fn data_expr(table: &Table, set: &Set, data: &Data, form: Form) -> Expr {
    match data {
        Data::Verdict(verdict) => verdict_expr(table, verdict, form),
        Data::Value(bytes) => {
            let ty = set.data.clone().unwrap_or_default();
            if set.data_ranges {
                let half = bytes.len() / 2;
                return parts(&bytes[..half], Some(&bytes[half..]), &ty, false);
            }
            if ty.0.len() > 1 { parts(bytes, None, &ty, false) } else { constant(bytes, ty.first(), order_of(ty.first())) }
        }
    }
}

/// A key of several parts, each of which may be a range.
fn parts(low: &[u8], high: Option<&[u8]>, ty: &Ty, big: bool) -> Expr {
    let mut at = 0;
    let mut out = Vec::new();
    for part in &ty.0 {
        let one = Ty(vec![*part]);
        let cut = |b: &[u8]| b.get(at..at + part.len()).unwrap_or(&[]).to_vec();
        let order = if big { Order::Big } else { order_of(*part) };
        let a = cut(low);
        let b = high.map_or_else(|| a.clone(), cut);
        out.push(if part.ty.is_text() {
            texts(&a, &b, &one)
        } else {
            span(value_of(&a, order), value_of(&b, order), &one)
        });
        at += part.room();
    }
    if out.len() == 1 {
        return out.remove(0);
    }
    Expr::typed(Node::Concat(out), ty.clone())
}

/// The order of a listing: by the numbers, a part at a time.
fn compare(a: &Expr, b: &Expr) -> std::cmp::Ordering {
    fn first(e: &Expr) -> u128 {
        match &e.node {
            // Of several bits the lowest counts.
            Node::Number(n) if e.part().ty.is_mask() && *n != 0 => n & n.wrapping_neg(),
            Node::Number(n) => *n,
            Node::Prefix(a, _) | Node::Range(a, _) => first(a),
            // The last letter counts most, as in a number of this machine.
            Node::Text(text, _) => value_of(text.as_bytes().get(..16).unwrap_or(text.as_bytes()), Order::Host),
            _ => 0,
        }
    }
    match (&a.node, &b.node) {
        (Node::Concat(a), Node::Concat(b)) => {
            let pairs = a.iter().zip(b).map(|(a, b)| compare(a, b));
            pairs.fold(std::cmp::Ordering::Equal, std::cmp::Ordering::then)
        }
        _ => first(a).cmp(&first(b)),
    }
}

/// The expression that a set remembers for its keys or its values.
pub fn recall(bytes: &[u8]) -> Option<Expr> {
    let all = Reader8(bytes);
    let inside = Reader8(all.find(1)?);
    let node = match all.u32(0)? {
        1 | 4 => return None,
        7 => {
            let tunnel = inside.u32(5).and_then(Header::numbered);
            let (desc, index) = (inside.u32(0)?, inside.u32(1)?);
            Node::Payload(match desc {
                0 => Payload {
                    header: None,
                    base: inside.u32(2)?.checked_sub(1)?,
                    at: inside.u32(3)?,
                    bits: inside.u32(4)?,
                    tunnel,
                },
                _ => {
                    let header = Header::numbered(desc)?;
                    let field = (index as usize).checked_sub(1)?;
                    let f = header.fields.get(field)?;
                    Payload { header: Some((header, field)), base: header.base, at: f.at, bits: f.bits, tunnel }
                }
            })
        }
        8 => {
            let index = inside.u32(1)?;
            let (group, kind) = (inside.u32(2).unwrap_or(proto::IPV6), inside.u32(4).unwrap_or(0) as u8);
            let desc = inside.u32(0);
            let of = |e: &&Extra| e.group == group && desc.map_or(e.kind == kind, |d| e.id == d);
            let found = proto::EXTRAS.iter().filter(of).find_map(|e| {
                let field = index.checked_sub(e.first)? as usize;
                (field < e.fields.len()).then_some((e, field))
            });
            let (extra, field) = found?;
            let f = &extra.fields[field];
            Node::Exthdr(Exthdr { extra: Some(extra), group, kind: extra.kind, field: Some(field), at: f.at, bits: f.bits, present: false })
        }
        9 => Node::Meta(proto::META.iter().find(|k| Some(k.number) == inside.u32(0))?),
        10 => Node::Socket(proto::SOCKET.iter().find(|k| Some(k.number) == inside.u32(0))?, 0),
        11 => Node::Osf { ttl: 0, version: false },
        12 => {
            let dir = inside.u32(1).filter(|d| *d != u32::MAX).map(|d| d as u8);
            Node::Ct(proto::CT.iter().find(|k| Some(k.number) == inside.u32(0))?, dir)
        }
        13 => {
            let parts = inside.map(|(_, part)| {
                let node = Reader8(part);
                match (node.u32(0), node.find(1)) {
                    (Some(4), Some(_)) => None,
                    _ => recall(part),
                }
            });
            Node::Concat(parts.collect::<Option<Vec<_>>>()?)
        }
        23 => Node::Numgen { random: inside.u32(0)? != 0, modulus: inside.u32(1)?, offset: inside.u32(2)? },
        24 if inside.u32(0)? == 1 => Node::Symhash { modulus: inside.u32(2)?, offset: inside.u32(1)? },
        24 => Node::Jhash {
            of: Box::new(Expr::typed(Node::Any, Ty::default())),
            modulus: inside.u32(2)?,
            seed: inside.u32(3).filter(|_| inside.u32(4) == Some(1)),
            offset: inside.u32(1)?,
        },
        25 => Node::Rt(proto::RT.iter().find(|k| Some(k.number) == inside.u32(0))?),
        26 => Node::Fib { result: inside.u32(0)?, flags: inside.u32(1)?, check: false },
        27 => Node::Ipsec { key: inside.u32(0)?, spnum: inside.u32(1)?, out: inside.u32(2)? != 0 },
        _ => return None,
    };
    let ty = match node {
        Node::Payload(Payload { header: None, bits, .. }) => Ty::one(&types::HEXADECIMAL, bits),
        _ => plain_type(&node),
    };
    Some(Expr::typed(node, ty))
}

