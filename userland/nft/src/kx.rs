//! The expressions of a rule as the kernel has them: small steps that load a register, compare
//! it, or act on the packet. They go to the kernel as attributes, come back the same way, and
//! `--debug=netlink` shows them as text.
use crate::wire::{text, Reader, Writer};
use std::fmt::Write as _;

pub const ACCEPT: i32 = 1;
pub const DROP: i32 = 0;
pub const CONTINUE: i32 = -1;
pub const JUMP: i32 = -3;
pub const GOTO: i32 = -4;
pub const RETURN: i32 = -5;

/// The chain that a verdict goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Goal {
    None,
    Name(String),
    /// A chain without a name, which was made in the same batch.
    Id(u32),
}

/// A verdict, and the chain that it jumps to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict(pub i32, pub Goal);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    Value(Vec<u8>),
    Verdict(Verdict),
}

/// Whether a step fills a register from the packet, or sets the packet from a register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    To(u32),
    From(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bits {
    Mask(Vec<u8>, Vec<u8>),
    Left(u32),
    Right(u32),
    /// AND, OR, or XOR with a second register.
    With(u32, u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limit {
    pub rate: u64,
    pub unit: u64,
    pub burst: u32,
    pub bytes: bool,
    pub over: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Quota {
    pub bytes: u64,
    pub used: u64,
    pub over: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Log {
    pub prefix: Option<String>,
    pub group: Option<u16>,
    pub snaplen: Option<u32>,
    pub threshold: Option<u16>,
    pub level: Option<u32>,
    pub flags: u32,
}

/// The registers and flags of an address translation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Nat {
    pub source: bool,
    pub family: u32,
    pub addr: (Option<u32>, Option<u32>),
    pub port: (Option<u32>, Option<u32>),
    pub flags: u32,
}

/// A change of a set from the packet path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dynset {
    pub set: String,
    pub set_id: u32,
    /// 0 adds, 1 updates, and 2 deletes.
    pub op: u32,
    pub key: u32,
    pub data: Option<u32>,
    pub timeout: Option<u64>,
    pub exprs: Vec<Kx>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exthdr {
    pub way: Way,
    pub kind: u8,
    pub offset: u32,
    pub len: u32,
    pub present: bool,
    /// 0 is an extension header of IPv6, 1 a TCP option, 2 an option of IPv4, 3 a chunk of SCTP,
    /// and 4 an option of DCCP.
    pub op: u32,
}

/// One step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kx {
    Immediate(u32, Data),
    Cmp { reg: u32, op: u32, value: Vec<u8> },
    Range { reg: u32, not: bool, from: Vec<u8>, to: Vec<u8> },
    Lookup { set: String, set_id: u32, reg: u32, dreg: Option<u32>, not: bool },
    Meta(Way, u32),
    Ct { way: Way, key: u32, dir: Option<u8> },
    Payload { reg: u32, base: u32, offset: u32, len: u32 },
    PayloadSet { reg: u32, base: u32, offset: u32, len: u32, sum: u32, sum_at: u32, flags: u32 },
    Bitwise { sreg: u32, dreg: u32, len: u32, bits: Bits },
    Byteorder { sreg: u32, dreg: u32, to_net: bool, len: u32, size: u32 },
    Counter { packets: u64, bytes: u64 },
    Limit(Limit),
    Quota(Quota),
    Log(Log),
    Reject { kind: u32, code: u8 },
    Nat(Nat),
    Masq { port: (Option<u32>, Option<u32>), flags: u32 },
    Redir { port: (Option<u32>, Option<u32>), flags: u32 },
    Tproxy { family: u32, addr: Option<u32>, port: Option<u32> },
    Dup { addr: Option<u32>, dev: Option<u32> },
    Fwd { dev: u32, addr: Option<u32>, family: u32 },
    Queue { from: u16, total: u16, flags: u16 },
    QueueReg { reg: u32, flags: u16 },
    Notrack,
    Connlimit { count: u32, over: bool },
    Last(Option<u64>),
    Object { kind: u32, name: String },
    ObjectMap { set: String, set_id: u32, reg: u32 },
    Dynset(Dynset),
    Exthdr(Exthdr),
    ExthdrReset(u8),
    Hash { sreg: u32, dreg: u32, len: u32, modulus: u32, seed: Option<u32>, offset: u32 },
    Symhash { dreg: u32, modulus: u32, offset: u32 },
    Numgen { dreg: u32, modulus: u32, random: bool, offset: u32 },
    Fib { dreg: u32, result: u32, flags: u32 },
    Rt { dreg: u32, key: u32 },
    Socket { dreg: u32, key: u32, level: u32 },
    Osf { dreg: u32, ttl: u8, version: bool },
    Ipsec { dreg: u32, key: u32, out: bool, spnum: u32 },
    Flow(String),
    Synproxy { mss: u16, wscale: u8, flags: u32 },
    Inner { kind: u32, head: u32, flags: u32, inside: Box<Kx> },
    /// An extension of iptables, whose settings belong to it: the kernel's name for it, its own
    /// name, its revision, and the bytes.
    Extension(&'static str, String, u32, Vec<u8>),
    /// A step that this program does not know.
    Unknown(String),
}

const NAMES: &[&str] = &["", "ntoh", "hton"];

pub fn data(w: &mut Writer, kind: u16, value: &Data) {
    w.nest(kind, |w| match value {
        Data::Value(bytes) => w.bytes(1, bytes),
        Data::Verdict(Verdict(code, chain)) => w.nest(2, |w| {
            w.u32(1, *code as u32);
            match chain {
                Goal::None => {}
                Goal::Name(name) => w.text(2, name),
                Goal::Id(id) => w.u32(3, *id),
            }
        }),
    });
}

pub fn read_data(r: Reader) -> Option<Data> {
    if let Some(value) = r.find(1) {
        return Some(Data::Value(value.to_vec()));
    }
    let verdict = r.nest(2)?;
    let goal = verdict.text(2).map_or(Goal::None, Goal::Name);
    Some(Data::Verdict(Verdict(verdict.u32(1)? as i32, goal)))
}

fn value(w: &mut Writer, kind: u16, bytes: &[u8]) {
    w.nest(kind, |w| w.bytes(1, bytes));
}

/// How many bytes a step reads or changes: never more than all registers hold.
fn length(r: Reader, kind: u16) -> Option<u32> {
    r.u32(kind).filter(|n| (1..=64).contains(n))
}
/// Where in the packet a step begins, which has at most 64 KiB.
fn offset(r: Reader, kind: u16) -> Option<u32> {
    r.u32(kind).filter(|n| *n < 1 << 16)
}
fn read_value(r: Reader, kind: u16) -> Option<Vec<u8>> {
    Some(r.nest(kind)?.find(1)?.to_vec())
}

/// Write numbered attributes that hold registers or numbers, where there is one.
fn some(w: &mut Writer, list: &[(u16, Option<u32>)]) {
    for (kind, number) in list {
        if let Some(number) = number {
            w.u32(*kind, *number);
        }
    }
}

impl Kx {
    pub fn name(&self) -> &str {
        match self {
            Self::Immediate(..) => "immediate",
            Self::Cmp { .. } => "cmp",
            Self::Range { .. } => "range",
            Self::Lookup { .. } => "lookup",
            Self::Meta(..) => "meta",
            Self::Ct { .. } => "ct",
            Self::Payload { .. } | Self::PayloadSet { .. } => "payload",
            Self::Bitwise { .. } => "bitwise",
            Self::Byteorder { .. } => "byteorder",
            Self::Counter { .. } => "counter",
            Self::Limit(_) => "limit",
            Self::Quota(_) => "quota",
            Self::Log(_) => "log",
            Self::Reject { .. } => "reject",
            Self::Nat(_) => "nat",
            Self::Masq { .. } => "masq",
            Self::Redir { .. } => "redir",
            Self::Tproxy { .. } => "tproxy",
            Self::Dup { .. } => "dup",
            Self::Fwd { .. } => "fwd",
            Self::Queue { .. } | Self::QueueReg { .. } => "queue",
            Self::Notrack => "notrack",
            Self::Connlimit { .. } => "connlimit",
            Self::Last(_) => "last",
            Self::Object { .. } | Self::ObjectMap { .. } => "objref",
            Self::Dynset(_) => "dynset",
            Self::Exthdr(_) | Self::ExthdrReset(_) => "exthdr",
            Self::Hash { .. } | Self::Symhash { .. } => "hash",
            Self::Numgen { .. } => "numgen",
            Self::Fib { .. } => "fib",
            Self::Rt { .. } => "rt",
            Self::Socket { .. } => "socket",
            Self::Osf { .. } => "osf",
            Self::Ipsec { .. } => "xfrm",
            Self::Flow(_) => "flow_offload",
            Self::Synproxy { .. } => "synproxy",
            Self::Inner { .. } => "inner",
            Self::Extension(name, ..) => name,
            Self::Unknown(name) => name,
        }
    }

    /// Write the step as `kind`, which holds its name and its attributes.
    pub fn write(&self, w: &mut Writer, kind: u16) {
        w.nest(kind, |w| {
            w.text(1, self.name());
            w.nest(2, |w| self.attributes(w));
        });
    }

    pub fn attributes(&self, w: &mut Writer) {
        match self {
            Self::Immediate(reg, value) => {
                w.u32(1, *reg);
                data(w, 2, value);
            }
            Self::Cmp { reg, op, value: v } => {
                w.u32(1, *reg);
                w.u32(2, *op);
                value(w, 3, v);
            }
            Self::Range { reg, not, from, to } => {
                w.u32(1, *reg);
                w.u32(2, u32::from(*not));
                value(w, 3, from);
                value(w, 4, to);
            }
            Self::Lookup { set, set_id, reg, dreg, not } => {
                w.u32(2, *reg);
                some(w, &[(3, *dreg)]);
                w.text(1, set);
                w.u32(4, *set_id);
                if *not {
                    w.u32(5, 1);
                }
            }
            Self::Meta(way, key) => {
                w.u32(2, *key);
                match way {
                    Way::To(reg) => w.u32(1, *reg),
                    Way::From(reg) => w.u32(3, *reg),
                }
            }
            Self::Ct { way, key, dir } => {
                w.u32(2, *key);
                match way {
                    Way::To(reg) => w.u32(1, *reg),
                    Way::From(reg) => w.u32(4, *reg),
                }
                if let Some(dir) = dir {
                    w.u8(3, *dir);
                }
            }
            Self::Payload { reg, base, offset, len } => {
                some(w, &[(1, Some(*reg)), (2, Some(*base)), (3, Some(*offset)), (4, Some(*len))]);
            }
            Self::PayloadSet { reg, base, offset, len, sum, sum_at, flags } => {
                some(w, &[(5, Some(*reg)), (2, Some(*base)), (3, Some(*offset)), (4, Some(*len))]);
                some(w, &[(6, Some(*sum)), (7, Some(*sum_at))]);
                if *flags != 0 {
                    w.u32(8, *flags);
                }
            }
            Self::Bitwise { sreg, dreg, len, bits } => {
                some(w, &[(1, Some(*sreg)), (2, Some(*dreg)), (3, Some(*len))]);
                match bits {
                    Bits::Mask(mask, xor) => {
                        w.u32(6, 0);
                        value(w, 4, mask);
                        value(w, 5, xor);
                    }
                    Bits::Left(n) => {
                        w.u32(6, 1);
                        value(w, 7, &n.to_ne_bytes());
                    }
                    Bits::Right(n) => {
                        w.u32(6, 2);
                        value(w, 7, &n.to_ne_bytes());
                    }
                    Bits::With(op, reg) => {
                        w.u32(8, *reg);
                        w.u32(6, *op);
                    }
                }
            }
            Self::Byteorder { sreg, dreg, to_net, len, size } => {
                some(w, &[(1, Some(*sreg)), (2, Some(*dreg)), (3, Some(u32::from(*to_net)))]);
                some(w, &[(4, Some(*len)), (5, Some(*size))]);
            }
            Self::Counter { packets, bytes } => {
                if *bytes != 0 {
                    w.u64(1, *bytes);
                }
                if *packets != 0 {
                    w.u64(2, *packets);
                }
            }
            Self::Limit(l) => limit(w, l),
            Self::Quota(q) => quota(w, q),
            Self::Log(l) => {
                if let Some(prefix) = &l.prefix {
                    w.text(2, prefix);
                }
                if let Some(group) = l.group {
                    w.u16(1, group);
                }
                some(w, &[(3, l.snaplen)]);
                if let Some(threshold) = l.threshold {
                    w.u16(4, threshold);
                }
                some(w, &[(5, l.level)]);
                if l.flags != 0 {
                    w.u32(6, l.flags);
                }
            }
            Self::Reject { kind, code } => {
                w.u32(1, *kind);
                w.u8(2, *code);
            }
            Self::Nat(n) => {
                w.u32(1, u32::from(!n.source));
                w.u32(2, n.family);
                some(w, &[(3, n.addr.0), (4, n.addr.1), (5, n.port.0), (6, n.port.1)]);
                if n.flags != 0 {
                    w.u32(7, n.flags);
                }
            }
            Self::Masq { port, flags } => {
                if *flags != 0 {
                    w.u32(1, *flags);
                }
                some(w, &[(2, port.0), (3, port.1)]);
            }
            Self::Redir { port, flags } => {
                some(w, &[(1, port.0), (2, port.1)]);
                if *flags != 0 {
                    w.u32(3, *flags);
                }
            }
            Self::Tproxy { family, addr, port } => {
                some(w, &[(1, Some(*family)), (2, *addr), (3, *port)]);
            }
            Self::Dup { addr, dev } => some(w, &[(1, *addr), (2, *dev)]),
            Self::Fwd { dev, addr, family } => {
                some(w, &[(1, Some(*dev)), (2, *addr), (3, addr.map(|_| *family))]);
            }
            Self::Queue { from, total, flags } => {
                w.u16(1, *from);
                w.u16(2, *total);
                if *flags != 0 {
                    w.u16(3, *flags);
                }
            }
            Self::QueueReg { reg, flags } => {
                if *flags != 0 {
                    w.u16(3, *flags);
                }
                w.u32(4, *reg);
            }
            Self::Notrack => {}
            Self::Connlimit { count, over } => {
                w.u32(1, *count);
                w.u32(2, u32::from(*over));
            }
            Self::Last(at) => {
                if let Some(at) = at {
                    w.u64(2, *at);
                    w.u32(1, 1);
                }
            }
            Self::Object { kind, name } => {
                w.u32(1, *kind);
                w.text(2, name);
            }
            Self::ObjectMap { set, set_id, reg } => {
                w.u32(3, *reg);
                w.text(4, set);
                w.u32(5, *set_id);
            }
            Self::Dynset(d) => {
                w.u32(4, d.key);
                some(w, &[(5, d.data)]);
                w.u32(3, d.op);
                w.text(1, &d.set);
                w.u32(2, d.set_id);
                if let Some(timeout) = d.timeout {
                    w.u64(6, timeout);
                }
                match &d.exprs[..] {
                    [] => {}
                    [one] => one.write(w, 7),
                    many => {
                        w.nest(10, |w| many.iter().for_each(|e| e.write(w, 1)));
                        w.u32(9, 2);
                    }
                }
            }
            Self::Exthdr(e) => {
                match e.way {
                    Way::To(reg) => w.u32(1, reg),
                    Way::From(reg) => w.u32(7, reg),
                }
                w.u8(2, e.kind);
                some(w, &[(3, Some(e.offset)), (4, Some(e.len)), (6, Some(e.op))]);
                if e.present {
                    w.u32(5, 1);
                }
            }
            Self::ExthdrReset(kind) => {
                w.u8(2, *kind);
                w.u32(6, 1);
            }
            Self::Hash { sreg, dreg, len, modulus, seed, offset } => {
                some(w, &[(1, Some(*sreg)), (2, Some(*dreg)), (3, Some(*len)), (4, Some(*modulus))]);
                some(w, &[(5, *seed), (6, (*offset != 0).then_some(*offset)), (7, Some(0))]);
            }
            Self::Symhash { dreg, modulus, offset } => {
                some(w, &[(2, Some(*dreg)), (4, Some(*modulus))]);
                some(w, &[(6, (*offset != 0).then_some(*offset)), (7, Some(1))]);
            }
            Self::Numgen { dreg, modulus, random, offset } => {
                some(w, &[(1, Some(*dreg)), (2, Some(*modulus)), (3, Some(u32::from(*random)))]);
                w.u32(4, *offset);
            }
            Self::Fib { dreg, result, flags } => {
                some(w, &[(3, Some(*flags)), (2, Some(*result)), (1, Some(*dreg))]);
            }
            Self::Rt { dreg, key } => some(w, &[(2, Some(*key)), (1, Some(*dreg))]),
            Self::Socket { dreg, key, level } => {
                some(w, &[(1, Some(*key)), (2, Some(*dreg))]);
                if *key == 3 {
                    w.u32(3, *level);
                }
            }
            Self::Osf { dreg, ttl, version } => {
                w.u32(1, *dreg);
                w.u8(2, *ttl);
                if *version {
                    w.u32(3, 1);
                }
            }
            Self::Ipsec { dreg, key, out, spnum } => {
                some(w, &[(1, Some(*dreg)), (2, Some(*key))]);
                w.u8(3, u8::from(*out));
                w.u32(4, *spnum);
            }
            Self::Flow(name) => w.text(1, name),
            Self::Synproxy { mss, wscale, flags } => synproxy(w, *mss, *wscale, *flags),
            Self::Inner { kind, head, flags, inside } => {
                some(w, &[(1, Some(0)), (2, Some(*kind)), (3, Some(*flags)), (4, Some(*head))]);
                inside.write(w, 5);
            }
            Self::Extension(_, name, revision, info) => {
                w.text(1, name);
                w.u32(2, *revision);
                w.bytes(3, info);
            }
            Self::Unknown(_) => {}
        }
    }

    /// The step in an attribute that holds its name and its attributes.
    pub fn read(body: Reader) -> Self {
        Self::read_step(body, false)
    }
    /// The same for a step inside another one, which holds none itself.
    fn read_step(body: Reader, is_inside: bool) -> Self {
        let name = body.text(1).unwrap_or_default();
        let inside = body.nest(2).unwrap_or(Reader(&[]));
        let found = if is_inside && matches!(&name[..], "dynset" | "inner") { None } else { Self::parse(&name, inside) };
        found.unwrap_or(Self::Unknown(name))
    }

    fn parse(name: &str, r: Reader) -> Option<Self> {
        let way = |to: u16, from: u16| r.u32(to).map(Way::To).or_else(|| r.u32(from).map(Way::From));
        Some(match name {
            "immediate" => Self::Immediate(r.u32(1)?, read_data(r.nest(2)?)?),
            "cmp" => Self::Cmp { reg: r.u32(1)?, op: r.u32(2)?, value: read_value(r, 3)? },
            "range" => Self::Range {
                reg: r.u32(1)?,
                not: r.u32(2)? != 0,
                from: read_value(r, 3)?,
                to: read_value(r, 4)?,
            },
            "lookup" => Self::Lookup {
                set: r.text(1)?,
                set_id: 0,
                reg: r.u32(2)?,
                dreg: r.u32(3),
                not: r.u32(5).unwrap_or(0) & 1 != 0,
            },
            "meta" => Self::Meta(way(1, 3)?, r.u32(2)?),
            "ct" => Self::Ct { way: way(1, 4)?, key: r.u32(2)?, dir: r.u8(3) },
            "payload" => {
                let (base, offset, len) = (r.u32(2)?, offset(r, 3)?, length(r, 4)?);
                match way(1, 5)? {
                    Way::To(reg) => Self::Payload { reg, base, offset, len },
                    Way::From(reg) => Self::PayloadSet {
                        reg,
                        base,
                        offset,
                        len,
                        sum: r.u32(6).unwrap_or(0),
                        sum_at: r.u32(7).unwrap_or(0),
                        flags: r.u32(8).unwrap_or(0),
                    },
                }
            }
            "bitwise" => {
                let shift = || Some(u32::from_ne_bytes(read_value(r, 7)?.try_into().ok()?));
                let bits = match r.u32(6).unwrap_or(0) {
                    0 => Bits::Mask(read_value(r, 4)?, read_value(r, 5)?),
                    1 => Bits::Left(shift()?),
                    2 => Bits::Right(shift()?),
                    op => Bits::With(op, r.u32(8)?),
                };
                Self::Bitwise { sreg: r.u32(1)?, dreg: r.u32(2)?, len: length(r, 3)?, bits }
            }
            "byteorder" => Self::Byteorder {
                sreg: r.u32(1)?,
                dreg: r.u32(2)?,
                to_net: r.u32(3)? != 0,
                len: length(r, 4)?,
                size: r.u32(5)?,
            },
            "counter" => Self::Counter { bytes: r.u64(1).unwrap_or(0), packets: r.u64(2).unwrap_or(0) },
            "limit" => Self::Limit(read_limit(r)?),
            "quota" => Self::Quota(read_quota(r)?),
            "log" => Self::Log(Log {
                prefix: r.text(2),
                group: r.u16(1),
                snaplen: r.u32(3),
                threshold: r.u16(4),
                level: r.u32(5),
                flags: r.u32(6).unwrap_or(0),
            }),
            "reject" => Self::Reject { kind: r.u32(1)?, code: r.u8(2).unwrap_or(0) },
            "nat" => Self::Nat(Nat {
                source: r.u32(1)? == 0,
                family: r.u32(2)?,
                addr: (r.u32(3), r.u32(4)),
                port: (r.u32(5), r.u32(6)),
                flags: r.u32(7).unwrap_or(0),
            }),
            "masq" => Self::Masq { port: (r.u32(2), r.u32(3)), flags: r.u32(1).unwrap_or(0) },
            "redir" => Self::Redir { port: (r.u32(1), r.u32(2)), flags: r.u32(3).unwrap_or(0) },
            "tproxy" => Self::Tproxy { family: r.u32(1)?, addr: r.u32(2), port: r.u32(3) },
            "dup" => Self::Dup { addr: r.u32(1), dev: r.u32(2) },
            "fwd" => {
                Self::Fwd { dev: r.u32(1)?, addr: r.u32(2), family: r.u32(3).unwrap_or(0) }
            }
            "queue" => match r.u32(4) {
                Some(reg) => Self::QueueReg { reg, flags: r.u16(3).unwrap_or(0) },
                None => Self::Queue {
                    from: r.u16(1)?,
                    total: r.u16(2).unwrap_or(1),
                    flags: r.u16(3).unwrap_or(0),
                },
            },
            "notrack" => Self::Notrack,
            "connlimit" => Self::Connlimit { count: r.u32(1)?, over: r.u32(2).unwrap_or(0) & 1 != 0 },
            "last" => Self::Last((r.u32(1).unwrap_or(0) != 0).then(|| r.u64(2)).flatten()),
            "objref" => match r.u32(3) {
                Some(reg) => Self::ObjectMap { set: r.text(4)?, set_id: 0, reg },
                None => Self::Object { kind: r.u32(1)?, name: r.text(2)? },
            },
            "dynset" => {
                let mut exprs: Vec<Self> = r.nest(7).map(Self::read).into_iter().collect();
                if let Some(list) = r.nest(10) {
                    exprs.extend(list.map(|(_, e)| Self::read_step(Reader(e), true)));
                }
                Self::Dynset(Dynset {
                    set: r.text(1)?,
                    set_id: 0,
                    op: r.u32(3)?,
                    key: r.u32(4)?,
                    data: r.u32(5),
                    timeout: r.u64(6).filter(|t| *t != 0),
                    exprs,
                })
            }
            "exthdr" => {
                let (kind, op) = (r.u8(2)?, r.u32(6).unwrap_or(0));
                match way(1, 7) {
                    None => Self::ExthdrReset(kind),
                    Some(way) => {
                        let (offset, len) = (offset(r, 3)?, length(r, 4)?);
                        let present = r.u32(5).unwrap_or(0) & 1 != 0;
                        Self::Exthdr(Exthdr { way, kind, offset, len, present, op })
                    }
                }
            }
            "hash" if r.u32(7) == Some(1) => {
                Self::Symhash { dreg: r.u32(2)?, modulus: r.u32(4)?, offset: r.u32(6).unwrap_or(0) }
            }
            "hash" => Self::Hash {
                sreg: r.u32(1)?,
                dreg: r.u32(2)?,
                len: length(r, 3)?,
                modulus: r.u32(4)?,
                seed: r.u32(5),
                offset: r.u32(6).unwrap_or(0),
            },
            "numgen" => Self::Numgen {
                dreg: r.u32(1)?,
                modulus: r.u32(2)?,
                random: r.u32(3)? != 0,
                offset: r.u32(4).unwrap_or(0),
            },
            "fib" => Self::Fib { dreg: r.u32(1)?, result: r.u32(2)?, flags: r.u32(3)? },
            "rt" => Self::Rt { dreg: r.u32(1)?, key: r.u32(2)? },
            "socket" => {
                Self::Socket { key: r.u32(1)?, dreg: r.u32(2)?, level: r.u32(3).unwrap_or(0) }
            }
            "osf" => Self::Osf {
                dreg: r.u32(1)?,
                ttl: r.u8(2).unwrap_or(0),
                version: r.u32(3).unwrap_or(0) & 1 != 0,
            },
            "xfrm" => Self::Ipsec {
                dreg: r.u32(1)?,
                key: r.u32(2)?,
                out: r.u8(3)? != 0,
                spnum: r.u32(4).unwrap_or(0),
            },
            "flow_offload" => Self::Flow(r.text(1)?),
            "synproxy" => {
                let (mss, wscale, flags) = read_synproxy(r);
                Self::Synproxy { mss, wscale, flags }
            }
            "inner" => Self::Inner {
                kind: r.u32(2)?,
                flags: r.u32(3)?,
                head: r.u32(4)?,
                inside: Box::new(Self::read_step(r.nest(5)?, true)),
            },
            "match" | "target" => Self::Extension(
                if name == "match" { "match" } else { "target" },
                r.text(1)?,
                r.u32(2)?,
                r.find(3)?.to_vec(),
            ),
            _ => return None,
        })
    }
}

pub fn limit(w: &mut Writer, l: &Limit) {
    w.u64(1, l.rate);
    w.u64(2, l.unit);
    w.u32(3, l.burst);
    w.u32(4, u32::from(l.bytes));
    w.u32(5, u32::from(l.over));
}

pub fn read_limit(r: Reader) -> Option<Limit> {
    Some(Limit {
        rate: r.u64(1)?,
        unit: r.u64(2)?,
        burst: r.u32(3).unwrap_or(0),
        bytes: r.u32(4).unwrap_or(0) == 1,
        over: r.u32(5).unwrap_or(0) & 1 != 0,
    })
}

pub fn quota(w: &mut Writer, q: &Quota) {
    w.u64(1, q.bytes);
    w.u64(4, q.used);
    w.u32(2, u32::from(q.over));
}

pub fn read_quota(r: Reader) -> Option<Quota> {
    let over = r.u32(2).unwrap_or(0) & 1 != 0;
    Some(Quota { bytes: r.u64(1)?, used: r.u64(4).unwrap_or(0), over })
}

pub fn synproxy(w: &mut Writer, mss: u16, wscale: u8, flags: u32) {
    w.u16(1, mss);
    w.u8(2, wscale);
    w.u32(3, flags);
}

pub fn read_synproxy(r: Reader) -> (u16, u8, u32) {
    let mss = r.u16(1).unwrap_or(0);
    (mss, r.u8(2).unwrap_or(0), r.u32(3).unwrap_or(0))
}

/// The words of 4 bytes that a register holds, as numbers of this machine.
fn words(bytes: &[u8]) -> String {
    let mut out = String::new();
    for word in bytes.chunks(4) {
        let mut four = [0; 4];
        four[..word.len()].copy_from_slice(word);
        let _ = write!(out, "0x{:08x} ", u32::from_ne_bytes(four));
    }
    out
}

pub fn verdict_word(code: i32) -> &'static str {
    match code {
        ACCEPT => "accept",
        DROP => "drop",
        CONTINUE => "continue",
        JUMP => "jump",
        GOTO => "goto",
        RETURN => "return",
        -2 => "break",
        2 => "stolen",
        3 => "queue",
        4 => "repeat",
        5 => "stop",
        _ => "unknown",
    }
}

pub const META: &[&str] = &[
    "len", "protocol", "priority", "mark", "iif", "oif", "iifname", "oifname", "iiftype",
    "oiftype", "skuid", "skgid", "nftrace", "rtclassid", "secmark", "nfproto", "l4proto",
    "bri_iifname", "bri_oifname", "pkttype", "cpu", "iifgroup", "oifgroup", "cgroup", "prandom",
    "secpath", "iifkind", "oifkind", "bri_iifpvid", "bri_iifvproto", "time", "day", "hour",
    "sdif", "sdifname", "broute",
];
pub const CT: &[&str] = &[
    "state", "direction", "status", "mark", "secmark", "expiration", "helper", "l3protocol",
    "src", "dst", "protocol", "proto_src", "proto_dst", "label", "packets", "bytes", "avgpkt",
    "zone", "event", "src_ip", "dst_ip", "src_ip6", "dst_ip6", "id",
];
const BASES: &[&str] = &["link", "network", "transport", "inner", "tunnel"];

pub fn at<'a>(list: &[&'a str], index: u32) -> &'a str {
    list.get(index as usize).copied().unwrap_or("unknown")
}

