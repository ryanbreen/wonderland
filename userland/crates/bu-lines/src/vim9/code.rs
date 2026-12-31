//! What a function of Vim9 script is made into before it runs: expressions and commands whose
//! names, types, and variables are known.
use super::{
    classes::Class,
    scopes::Scope,
    types::{Signature, Type},
};
use crate::{functions::Lines, value::Value};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// A variable that more than one function sees.
pub(crate) type Slot = Rc<RefCell<Value>>;

/// A place in the text of a script: a line by its place among the others, and a byte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Place {
    pub row: usize,
    pub col: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Order {
    Equal,
    Differs,
    Less,
    LessEqual,
    More,
    MoreEqual,
    Is,
    IsNot,
    Matches,
    MatchesNot,
}
impl Order {
    pub fn sign(self) -> &'static str {
        match self {
            Order::Equal => "==",
            Order::Differs => "!=",
            Order::Less => "<",
            Order::LessEqual => "<=",
            Order::More => ">",
            Order::MoreEqual => ">=",
            Order::Is => "is",
            Order::IsNot => "isnot",
            Order::Matches => "=~",
            Order::MatchesNot => "!~",
        }
    }
    pub fn holds(self, order: std::cmp::Ordering) -> bool {
        match self {
            Order::Equal | Order::Is | Order::Matches => order.is_eq(),
            Order::Differs | Order::IsNot | Order::MatchesNot => order.is_ne(),
            Order::Less => order.is_lt(),
            Order::LessEqual => order.is_le(),
            Order::More => order.is_gt(),
            Order::MoreEqual => order.is_ge(),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Expr {
    Value(Value),
    /// A variable of the function that runs.
    Local(usize),
    /// One that a function in it uses too, and one of the function around it.
    Cell(usize),
    Outer(usize),
    /// One of a script.
    Shared(Slot),
    /// One that is found by its name when it is wanted.
    Named(Vec<u8>),
    /// What the older language has for an option, a register, and the like.
    Older(Vec<u8>),

    /// Numbers alone: + - * / %, and < and > for shifts.
    Math(u8, Box<(Expr, Expr)>),
    Compare(Order, Box<(Expr, Expr)>),
    /// The same for any values.
    AnyMath(u8, Box<(Expr, Expr)>),
    AnyCompare(Order, bool, Box<(Expr, Expr)>),
    TextCompare(Order, bool, Box<(Expr, Expr)>),
    /// Whether a value is null.
    IsNull(bool, Box<Expr>),
    Join(Vec<Expr>),
    And(Box<(Expr, Expr)>),
    Or(Box<(Expr, Expr)>),
    Not(Box<Expr>),
    Minus(Box<Expr>),
    Plus(Box<Expr>),
    Either(Box<(Expr, Expr, Expr)>),
    Falsy(Box<(Expr, Expr)>),

    List(Vec<Expr>, Option<Rc<Type>>),
    Dict(Vec<(Expr, Expr)>, Option<Rc<Type>>),
    Item(Box<(Expr, Expr)>),
    Items(Box<(Expr, Option<Expr>, Option<Expr>)>),
    Member(Box<Expr>, Vec<u8>),
    Field(Box<Expr>, usize, Vec<u8>),
    /// The same where only the value tells the class: an object's variable by its name.
    NamedField(Box<Expr>, Vec<u8>),

    Call(Rc<Def>, Vec<Expr>),
    /// A function of the editor, with what its arguments have to be.
    Builtin(&'static str, Found, Vec<Expr>),
    Length(Box<Expr>),
    CallNamed(Vec<u8>, Vec<Expr>),
    CallValue(Box<Expr>, Vec<Expr>),
    /// A function of a script that is only read when it is called.
    There(Rc<super::scopes::Import>, Vec<u8>),
    /// A method of an object by its place in the class, or by its name.
    Method(Box<Expr>, usize, Vec<Expr>),
    NamedMethod(Box<Expr>, Vec<u8>, Vec<Expr>),
    /// A method of the class around this one, whatever class the object has.
    Fixed(Rc<Def>, Box<Expr>, Vec<Expr>),
    New(Rc<Class>, Option<Rc<Def>>, Vec<Expr>),
    /// A method of an object as a function.
    Bound(Box<Expr>, usize),

    /// A function in this one, with the variables that it uses: those of `Cell` and `Outer`.
    Closure(Rc<Def>, Vec<Expr>),
    /// A function of a script as a value.
    Function(Rc<Def>),
    /// Fail if the value has another type. The number is that of an argument.
    Check(Box<Expr>, Rc<Type>, u8),
    /// A list or a dictionary for a variable that says what its items are.
    Marked(Box<Expr>, Rc<Type>),
    Truth(Box<Expr>),
    /// The text of an expression in a text, or for a key.
    Text(Box<Expr>),
    /// Whether a value is more than nothing.
    Something(Box<Expr>),
    /// The value stays as it is from now on, for :const.
    Kept(Box<Expr>),
    /// What fails only if it runs.
    Fail(&'static str, Vec<u8>),
}

/// What is known of a function of the editor, so that a call looks for nothing: the letters of
/// its arguments in this language, the row that it has in `known`, and when the items that map()
/// makes can be of another type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Free {
    Never,
    /// If nothing else holds the list or the dictionary.
    Alone,
}
/// See `Free`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Found {
    pub kinds: Option<&'static str>,
    pub known: Option<&'static crate::known::Known>,
    pub free: Free,
}

/// Where a command puts a value.
#[derive(Debug)]
pub(crate) enum Target {
    Local(usize),
    Cell(usize),
    Outer(usize),
    Shared(Slot),
    Named(Vec<u8>),
    /// What the older language has: an option, a register, or an environment variable.
    Older(Vec<u8>),
    Item(Box<(Expr, Expr)>),
    Items(Box<(Expr, Option<Expr>, Option<Expr>)>),
    Member(Box<Expr>, Vec<u8>),
    Field(Box<Expr>, usize),
    NamedField(Box<Expr>, Vec<u8>),
    Nowhere,
}
/// A target, and the type that a value for it has to have where only the value tells.
#[derive(Debug)]
pub(crate) struct Goal {
    pub target: Target,
    pub check: Option<Rc<Type>>,
}

#[derive(Debug)]
pub(crate) struct Step {
    pub row: u32,
    pub what: What,
}
#[derive(Debug)]
pub(crate) enum Part {
    Text(Vec<u8>),
    Value(Expr),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Says {
    Echo,
    On,
    Message,
    Error,
    Console,
    Window,
}

#[derive(Debug)]
pub(crate) enum What {
    Set(Goal, Expr),
    /// A new variable for each time that this runs.
    Declare(usize, Expr),
    /// A number is added to one of this function, and a text comes after one.
    Count(usize, Expr),
    Append(Goal, Expr),
    /// + - * / % or . and =.
    Change(Goal, u8, Expr),
    /// Several targets for the items of a list, and whether the last one gets all that is left.
    Spread(Vec<Goal>, bool, Expr, usize),
    Do(Expr),
    If(Vec<(Option<Expr>, Vec<Step>)>),
    While(Expr, Vec<Step>),
    For(Vec<Goal>, bool, Expr, Vec<Step>, usize),
    Try(Box<Try>),
    Block(Vec<Step>),
    Return(Option<Expr>),
    Break,
    Continue,
    Throw(Expr),
    Say(Says, Vec<Expr>),
    Execute(Vec<Expr>),
    /// A command of the editor, with the values that are parts of it.
    Command(Vec<Part>),
    /// The same with modifiers in front of a command that is made for this.
    Under(Vec<u8>, Rc<Vec<Step>>),
    /// A command of the older language.
    Older(Vec<u8>),
    /// A function that all scripts see gets its name.
    Global(Vec<u8>, Expr),
    Defer(Expr, Vec<Expr>),
    /// :redir with a variable: the start, and the end with where the text goes, which can be
    /// behind what is there.
    Redirect(Option<(Goal, bool)>),
    Unlet(Vec<(Target, bool)>),
    /// Whether it locks, how deep, and the name of the variable.
    Lock(Goal, bool, usize, Vec<u8>),
    Nothing,
}

#[derive(Debug)]
pub(crate) struct Try {
    pub body: Vec<Step>,
    /// The row, the pattern, and the commands of each :catch.
    pub catches: Vec<(u32, Option<Vec<u8>>, Vec<Step>)>,
    pub last: Option<Vec<Step>>,
}

/// A function that can run.
#[derive(Debug, Default)]
pub(crate) struct Code {
    pub steps: Vec<Step>,
    /// How many variables it has, those that it takes first, and how many that others use too.
    pub slots: usize,
    pub cells: usize,
    /// The parameters that functions in it use, and the variable for each.
    pub shared: Vec<(usize, usize)>,
    /// What a parameter has where a call gives nothing.
    pub usual: Vec<(usize, Expr)>,
}

#[derive(Debug, Default)]
pub(crate) enum State {
    #[default]
    Waits,
    /// It is made now, so that one that calls itself does not start again.
    Starts,
    Made(Rc<Code>),
    Wrong,
    /// Its script was read again, and this is no function of it any more.
    Gone,
}

/// A function of Vim9 script.
#[derive(Debug)]
pub(crate) struct Def {
    /// The name that messages have, and the one that a script gave it.
    pub name: Rc<[u8]>,
    pub short: Vec<u8>,

    pub signature: RefCell<Rc<Signature>>,
    /// The text of the script, and where in it the commands start.
    pub lines: Rc<Lines>,
    pub head: Place,
    pub body: Place,
    /// The line of its :enddef.
    pub last: usize,
    /// The names that it sees, and the script and the class that have it.
    pub scope: Rc<Scope>,
    pub class: Option<Rc<Class>>,
    pub fixed: bool,
    /// Whether a script of the sandbox made it, so that it runs there whoever calls it.
    pub boxed: bool,
    pub state: RefCell<State>,
    pub exported: Cell<bool>,
}
impl Def {
    pub fn signature(&self) -> Rc<Signature> {
        self.signature.borrow().clone()
    }
    pub fn kind(&self) -> Type {
        Type::Function(self.signature())
    }
}

/// A function with the variables around it that it uses, and its object.
#[derive(Clone, Debug)]
pub(crate) struct Closure {
    pub def: Rc<Def>,
    pub outer: Rc<[Slot]>,
    pub this: Option<Value>,
    /// Whether it runs in the sandbox, because it or its function was made there.
    pub boxed: bool,
}
