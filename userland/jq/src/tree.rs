//! A program that is ready to run. All names are gone from it: a variable is told by how many
//! others were bound after it.
use crate::builtins::{Native, Special};
use crate::syntax::{Change, Operator};
use crate::value::Value;
use std::cell::{Cell, OnceCell};

/// Which parameters of the functions around a node must give one output each, as bits, so that
/// the node does too. Nothing if it may give none or more all the same.
pub type Need = Option<u64>;

pub struct Node {
    pub kind: Kind,
    pub need: Need,
}
/// Programs live as long as the process.
pub type Tree = &'static Node;

pub enum Kind {
    Identity,
    Descend,
    Literal(Value),
    /// Strings and expressions in turn, with a format for the expressions.
    Text(Option<String>, Vec<Result<String, Tree>>),
    Format(String),
    Index(Tree, Tree),
    Slice(Tree, Option<Tree>, Option<Tree>),
    Iterate(Tree),
    Try(Tree, Option<Tree>),
    Array(Tree),
    Object(Vec<(Tree, Tree)>),
    Negate(Tree),
    Pipe(Tree, Tree),
    Comma(Tree, Tree),
    Alternative(Tree, Tree),
    And(Tree, Tree),
    Or(Tree, Tree),
    Binary(Operator, Tree, Tree),
    Update(Change, Tree, Tree),
    If(Tree, Tree, Tree),
    Reduce(Tree, Shapes, Tree, Tree),
    Foreach(Tree, Shapes, Tree, Tree, Option<Tree>),
    As(Tree, Shapes, Tree),
    Label(Tree),
    /// The label is a variable.
    Break(usize),
    Variable(usize),
    /// An argument of the function around it.
    Parameter(usize),
    /// How many variables were bound since the function was defined comes with it.
    Call(&'static Function, usize, Vec<Tree>),
    Native(Native, Vec<Tree>),
    Special(Special, Vec<Tree>),
}

pub struct Function {
    pub body: OnceCell<Tree>,
    /// What a call can count on while the body is not known.
    pub need: Cell<Need>,
    /// The bit of the first parameter.
    pub first: usize,
    pub count: usize,
    pub calls_itself: Cell<bool>,
    /// The parameters that are only asked for as the variables that they begin with, as bits.
    pub values: Cell<u64>,
    /// All parameters with a dollar sign.
    pub bound: Cell<u64>,
    /// How many functions there were before it, and what is wrong in it.
    pub number: usize,
    pub trouble: OnceCell<Trouble>,
}

/// What only matters if a function is called.
#[derive(Default)]
pub struct Trouble {
    pub mistakes: Vec<String>,
    /// The functions that it calls.
    pub calls: Vec<&'static Function>,
}

/// The patterns between `?//`.
pub enum Shapes {
    One(Shape),
    /// Each pattern, and where each variable of all of them is after it, if it has one.
    Many(Vec<(Shape, Vec<Option<usize>>)>, usize),
}
pub enum Shape {
    Variable,
    Array(Vec<Shape>),
    /// Each name, whether its value goes into a variable, and the pattern for that.
    Object(Vec<(Tree, bool, Option<Shape>)>),
}
