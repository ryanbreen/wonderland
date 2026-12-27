//! The code of a function: instructions for a machine with registers.
use crate::{
    ast::FuncKind,
    heap::Names,
    lexer::is_line_end,
    regexp::Program,
    string::JsStr,
    value::{Key, ShapeId, StrId, Value},
};
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

/// A register of the frame.
pub type R = u16;
/// An instruction that a jump goes to.
pub type To = u32;

/// An instruction. The first register is where the result goes, if there is one. `K` is the
/// number of a name, a constant, or a place that remembers a shape (`Ic`).
#[derive(Clone, Copy, Debug)]
pub enum Op {
    Const(R, u32),
    Int(R, i32),
    Undef(R),
    Null(R),
    Bool(R, bool),
    Empty(R),
    Move(R, R),

    // Environments. A variable is as many environments out as the second number says.
    PushEnv(u32),
    PushWith(R),
    PopEnv,
    /// A copy of the innermost environment takes its place, for the next turn of a loop.
    CopyEnv,
    SaveEnv(R),
    GetEnv(R, u16, u32),
    GetEnvLive(R, u16, u32),
    SetEnv(R, u16, u32),
    SetEnvLive(R, u16, u32),
    /// A name that a module imports.
    GetImport(R, u16, u32),
    /// Throw if the variable in the register has no value yet.
    Live(R, u32),
    ThrowConst(u32),

    // Names of the global object, and names that are looked up while the program runs.
    GetGlobal(R, u32),
    TypeofGlobal(R, u32),
    SetGlobal(R, u32),
    InitGlobal(R, u32),
    GetName(R, u32),
    TypeofName(R, u32),
    /// The function, and in the next register its `this`.
    CallName(R, u32),
    /// Where the variable is, for a later write.
    ResolveName(R, u32),
    GetResolved(R, R, u32),
    SetResolved(R, R, u32),
    DeleteName(R, u32),
    /// Give a `var` that an eval or a script declared a value: the function of a block.
    SetVar(R, u32),

    Add(R, R, R),
    Sub(R, R, R),
    Mul(R, R, R),
    Div(R, R, R),
    Mod(R, R, R),
    Exp(R, R, R),
    And(R, R, R),
    Or(R, R, R),
    Xor(R, R, R),
    Shl(R, R, R),
    Shr(R, R, R),
    UShr(R, R, R),
    Lt(R, R, R),
    Le(R, R, R),
    Gt(R, R, R),
    Ge(R, R, R),
    Eq(R, R, R),
    Ne(R, R, R),
    StrictEq(R, R, R),
    StrictNe(R, R, R),
    In(R, R, R),
    InstanceOf(R, R, R),
    PrivateIn(R, R, R),
    AddInt(R, R, i32),
    SubInt(R, R, i32),
    Neg(R, R),
    ToNumber(R, R),
    ToNumeric(R, R),
    Inc(R, R),
    Dec(R, R),
    Not(R, R),
    BitNot(R, R),
    TypeOf(R, R),
    ToStr(R, R),
    ToKey(R, R),
    /// Join strings that lie in registers side by side.
    Concat(R, R, u16),

    Jmp(To),
    JTrue(R, To),
    JFalse(R, To),
    JNullish(R, To),
    JNotNullish(R, To),
    JUndef(R, To),
    JNotUndef(R, To),
    JLt(R, R, To),
    JLe(R, R, To),
    JGt(R, R, To),
    JGe(R, R, To),
    JNotLt(R, R, To),
    JNotLe(R, R, To),
    JNotGt(R, R, To),
    JNotGe(R, R, To),
    JStrictEq(R, R, To),
    JStrictNe(R, R, To),
    /// The register has a small number that the compiler put there.
    JIs(R, u16, To),

    NewObject(R),
    NewArray(R, u32),
    Push(R, R),
    PushHole(R),
    PushAll(R, R),
    RegExp(R, u32),
    Template(R, u32),
    /// Object, value, and the place that remembers the shape.
    DefField(R, R, u32),
    /// Object, key, value.
    DefElem(R, R, R),
    /// Object, key, function; 0 for a method, 1 for a getter, and 2 for a setter, and 4 more
    /// when it can be enumerated.
    DefMember(R, R, R, u8),
    SetProtoOf(R, R),
    /// Copy the properties of the second to the first, without the names in the registers
    /// that follow the first, as many as the number.
    CopyProps(R, R, u16),

    GetProp(R, R, u32),
    /// Object, value.
    SetProp(R, R, u32),
    GetElem(R, R, R),
    /// Object, key, value.
    SetElem(R, R, R),
    DelProp(R, R, u32),
    DelElem(R, R, R),
    /// Result, `this`, and the function whose home the search begins above. The key is in the
    /// register after the function.
    /// Put what `super` looks in into the place of the running method.
    SuperBase(R),
    /// Put what `super()` calls into the place of the running constructor.
    SuperParent(R),
    /// Whether a value is the `eval` of the realm.
    IsEval(R, R),
    GetSuper(R, R, R),
    /// Value, `this`, function, with the key after it.
    SetSuper(R, R, R),
    GetPrivate(R, R, R),
    SetPrivate(R, R, R),
    /// Object, private name, value; the number is as in `DefMember`, or 3 for a field.
    DefPrivate(R, R, R, u8),
    NewPrivate(R, u32),

