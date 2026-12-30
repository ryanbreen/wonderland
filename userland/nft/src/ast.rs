//! What the text of a ruleset means: expressions, statements, and the things of a table. The same
//! types hold what was read from a file and what was read from the kernel.
use crate::kx::{Limit, Log, Quota};
use crate::proto::{Extra, Header, Key};
use crate::types::{Ref, INVALID, VERDICT};

/// Where something stands in its source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub source: u16,
    pub line: u32,
    /// The first column and the last, counted from one.
    pub first: u32,
    pub last: u32,
}

impl Span {
    /// From the start of this to the end of `other`. Where that is on a later line, the place stays
    /// on the line of its start, and has the column of its end.
    pub fn to(self, other: Self) -> Self {
        if self.line == 0 {
            return other;
        }
        if other.source != self.source || other.line == 0 {
            return self;
        }
        if other.line != self.line {
            return Self { last: other.last, ..self };
        }
        Self { first: self.first.min(other.first), last: self.last.max(other.last), ..self }
    }
}

/// A mistake, the place where it is, and a second place that it is about.
#[derive(Clone, Debug)]
pub struct Trouble {
    pub at: Span,
    pub also: Option<Span>,
    pub what: String,
    /// What the same mistake leads to.
    pub then: Option<Box<Trouble>>,
}

impl Trouble {
    pub fn new(at: Span, what: impl Into<String>) -> Self {
        Self { at, also: None, what: what.into(), then: None }
    }
    pub fn with(at: Span, also: Span, what: impl Into<String>) -> Self {
        Self { at, also: Some(also), what: what.into(), then: None }
    }
    pub fn before(self, then: Trouble) -> Self {
        Self { then: Some(Box::new(then)), ..self }
    }
}

pub type Result<T> = std::result::Result<T, Trouble>;

/// One part of a type: what it is, and how many bits it has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub ty: Ref,
    pub bits: u32,
}

impl Part {
    pub fn of(ty: Ref) -> Self {
        Self { ty, bits: ty.bits }
    }
    /// The bytes of a register that hold it.
    pub fn len(self) -> usize {
        self.bits.div_ceil(8) as usize
    }
    /// The same, up to the next word of four bytes, as parts of a longer key have.
    pub fn room(self) -> usize {
        self.len().next_multiple_of(4)
    }
}

/// The type of an expression: one part, or several of a concatenation.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Ty(pub Vec<Part>);

impl Ty {
    pub fn one(ty: Ref, bits: u32) -> Self {
        Self(vec![Part { ty, bits }])
    }
    pub fn first(&self) -> Part {
        self.0.first().copied().unwrap_or(Part { ty: &INVALID, bits: 0 })
    }
    pub fn is_verdict(&self) -> bool {
        self.first().ty == &VERDICT
    }
    /// The bytes of a key of this type.
    pub fn len(&self) -> usize {
        match &self.0[..] {
            [one] => one.len(),
            many => many.iter().map(|p| p.room()).sum(),
        }
    }
    pub fn about(&self) -> String {
        match &self.0[..] {
            [one] => one.ty.about.into(),
            many => {
                let names: Vec<_> = many.iter().map(|p| p.ty.about).collect();
                format!("concatenation of ({})", names.join(", "))
            }
        }
    }
    /// The kernel's number for it: six bits for each part.
    pub fn id(&self) -> u32 {
        if self.is_verdict() {
            return 0xffff_ff00;
        }
        self.0.iter().fold(0, |id, p| id << 6 | p.ty.id)
    }
    pub fn names(&self) -> String {
        let names: Vec<_> = self.0.iter().map(|p| p.ty.name).collect();
        names.join(" . ")
    }
    /// Whether values of the one may stand where the other is wanted.
    pub fn matches(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.0.iter().zip(&other.0).all(|(a, b)| a.ty.id == b.ty.id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    And,
    Or,
    Xor,
    Left,
    Right,
}

impl Op {
    pub fn sign(self) -> &'static str {
        match self {
            Self::And => "&",
            Self::Or => "|",
            Self::Xor => "^",
            Self::Left => "<<",
            Self::Right => ">>",
        }
    }
}

/// How a match compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rel {
    /// Nothing was written: equal, in a set, or any of some bits.
    Implicit,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    /// `!`: none of some bits.
    Not,
}