pub fn unit_word(unit: u64) -> &'static str {
    match unit {
        1 => "second",
        60 => "minute",
        3600 => "hour",
        86400 => "day",
        604800 => "week",
        _ => "error",
    }
}

fn family_word(family: u32) -> &'static str {
    match family {
        1 => "inet",
        2 => "ip",
        3 => "arp",
        5 => "netdev",
        7 => "bridge",
        10 => "ip6",
        _ => "unknown",
    }
}

/// The step as `--debug=netlink` shows it, between brackets.
pub fn describe(e: &Kx) -> String {
    let mut s = String::new();
    let _ = show(e, &mut s);
    s
}

fn show(e: &Kx, s: &mut String) -> std::fmt::Result {
    match e {
        Kx::Immediate(reg, Data::Value(v)) => write!(s, "immediate reg {reg} {}", words(v)),
        Kx::Immediate(reg, Data::Verdict(Verdict(code, chain))) => {
            write!(s, "immediate reg {reg} {} ", verdict_word(*code))?;
            match chain {
                Goal::Name(name) => write!(s, "-> {name} "),
                _ => Ok(()),
            }
        }
        Kx::Cmp { reg, op, value } => {
            let op = at(&["eq", "neq", "lt", "lte", "gt", "gte"], *op);
            write!(s, "cmp {op} reg {reg} {}", words(value))
        }
        Kx::Range { reg, not, from, to } => {
            let op = if *not { "neq" } else { "eq" };
            write!(s, "range {op} reg {reg} {}{}", words(from), words(to))
        }
        Kx::Lookup { set, reg, dreg, not, .. } => {
            write!(s, "lookup reg {reg} set {set} ")?;
            if let Some(dreg) = dreg {
                write!(s, "dreg {dreg} ")?;
            }
            write!(s, "{}", if *not { "0x1 " } else { "" })
        }
        Kx::Meta(Way::To(reg), key) => write!(s, "meta load {} => reg {reg} ", at(META, *key)),
        Kx::Meta(Way::From(reg), key) => write!(s, "meta set {} with reg {reg} ", at(META, *key)),
        Kx::Ct { way, key, dir } => {
            match way {
                Way::To(reg) => write!(s, "ct load {} => reg {reg} ", at(CT, *key))?,
                Way::From(reg) => write!(s, "ct set {} with reg {reg} ", at(CT, *key))?,
            }
            match dir {
                Some(0) => write!(s, ", dir original "),
                Some(_) => write!(s, ", dir reply "),
                None => Ok(()),
            }
        }
        Kx::Payload { reg, base, offset, len } => {
            write!(s, "payload load {len}b @ {} header + {offset} => reg {reg} ", at(BASES, *base))
        }
        Kx::PayloadSet { reg, base, offset, len, sum, sum_at, flags } => write!(
            s,
            "payload write reg {reg} => {len}b @ {} header + {offset} csum_type {sum} csum_off {sum_at} csum_flags 0x{flags:x} ",
            at(BASES, *base)
        ),
        Kx::Bitwise { sreg, dreg, bits, .. } => {
            write!(s, "bitwise reg {dreg} = ( reg {sreg} ")?;
            match bits {
                Bits::Mask(mask, xor) => write!(s, "& {}) ^ {}", words(mask), words(xor)),
                Bits::Left(n) => write!(s, "<< 0x{n:08x} ) "),
                Bits::Right(n) => write!(s, ">> 0x{n:08x} ) "),
                Bits::With(op, reg) => write!(s, "{} reg {reg} ) ", at(&["", "", "", "&", "|", "^"], *op)),
            }
        }
        Kx::Byteorder { sreg, dreg, to_net, len, size } => {
            let op = NAMES[1 + usize::from(*to_net)];
            write!(s, "byteorder reg {dreg} = {op}(reg {sreg}, {size}, {len}) ")
        }
        Kx::Counter { packets, bytes } => write!(s, "counter pkts {packets} bytes {bytes} "),
        Kx::Limit(l) => {
            let kind = if l.bytes { "bytes" } else { "packets" };
            write!(s, "limit rate {}/{} burst {} type {kind} flags 0x{:x} ", l.rate, unit_word(l.unit), l.burst, u32::from(l.over))
        }
        Kx::Quota(q) => {
            write!(s, "quota bytes {} consumed {} flags {} ", q.bytes, q.used, u32::from(q.over))
        }
        Kx::Log(l) => {
            write!(s, "log ")?;
            if let Some(prefix) = &l.prefix {
                write!(s, "prefix {prefix} ")?;
            }
            if let Some(group) = l.group {
                let (snaplen, threshold) = (l.snaplen.unwrap_or(0), l.threshold.unwrap_or(0));
                return write!(s, "group {group} snaplen {snaplen} qthreshold {threshold} ");
            }
            if let Some(level) = l.level {
                write!(s, "level {level} ")?;
            }
            for (flag, word) in [(1, "tcpseq"), (2, "tcpopt"), (4, "ipopt"), (8, "uid"), (0x20, "macdecode")] {
                if l.flags & flag != 0 {
                    write!(s, "{word} ")?;
                }
            }
            Ok(())
        }
        Kx::Reject { kind, code } => write!(s, "reject type {kind} code {code} "),
        Kx::Nat(n) => {
            write!(s, "nat {} {} ", if n.source { "snat" } else { "dnat" }, family_word(n.family))?;
            regs(s, &[("addr_min", n.addr.0), ("addr_max", n.addr.1), ("proto_min", n.port.0), ("proto_max", n.port.1)])?;
            flags(s, n.flags)
        }
        Kx::Masq { port, flags: f } => {
            write!(s, "masq ")?;
            regs(s, &[("proto_min", port.0), ("proto_max", port.1)])?;
            flags(s, *f)
        }
        Kx::Redir { port, flags: f } => {
            write!(s, "redir ")?;
            regs(s, &[("proto_min", port.0), ("proto_max", port.1)])?;
            flags(s, *f)
        }
        Kx::Tproxy { family, addr, port } => {
            write!(s, "tproxy ")?;
            if matches!(family, 2 | 10) {
                write!(s, "{} ", family_word(*family))?;
            }
            regs(s, &[("addr", *addr), ("port", *port)])
        }
        Kx::Dup { addr, dev } => {
            write!(s, "dup ")?;
            if let Some(addr) = addr {
                write!(s, "sreg_addr {addr} ")?;
            }
            dev.map_or(Ok(()), |d| write!(s, "sreg_dev {d} "))
        }
        Kx::Fwd { dev, addr, family } => {
            write!(s, "fwd sreg_dev {dev} ")?;
            addr.map_or(Ok(()), |a| write!(s, "sreg_addr {a} nfproto {family} "))
        }
        Kx::Queue { from, total, flags: f } => {
            write!(s, "queue num {from}")?;
            if *total > 1 {
                write!(s, "-{}", u32::from(*from) + u32::from(*total) - 1)?;
            }
            write!(s, " ")?;
            queue_flags(s, *f)
        }
        Kx::QueueReg { reg, flags: f } => {
            write!(s, "queue sreg_qnum {reg} ")?;
            queue_flags(s, *f)
        }
        Kx::Notrack => write!(s, "notrack "),
        Kx::Connlimit { count, over } => {
            write!(s, "connlimit count {count} flags {} ", u32::from(*over))
        }
        Kx::Last(None) => write!(s, "last never "),
        Kx::Last(Some(at)) => write!(s, "last {at} "),
        Kx::Object { kind, name } => write!(s, "objref type {kind} name {name} "),
        Kx::ObjectMap { set, reg, .. } => write!(s, "objref sreg {reg} set {set} "),
        Kx::Dynset(d) => {
            let op = at(&["add", "update", "delete"], d.op);
            write!(s, "dynset {op} reg_key {} set {} ", d.key, d.set)?;
            if let Some(data) = d.data {
                write!(s, "sreg_data {data} ")?;
            }
            if let Some(timeout) = d.timeout {
                write!(s, "timeout {timeout}ms ")?;
            }
            for e in &d.exprs {
                write!(s, "expr [ ")?;
                show(e, s)?;
                write!(s, "] ")?;
            }
            Ok(())
        }
        Kx::Exthdr(e) => {
            let kind = at(&["ipv6 ", "tcpopt ", "ipv4 ", "", ""], e.op);
            let (at, offset, len) = (e.kind, e.offset, e.len);
            match e.way {
                Way::To(reg) => {
                    let present = if e.present { " present" } else { "" };
                    write!(s, "exthdr load {kind}{len}b @ {at} + {offset}{present} => reg {reg} ")
                }
                Way::From(reg) => {
                    write!(s, "exthdr write {kind}reg {reg} => {len}b @ {at} + {offset} ")
                }
            }
        }
        Kx::ExthdrReset(kind) => write!(s, "exthdr reset tcpopt {kind} "),
        Kx::Hash { sreg, dreg, len, modulus, seed, offset } => {
            write!(s, "hash reg {dreg} = jhash(reg {sreg}, {len}, 0x{:x}) % mod {modulus} ", seed.unwrap_or(0))?;
            plus(s, *offset)
        }
        Kx::Symhash { dreg, modulus, offset } => {
            write!(s, "hash reg {dreg} = symhash() % mod {modulus} ")?;
            plus(s, *offset)
        }
        Kx::Numgen { dreg, modulus, random, offset } => {
            let how = if *random { "random" } else { "inc" };
            write!(s, "numgen reg {dreg} = {how} mod {modulus} ")?;
            plus(s, *offset)
        }
        Kx::Fib { dreg, result, flags } => {
            write!(s, "fib {} ", fib_flags(*flags))?;
            write!(s, "{}", at(&["", "oif", "oifname", "type"], *result))?;
            write!(s, "{} => reg {dreg} ", if flags & 0x20 != 0 { " present" } else { "" })
        }
        Kx::Rt { dreg, key } => {
            let key = at(&["classid", "nexthop4", "nexthop6", "tcpmss", "ipsec"], *key);
            write!(s, "rt load {key} => reg {dreg} ")
        }
        Kx::Socket { dreg, key, .. } => {
            let key = at(&["transparent", "mark", "wildcard", "cgroupv2"], *key);
            write!(s, "socket load {key} => reg {dreg} ")
        }
        Kx::Osf { dreg, .. } => write!(s, "osf dreg {dreg} "),
        Kx::Ipsec { dreg, key, out, spnum } => {
            let key = at(&["unspec", "daddr4", "daddr6", "saddr4", "saddr6", "reqid", "spi"], *key);
            let way = if *out { "out" } else { "in" };
            write!(s, "xfrm load {way} {spnum} {key} => reg {dreg} ")
        }
        Kx::Flow(name) => write!(s, "flow add {name} "),
        Kx::Synproxy { mss, wscale, .. } => write!(s, "synproxy mss {mss} wscale {wscale} "),
        Kx::Inner { kind, head, flags, inside } => {
            write!(s, "inner type {kind} hdrsize {head} flags {flags:x} [ ")?;
            show(inside, s)?;
            write!(s, "] ")
        }
        Kx::Extension(what, name, revision, _) => write!(s, "{what} name {name} rev {revision} "),
        Kx::Unknown(name) => write!(s, "{name} "),
    }
}