    /// The function is in the second register, `this` in the next, and the arguments follow.
    Call(R, R, u16),
    TailCall(R, u16),
    /// The arguments are in an array, in the register after `this`.
    CallAll(R, R),
    New(R, R, u16),
    NewAll(R, R),
    /// Result, function, count, and what the eval may do.
    CallEval(R, R, u16, u32),
    /// Result, the running constructor, `new.target`, and how many arguments follow it, or
    /// 0xFFFF for an array of them.
    SuperCall(R, R, u16),
    /// Everything that a constructor does that nobody wrote.
    SuperForward(R),
    /// Throw if `this` has a value already.
    Unbound(R),
    /// Give `this` its value from a direct eval.
    BindThis(R),
    /// Run what gives a new object its fields: the constructor, and the object.
    Fields(R, R),
    Import(R, R),
    ImportMeta(R),
    /// What a module exports by that name, which is an error without such an export.
    GetExport(R, R, u32),

    Closure(R, u32),
    /// The function, and the object that it is a method of.
    SetHome(R, R),
    /// The home of the running function is that of this one too.
    CopyHome(R),
    /// Function, key, and 1 or 2 for a getter or setter.
    SetFnName(R, R, u16),
    /// Constructor and, in the next register, the prototype; the parent, if any; the code.
    Class(R, R, u32),
    /// Constructor, and the function that makes its fields.
    SetFields(R, R),
    This(R),
    Callee(R),
    NewTarget(R),
    Arguments(R),
    MappedArguments(R),
    /// The arguments from this one on, as an array.
    Rest(R, u16),

    Return(R),
    /// The value, and `this`, of the constructor of a derived class.
    ReturnDerived(R, R),
    Throw(R),
    ThrowNew(ErrorKind, u32),
    /// Throw what cannot be taken apart: undefined and null.
    CheckObject(R),

    // Iterators have three registers: the object, its `next`, and whether it is done, or the
    // place in an array.
    GetIter(R, R),
    GetAsyncIter(R, R),
    /// The value, the iterator, and where to go when it is done.
    IterNext(R, R, To),
    /// The next value, or undefined when it is done.
    IterRead(R, R),
    IterRest(R, R),
    /// Call `next`. The result is a promise, perhaps.
    IterCall(R, R),
    /// Take the value from a result, or go on elsewhere if it is done.
    IterResult(R, To),
    IterClose(R),
    /// Close it because of an error, whose place this one's own errors do not take.
    IterCloseQuiet(R),
    /// Call `return`, whose result is a promise perhaps, or go on elsewhere if there is none.
    IterReturn(R, R, To),
    CheckResult(R),
    ForIn(R, R),
    ForInNext(R, R, To),

    /// Make the generator that the call gives, and stop.
    Start,
    AsyncStart,
    /// Give the value of the second register; what comes back is in the first, and how (0 for
    /// `next`, 1 for `throw`, and 2 for `return`) in the third.
    Yield(R, R, R),
    /// The same for a result that another iterator made.
    YieldRaw(R, R, R),
    /// Go on elsewhere after `next`, throw after `throw`, and go on here after `return`.
    Resume(R, R, To),
    Await(R, R),
    /// One step of `yield*`. Three registers of the iterator, what came in, and how. The
    /// result takes the place of what came in, and `how` says what it is: 0 for a result, 2
    /// for one of `return`, 3 for the value itself when there is no `return`, and 4 when the
    /// lack of a `throw` is an error.
    Delegate(R),
    /// Look at the result of that. The register after `how` says whether it was the last.
    DelegateResult(R),
    Debugger,
    /// A statement leaves this value alone, which the host may want to know.
    Dropped(R),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ErrorKind {
    Error,
    Eval,
    Range,
    Reference,
    Syntax,
    Type,
    Uri,
    Aggregate,
}

/// What a place in the code remembers of the last object that it saw.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    pub shape: ShapeId,
    /// The object that has the property: `u32::MAX` for the one that was asked, and the shape
    /// to go to when a write adds the property.
    pub holder: u32,
    pub slot: u32,
    pub epoch: u32,
}
impl Seen {
    pub const NOTHING: Seen = Seen {
        shape: ShapeId::NONE,
        holder: u32::MAX,
        slot: 0,
        epoch: 0,
    };
}
pub struct Ic {
    pub key: Key,
    pub seen: Cell<Seen>,
}
/// A regular expression that is written in the source.
pub struct Literal {
    pub source: StrId,
    pub flags: StrId,
    pub program: OnceCell<Rc<Program>>,
}
pub struct Template {
    pub texts: Vec<(Option<StrId>, StrId)>,
    /// Made when the code first gets there.
    pub object: Cell<Value>,
}
pub struct EnvInfo {
    pub count: u32,
    pub names: Option<Rc<Names>>,
}
pub struct Handler {
    pub from: u32,
    pub to: u32,
    pub target: u32,
    /// Where the thrown value goes. The environment to go back to is in the next register.
    pub reg: R,
}
/// What a direct eval may do where it is.
#[derive(Clone)]
pub struct EvalInfo {
    pub strict: bool,
    pub super_member: bool,
    pub super_call: bool,
    pub new_target: bool,
    pub no_arguments: bool,
    pub privates: Vec<StrId>,
}
/// What a script or an eval declares outside itself.
#[derive(Default)]
pub struct Declared {
    /// Global variables of `let`, `const`, and `class`, and whether they are constant.
    pub lexical: Vec<(StrId, bool)>,
    pub vars: Vec<StrId>,
    /// The number of the function, among `funcs`.
    pub functions: Vec<(StrId, u32)>,
    /// Functions of blocks, which become variables only where nothing is in their way.
    pub hoisted: Vec<StrId>,
}