impl Rel {
    pub fn sign(self) -> &'static str {
        match self {
            Self::Implicit => "",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Gt => ">",
            Self::Le => "<=",
            Self::Ge => ">=",
            Self::Not => "!",
        }
    }
}

/// A field of a header, or bits of the packet that no header names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Payload {
    pub header: Option<(&'static Header, usize)>,
    pub base: u32,
    /// In bits, as is the length.
    pub at: u32,
    pub bits: u32,
    /// The tunnel whose inside it is in.
    pub tunnel: Option<&'static Header>,
}

/// A field of an extension header, an option, or a chunk.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Exthdr {
    pub extra: Option<&'static Extra>,
    pub group: u32,
    pub kind: u8,
    /// Which field, where it has a name.
    pub field: Option<usize>,
    pub at: u32,
    pub bits: u32,
    /// Only whether it is there.
    pub present: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// A word or a number that has no type yet.
    Symbol(String),
    Number(u128),
    /// Text, and whether more may follow it.
    Text(String, bool),
    /// Any value, in a set.
    Any,
    Prefix(Box<Expr>, u32),
    Range(Box<Expr>, Box<Expr>),
    /// Values with commas between them.
    List(Vec<Expr>),
    Concat(Vec<Expr>),
    Set(Vec<Elem>),
    /// `@name`
    Named(String),
    /// A key, and the set or map that it is looked up in.
    Map(Box<Expr>, Box<Expr>),
    Binary(Op, Box<Expr>, Box<Expr>),
    Payload(Payload),
    Exthdr(Exthdr),
    Meta(&'static Key),
    Ct(&'static Key, Option<u8>),
    Fib { flags: u32, result: u32, check: bool },
    Rt(&'static Key),
    Socket(&'static Key, u32),
    Osf { ttl: u8, version: bool },
    Ipsec { out: bool, spnum: u32, key: u32 },
    Numgen { random: bool, modulus: u32, offset: u32 },
    Jhash { of: Box<Expr>, modulus: u32, seed: Option<u32>, offset: u32 },
    Symhash { modulus: u32, offset: u32 },
    /// A verdict and the chain that it goes to.
    Verdict(i32, Option<Box<Expr>>),
    /// A chain without a name, whose rules stand in the place of its name.
    Block(Vec<Rule>),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub node: Node,
    pub at: Span,
    pub ty: Ty,
}

impl PartialEq for Expr {
    fn eq(&self, other: &Self) -> bool {
        self.node == other.node
    }
}

impl Expr {
    pub fn new(node: Node, at: Span) -> Self {
        Self { node, at, ty: Ty::default() }
    }
    pub fn typed(node: Node, ty: Ty) -> Self {
        Self { node, at: Span::default(), ty }
    }
    pub fn part(&self) -> Part {
        self.ty.first()
    }
    /// Known before any packet comes.
    pub fn is_constant(&self) -> bool {
        match &self.node {
            Node::Symbol(_) | Node::Number(_) | Node::Text(..) | Node::Any | Node::Verdict(..) => true,
            Node::Prefix(..) | Node::Set(_) | Node::Named(_) | Node::Block(_) => true,
            Node::Range(a, b) => a.is_constant() && b.is_constant(),
            Node::Binary(_, a, b) => a.is_constant() && b.is_constant(),
            Node::List(l) | Node::Concat(l) => l.iter().all(Self::is_constant),
            _ => false,
        }
    }
    pub fn number(&self) -> Option<u128> {
        match self.node {
            Node::Number(n) => Some(n),
            _ => None,
        }
    }
}

/// An element of a set, with what stands beside it.
#[derive(Clone, Debug, PartialEq)]
pub struct Elem {
    pub key: Expr,
    pub data: Option<Expr>,
    pub timeout: Option<u64>,
    pub expires: Option<u64>,
    pub comment: Option<String>,
    pub counters: Vec<Stmt>,
}

impl Elem {
    pub fn new(key: Expr) -> Self {
        Self { key, data: None, timeout: None, expires: None, comment: None, counters: Vec::new() }
    }
}

/// The two ends of a range, or one value, or none.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Target {
    /// 2 or 10 where the statement names one.
    pub family: Option<u8>,
    pub addr: Option<Expr>,
    pub port: Option<Expr>,
    pub flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Translation {
    Snat,
    Dnat,
    Masquerade,
    Redirect,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    /// What was written: nothing, or a kind of answer with its code.
    Default,
    Reset,
    Icmp(&'static str, Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Match(Rel, Expr, Expr),
    /// `accept`, `jump x`, or a map that gives the verdict.
    Verdict(Expr),
    Counter { packets: u64, bytes: u64 },
    Limit(Limit),
    Quota(Quota),
    Count { count: u32, over: bool },
    Last(Option<u64>),
    /// A thing with a name: its kind, and the name or a map that gives it.
    Object(u32, Expr),
    Log(Log, Option<Expr>),
    Reject(Refusal),
    Nat(Translation, Target),
    Tproxy(Target),
    /// Copy to an address, a device, or both.
    Dup(Option<Expr>, Option<Expr>),
    Fwd { family: Option<u8>, addr: Option<Expr>, dev: Expr },
    Queue { to: Expr, flags: u16 },
    Notrack,
    Synproxy { mss: u16, wscale: u8, flags: u32 },
    /// Write a field of the packet, or what belongs to it.
    Set(Expr, Expr),
    /// Add to a set: 0, update it: 1, or delete from it: 2.
    Dynset { op: u32, set: Expr, key: Expr, data: Option<Expr>, timeout: Option<u64>, with: Vec<Stmt> },
    /// The older form that makes its own set.
    Meter { name: Expr, size: u32, key: Expr, timeout: Option<u64>, with: Vec<Stmt> },
    Flow(Expr),
    Reset(Expr),
    /// Steps that only an extension of iptables, or a newer program, can write out.
    Foreign(String),
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub act: Act,
    pub at: Span,
}

impl PartialEq for Stmt {
    fn eq(&self, other: &Self) -> bool {
        self.act == other.act
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    pub at: Span,
    pub stmts: Vec<Stmt>,
    pub comment: Option<String>,
    pub handle: Option<u64>,
}

/// A name, and where it was written.
#[derive(Clone, Debug, Default)]
pub struct Name {
    pub text: String,
    pub at: Span,
}

impl PartialEq for Name {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub family: u8,
    pub name: String,
    pub flags: u32,
    pub comment: Option<String>,
    pub handle: u64,
    pub owner: Option<u32>,
    pub chains: Vec<Chain>,
    pub sets: Vec<Set>,
    pub objects: Vec<Object>,
    pub flowtables: Vec<Flowtable>,
}

/// Where a chain or a flowtable sits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hook {
    pub kind: String,
    pub hook: String,
    pub number: u32,
    pub priority: i32,
    pub devices: Vec<String>,
    /// The place of `type` to the end, of the priority, and of the device.
    pub at: Span,
    pub priority_at: Span,
    pub device_at: Span,
    pub name_at: Span,
    pub kind_at: Span,
    /// The name of a priority that is not known until the family and the hook are.
    pub symbol: Option<(String, i32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chain {
    pub name: String,
    pub at: Span,
    pub hook: Option<Hook>,
    pub policy: Option<u32>,
    pub policy_at: Span,
    pub comment: Option<String>,
    pub flags: u32,
    pub handle: u64,
    pub rules: Vec<Rule>,
    /// The rules as the kernel has them.
    pub raw: Vec<Raw>,
}

/// A rule as the kernel has it: its steps, and what a program left with it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Raw {
    pub handle: u64,
    pub steps: Vec<crate::kx::Kx>,
    pub user: Vec<u8>,
}

pub const ANONYMOUS: u32 = 1;
pub const CONSTANT: u32 = 2;
pub const INTERVAL: u32 = 4;
pub const MAP: u32 = 8;
pub const TIMEOUT: u32 = 0x10;
pub const DYNAMIC: u32 = 0x20;
pub const OBJECTS: u32 = 0x40;
pub const CONCAT: u32 = 0x80;
/// Each element has several statements.
pub const EXPRESSIONS: u32 = 0x100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Set {
    pub name: String,
    pub at: Span,
    pub is_map: bool,
    pub flags: u32,
    pub key: Ty,
    /// The expression whose type the key has, from `typeof`.
    pub key_of: Option<Expr>,
    pub data: Option<Ty>,
    pub data_of: Option<Expr>,
    /// The values of the map are ranges.
    pub data_ranges: bool,
    /// The kind of thing that an object map names.
    pub object: u32,
    pub timeout: Option<u64>,
    pub gc: Option<u64>,
    pub size: Option<u32>,
    pub policy: Option<u32>,
    pub merge: bool,
    /// It came with a `meter` statement.
    pub is_meter: bool,
    pub comment: Option<String>,
    pub with: Vec<Stmt>,
    pub handle: u64,
    pub elems: Option<Vec<Elem>>,
    pub elems_at: Span,
    /// The elements as the kernel has them.
    pub items: Vec<crate::elems::Item>,
    /// The place of the declaration, for mistakes that are about all of it.
    pub body_at: Span,
    /// How far the bits of the key are from the right end of the bytes that hold them.
    pub shift: u32,
}

pub const COUNTER: u32 = 1;
pub const QUOTA: u32 = 2;
pub const HELPER: u32 = 3;
pub const LIMIT: u32 = 4;
pub const CT_TIMEOUT: u32 = 7;
pub const SECMARK: u32 = 8;
pub const EXPECTATION: u32 = 9;
pub const SYNPROXY: u32 = 10;

pub fn object_word(kind: u32) -> &'static str {
    match kind {
        COUNTER => "counter",
        QUOTA => "quota",
        HELPER => "ct helper",
        LIMIT => "limit",
        CT_TIMEOUT => "ct timeout",
        SECMARK => "secmark",
        EXPECTATION => "ct expectation",
        SYNPROXY => "synproxy",
        _ => "unknown",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Thing {
    Counter { packets: u64, bytes: u64 },
    Quota(Quota),
    Helper { kind: String, protocol: u8, family: u16 },
    Limit(Limit),
    Timeout { protocol: u8, family: u16, policy: Vec<(u16, u32)> },
    Secmark(String),
    Expectation { protocol: u8, family: u16, port: u16, timeout: u32, size: u8 },
    Synproxy { mss: u16, wscale: u8, flags: u32 },
    Unknown(u32),
}

impl Thing {
    pub fn kind(&self) -> u32 {
        match self {
            Self::Counter { .. } => COUNTER,
            Self::Quota(_) => QUOTA,
            Self::Helper { .. } => HELPER,
            Self::Limit(_) => LIMIT,
            Self::Timeout { .. } => CT_TIMEOUT,
            Self::Secmark(_) => SECMARK,
            Self::Expectation { .. } => EXPECTATION,
            Self::Synproxy { .. } => SYNPROXY,
            Self::Unknown(kind) => *kind,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub name: String,
    pub at: Span,
    pub thing: Thing,
    pub comment: Option<String>,
    pub handle: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flowtable {
    pub name: String,
    pub at: Span,
    pub hook: Option<Hook>,
    pub flags: u32,
    pub handle: u64,
}

/// What a command names, as far as it was given.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub family: Option<u8>,
    pub table: Name,
    pub name: Name,
    pub handle: Option<(u64, Span)>,
    /// `index N` counts rules from zero.
    pub index: Option<(u64, Span)>,
}

impl Path {
    pub fn family(&self) -> u8 {
        self.family.unwrap_or(2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Add,
    Create,
    Insert,
    Replace,
    Delete,
    Destroy,
    List,
    Flush,
    Reset,
    Get,
}

/// The kinds of things that commands list and reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Table,
    Chain,
    Rule,
    Set,
    Map,
    Meter,
    Object(u32),
    Flowtable,
    Ruleset,
    Hooks,
}

#[derive(Clone, Debug)]
pub enum Task {
    Table(Verb, Path, Table),
    Chain(Verb, Path, Box<Chain>),
    Rule(Verb, Path, Rule),
    Set(Verb, Path, Box<Set>),
    Elements(Verb, Path, Vec<Elem>),
    Object(Verb, Path, Object),
    Flowtable(Verb, Path, Flowtable),
    /// Every one of a kind, in one family or in all.
    All(Verb, What, Path),
    /// One of a kind.
    One(Verb, What, Path),
    Rename(Path, Name),
    Describe(Expr),
    DescribeType(String),
    Monitor { event: Option<String>, what: Option<String>, json: bool },
}

#[derive(Clone, Debug)]
pub struct Command {
    pub task: Task,
    pub at: Span,
}
