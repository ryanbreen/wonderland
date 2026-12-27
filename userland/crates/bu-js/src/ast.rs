//! The tree that the parser makes.
use crate::value::StrId;

pub type Name = StrId;
/// The number of a scope in `scope::Scopes`, which the scope pass fills in.
pub type ScopeNo = u32;

pub struct Expr {
    pub pos: u32,
    pub kind: Ex,
}
pub type Bx = Box<Expr>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    UShr,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    StrictEq,
    StrictNe,
    In,
    InstanceOf,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogOp {
    And,
    Or,
    Coalesce,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnOp {
    Neg,
    Plus,
    Not,
    BitNot,
    TypeOf,
    Void,
    Delete,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AssignOp {
    Plain,
    Bin(BinOp),
    Log(LogOp),
}

pub enum Ex {
    Null,
    Bool(bool),
    Num(f64),
    Str(StrId),
    Big(StrId),
    RegExp(StrId, StrId),
    /// One more text than expressions.
    Template(Vec<StrId>, Vec<Expr>),
    Tagged(Bx, Vec<(Option<StrId>, StrId)>, Vec<Expr>),
    Name(Name),
    This,
    NewTarget,
    ImportMeta,
    Import(Bx, Option<Bx>),
    Array(Vec<Elem>),
    Object(Vec<Prop>),
    Function(Box<Func>),
    Class(Box<Class>),
    Unary(UnOp, Bx),
    /// Whether it comes first, and whether it adds.
    Update(bool, bool, Bx),
    Binary(BinOp, Bx, Bx),
    Logical(LogOp, Bx, Bx),
    Assign(AssignOp, Box<Pat>, Bx),
    Cond(Bx, Bx, Bx),
    /// The function, its arguments, and whether `?.` comes before them.
    Call(Bx, Vec<Elem>, bool),
    New(Bx, Vec<Elem>),
    Member(Bx, Name, bool),
    Index(Bx, Bx, bool),
    Private(Bx, Name, bool),
    PrivateIn(Name, Bx),
    SuperMember(Name),
    SuperIndex(Bx),
    SuperCall(Vec<Elem>),
    /// A chain with `?.` in it, which ends early as a whole.
    Chain(Bx),
    Comma(Vec<Expr>),
    Yield(Option<Bx>, bool),
    Await(Bx),
    Paren(Bx),
}
pub enum Elem {
    Hole,
    One(Expr),
    Spread(Expr),
}
pub enum PropKey {
    Name(StrId),
    Index(u32),
    Computed(Expr),
    Private(Name),
}
pub enum Prop {
    Value(PropKey, Expr),
    /// `{a}`, and `{a = 1}`, which only a pattern can have.
    Short(Name, u32),
    ShortDefault(Name, u32, Expr),
    Method(PropKey, Box<Func>),
    Getter(PropKey, Box<Func>),
    Setter(PropKey, Box<Func>),
    Spread(Expr),
    /// `__proto__: value`
    Proto(Expr),
}

pub enum Pat {
    Name(Name, u32),
    /// A member that an assignment writes to.
    Expr(Expr),
    Array(Vec<Option<PatElem>>, Option<Box<Pat>>, u32),
    Object(Vec<(PropKey, PatElem)>, Option<Box<Pat>>, u32),
}
pub struct PatElem {
    pub pat: Pat,
    pub default: Option<Expr>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FuncKind {
    Normal,
    Arrow,
    Method,
    Getter,
    Setter,
    /// A constructor of a class.
    Base,
    Derived,
    /// The fields of a class, or one static element.
    Fields,
}
pub struct Func {
    pub name: Option<Name>,
    pub kind: FuncKind,
    pub is_async: bool,
    pub generator: bool,
    pub strict: bool,
    pub params: Vec<PatElem>,
    pub rest: Option<Pat>,
    pub body: Vec<Stmt>,
    /// An arrow function whose body is an expression, which is the one statement here.
    pub concise: bool,
    pub start: u32,
    pub end: u32,
    /// Whether it calls `eval` by its name.
    pub evals: bool,
    /// Names that `var` declares anywhere in the body.
    pub vars: Vec<(Name, u32)>,
    /// Whether a function expression, whose name only it can see.
    pub expression: bool,
    pub scope: ScopeNo,
    /// The scope of the body, when the parameters have expressions.
    pub body_scope: ScopeNo,
}
impl Func {
    pub fn simple(&self) -> bool {
        let name = |p: &PatElem| p.default.is_none() && matches!(p.pat, Pat::Name(..));
        self.rest.is_none() && self.params.iter().all(name)
    }
    pub fn is_arrow(&self) -> bool {
        self.kind == FuncKind::Arrow
    }
}

pub struct Class {
    pub name: Option<Name>,
    pub parent: Option<Expr>,
    pub constructor: Option<Box<Func>>,
    pub members: Vec<Member>,
    /// What each new object gets: private methods first, then the fields.
    pub fields: Option<Box<Func>>,
    /// The static fields and blocks, in their order.
    pub statics: Option<Box<Func>>,
    /// Names that the class scope holds: private ones, and those of hidden variables.
    pub hidden: Vec<Name>,
    pub start: u32,
    pub end: u32,
    pub scope: ScopeNo,
}
pub enum MemberKind {
    Method(Box<Func>),
    Getter(Box<Func>),
    Setter(Box<Func>),
    /// The computed name of a field, which this hidden variable keeps.
    FieldKey(Name),
}
pub struct Member {
    pub key: PropKey,
    pub is_static: bool,
    pub kind: MemberKind,
    /// The hidden variable for a private method of the objects.
    pub hidden: Option<Name>,
    pub pos: u32,
}

pub struct Stmt {
    pub pos: u32,
    pub kind: St,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeclKind {
    Var,
    Let,
    Const,
}
pub struct Block {
    pub body: Vec<Stmt>,
    pub scope: ScopeNo,
}
pub enum ForHead {
    /// A declaration, or a pattern that is assigned to.
    Decl(DeclKind, Pat, Option<Expr>),
    Pat(Pat),
}
pub enum St {
    Empty,
    Expr(Expr),
    Decl(DeclKind, Vec<(Pat, Option<Expr>, u32)>),
    /// The scope pass says whether a sloppy block gives it to the function too.
    Function(Box<Func>, bool),
    Class(Box<Class>),
    Return(Option<Expr>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    /// `for (init; test; step) body`, with the scope of its variables.
    For(
        Option<Box<Stmt>>,
        Option<Expr>,
        Option<Expr>,
        Box<Stmt>,
        ScopeNo,
    ),
    /// The scopes are for the expression, and for each turn.
    ForIn(Box<ForHead>, Expr, Box<Stmt>, [ScopeNo; 2]),
    /// The last says whether it awaits.
    ForOf(Box<ForHead>, Expr, Box<Stmt>, [ScopeNo; 2], bool),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    Block(Block),
    Break(Option<Name>),
    Continue(Option<Name>),
    Throw(Expr),
    Try(Block, Option<Box<Catch>>, Option<Block>),
    Switch(Expr, Vec<(Option<Expr>, Vec<Stmt>)>, ScopeNo),
    Labeled(Name, Box<Stmt>),
    With(Expr, Box<Stmt>, ScopeNo),
    Debugger,
    Import(Box<Import>),
    /// An import in a line of a prompt: the expression that waits for the module, and the names.
    ImportNow(Expr, Vec<(Option<StrId>, Name, u32)>),
    /// Names of this module and those under which others see them.
    ExportNames(Vec<(Name, StrId)>),
    ExportFrom(Box<ExportFrom>),
    /// A declaration that is exported, too.
    /// The flag is whether it is the default.
    ExportDecl(Box<Stmt>, bool),
    ExportDefault(Expr),
    /// A field of a class: its name and its value.
    Field(PropKey, Option<Expr>),
    /// A private method: its name, the hidden variable that has it, and whether it is a
    /// getter (1) or a setter (2).
    PrivateMethod(Name, Name, u8),
    StaticBlock(Box<Func>),
}
pub struct Catch {
    pub param: Option<Pat>,
    pub scope: ScopeNo,
    pub body: Block,
}
pub struct Import {
    pub request: Request,
    /// The name there, or None for the whole namespace, and the name here.
    pub names: Vec<(Option<StrId>, Name, u32)>,
}
pub struct ExportFrom {
    pub request: Request,
    /// The names there and the names that others see. None there is the namespace.
    pub names: Vec<(Option<StrId>, StrId)>,
    /// `export * from`
    pub star: bool,
}
#[derive(Clone, PartialEq)]
pub struct Request {
    pub specifier: StrId,
    pub attributes: Vec<(StrId, StrId)>,
}

/// An expression without the parentheses around it.
pub fn bare(e: &Expr) -> &Expr {
    let mut e = e;
    while let Ex::Paren(inner) = &e.kind {
        e = inner;
    }
    e
}

/// A whole script, module, or text for eval.
pub struct Program {
    pub body: Vec<Stmt>,
    pub strict: bool,
    pub vars: Vec<(Name, u32)>,
    pub scope: ScopeNo,
    /// A module that awaits outside its functions.
    pub is_async: bool,
}