/// Source text, and the name of the file that it came from.
pub struct Source {
    pub name: String,
    pub text: JsStr,
    lines: OnceCell<Vec<u32>>,
}
impl Source {
    pub fn new(name: &str, text: JsStr) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_owned(),
            text,
            lines: OnceCell::new(),
        })
    }
    /// Line and column of a place, both from 1.
    pub fn place(&self, pos: u32) -> (u32, u32) {
        let lines = self.lines.get_or_init(|| {
            let mut starts = vec![0];
            for i in 0..self.text.len() {
                let u = self.text.at(i);
                if is_line_end(u) && !(u == 13 && self.text.get(i + 1) == Some(10)) {
                    starts.push(i as u32 + 1);
                }
            }
            starts
        });
        let line = lines.partition_point(|start| *start <= pos);
        (line as u32, pos - lines[line - 1] + 1)
    }
}

pub struct Code {
    pub ops: Vec<Op>,
    pub consts: Vec<Value>,
    pub names: Vec<StrId>,
    pub ics: Box<[Ic]>,
    pub funcs: Vec<Rc<Code>>,
    pub templates: Vec<Template>,
    pub regexps: Vec<Literal>,
    pub envs: Vec<EnvInfo>,
    /// The innermost first.
    pub handlers: Vec<Handler>,
    pub evals: Vec<EvalInfo>,
    /// From which instruction on the code comes from which place of the source.
    pub places: Vec<(u32, u32)>,
    pub declared: Declared,
    pub regs: u16,
    /// Parameters before the first with a default.
    pub length: u16,
    pub params: u16,
    pub name: StrId,
    pub kind: FuncKind,
    pub strict: bool,
    /// The heads of classes in sloppy code, which are strict: after which instruction each
    /// begins, and its last.
    pub heads: Vec<(u32, u32)>,
    pub is_async: bool,
    pub generator: bool,
    /// It needs the arguments beyond its parameters.
    pub keeps_args: bool,
    /// The places of the parameters in the environment, for a sloppy `arguments`.
    pub mapped: Rc<[u32]>,
    pub source: Rc<Source>,
    pub start: u32,
    pub end: u32,
    pub realm: Cell<u16>,
    pub mark: Cell<u32>,
}
impl Code {
    /// The bytes that it takes, without the functions inside. Those share the source, so each
    /// has its part of that, and a regular expression is shared with the objects made of it.
    pub fn bytes(&self) -> usize {
        let programs = self.regexps.iter().filter_map(|l| l.program.get());
        size_of::<Self>()
            + self.ops.len() * size_of::<Op>()
            + self.consts.len() * size_of::<Value>()
            + self.names.len() * size_of::<StrId>()
            + self.ics.len() * size_of::<Ic>()
            + self.places.len() * 8
            + self.source.text.bytes() / Rc::strong_count(&self.source)
            + programs
                .map(|p| p.weight() / Rc::strong_count(p))
                .sum::<usize>()
    }
    /// Whether the instruction before this place is strict code.
    #[inline]
    pub fn strict_at(&self, pc: usize) -> bool {
        let inside = |h: &(u32, u32)| (h.0 as usize) < pc && pc <= h.1 as usize;
        self.strict || !self.heads.is_empty() && self.heads.iter().any(inside)
    }
    /// The place in the source of an instruction.
    pub fn pos(&self, pc: usize) -> u32 {
        let at = self.places.partition_point(|p| p.0 as usize <= pc);
        at.checked_sub(1).map_or(self.start, |i| self.places[i].1)
    }
    pub fn is_constructor(&self) -> bool {
        match self.kind {
            FuncKind::Normal => !self.is_async && !self.generator,
            FuncKind::Base | FuncKind::Derived => true,
            _ => false,
        }
    }
    pub fn is_class(&self) -> bool {
        matches!(self.kind, FuncKind::Base | FuncKind::Derived)
    }
    pub fn text(&self) -> JsStr {
        self.source
            .text
            .slice(self.start as usize..self.end as usize)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn instructions_are_small() {
        assert!(std::mem::size_of::<super::Op>() <= 12);
    }
}