/// What a route lookup asks by, as words with dots between them.
pub fn fib_flags(flags: u32) -> String {
    let words = [(1, "saddr"), (2, "daddr"), (4, "mark"), (8, "iif"), (16, "oif")];
    let words: Vec<_> = words.iter().filter(|w| flags & w.0 != 0).map(|w| w.1).collect();
    words.join(" . ")
}

fn regs(s: &mut String, list: &[(&str, Option<u32>)]) -> std::fmt::Result {
    for (word, reg) in list {
        if let Some(reg) = reg {
            write!(s, "{word} reg {reg} ")?;
        }
    }
    Ok(())
}

fn flags(s: &mut String, flags: u32) -> std::fmt::Result {
    if flags == 0 {
        return Ok(());
    }
    write!(s, "flags 0x{flags:x} ")
}

fn plus(s: &mut String, offset: u32) -> std::fmt::Result {
    if offset == 0 {
        return Ok(());
    }
    write!(s, "offset {offset} ")
}

fn queue_flags(s: &mut String, flags: u16) -> std::fmt::Result {
    write!(s, "{}", if flags & 1 != 0 { "bypass " } else { "" })?;
    write!(s, "{}", if flags & 2 != 0 { "fanout " } else { "" })
}

/// The steps of an attribute that lists them.
pub fn list(r: Reader) -> Vec<Kx> {
    r.map(|(_, e)| Kx::read(Reader(e))).collect()
}

/// An error of the kernel with its own words and the place that it means, from the attributes
/// that follow it.
pub fn error(flags: u16, body: &[u8]) -> (i32, Option<String>, Option<u32>) {
    let word = |b: &[u8]| Some(i32::from_ne_bytes(b.try_into().ok()?));
    let code = body.get(..4).and_then(word).unwrap_or(0);
    // The header of the message that failed follows, and all of it where it was not cut.
    let length = body.get(4..8).and_then(word).unwrap_or(0) as usize;
    let skip = if flags & CAPPED == 0 { 4 + length.max(16).next_multiple_of(4) } else { 20 };
    let rest = Reader(body.get(skip..).unwrap_or(&[]));
    let offset = rest.find(2).and_then(word).map(|v| v as u32);
    (code.wrapping_neg(), rest.find(1).map(text), offset)
}

/// The reply holds only the header of the message that it answers.
const CAPPED: u16 = 0x100;
