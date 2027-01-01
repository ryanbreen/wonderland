//! From the tree of a program to one without names.
use crate::builtins::{self, Special};
use crate::modules::{told, Modules};
use crate::object::Object;
use crate::operate::negate;
use crate::syntax::{
    constant, place, Ast, Definition, Member, Mistake, Operator, Parser, Pattern, Piece,
};
use crate::tree::{Function, Kind, Need, Node, Shape, Shapes, Tree, Trouble};
use crate::value::Value;
use std::cell::{Cell, OnceCell};
use std::collections::HashMap;

/// A name that can be used at a place.
#[derive(Clone)]
enum Name {
    Variable(String),
    Label(String),
    /// With its bit.
    Parameter(String, usize),
    /// With its count of parameters. It takes no place among the variables.
    Function(String, usize, &'static Function),
    /// The value of a variable that never changes.
    Constant(String, Value),
}
/// The functions of one module, for the names before `::` that others give it.
pub type Exports = Vec<(String, usize, &'static Function)>;

pub struct Compiler<'a> {
    text: &'a str,
    /// What the text is called in messages.
    file: &'a str,
    names: Vec<Name>,
    /// What is wrong in what is being compiled, and what it calls.
    trouble: Trouble,
    /// The parameters that were asked for by themselves, as bits.
    asked: u64,
    /// The variables of a pattern, which its own names do not know.
    hidden: std::ops::Range<usize>,
    shared: &'a mut Shared,
}
/// What all modules have together.
pub struct Shared {
    pub modules: Modules,
    /// The functions of the language that are written in it.
    library: HashMap<(String, usize), &'static Function>,
    functions: usize,
}
impl Shared {
    pub fn new(modules: Modules) -> Self {
        Self { modules, library: HashMap::new(), functions: 0 }
    }
}

const ONE: Need = Some(0);
fn both(a: Need, b: Need) -> Need {
    Some(a? | b?)
}
fn node(kind: Kind, need: Need) -> Tree {
    // It lives as long as the process does.
    Box::leak(Box::new(Node { kind, need }))
}

impl<'a> Compiler<'a> {
    pub fn new(text: &'a str, file: &'a str, shared: &'a mut Shared) -> Self {
        Self { text, file, names: Vec::new(), trouble: Trouble::default(), asked: 0, hidden: 0..0, shared }
    }
    pub fn constant(&mut self, name: &str, value: Value) {
        self.names.push(Name::Constant(name.into(), value));
    }
    pub fn import(&mut self, prefix: Option<&str>, functions: &Exports) {
        for (name, count, function) in functions {
            let name = match prefix {
                Some(prefix) => format!("{prefix}::{name}"),
                None => name.clone(),
            };
            self.names.push(Name::Function(name, *count, function));
        }
    }
    /// All functions that were defined here, after the first names.
    pub fn exports(&self, first: usize) -> Exports {
        let functions = self.names[first..].iter().filter_map(|name| match name {
            Name::Function(name, count, function) => Some((name.clone(), *count, *function)),
            _ => None,
        });
        functions.collect()
    }

    pub fn names(&self) -> usize {
        self.names.len()
    }
    /// What is wrong in all that is asked for: in the expression itself, or else in the functions
    /// that it calls, in the order in which they are written.
    pub fn mistakes(&self) -> Vec<String> {
        if !self.trouble.mistakes.is_empty() {
            return self.trouble.mistakes.clone();
        }
        let mut called: Vec<&'static Function> = Vec::new();
        let mut open = self.trouble.calls.clone();
        while let Some(function) = open.pop() {
            if called.iter().any(|known| std::ptr::eq(*known, function)) {
                continue;
            }
            called.push(function);
            open.extend(function.trouble.get().iter().flat_map(|trouble| &trouble.calls));
        }
        called.sort_by_key(|function| function.number);
        let trouble = called.iter().filter_map(|function| function.trouble.get());
        trouble.flat_map(|trouble| trouble.mistakes.clone()).collect()
    }

    fn mistake(&mut self, message: String, at: usize) -> Tree {
        let mistake = Mistake { message, at: Some(place(self.text, at)) };
        self.trouble.mistakes.push(told(self.text, self.file, &mistake));
        node(Kind::Identity, ONE)
    }

    pub fn define(&mut self, definition: &Definition) {
        let outer_trouble = std::mem::take(&mut self.trouble);
        for sure in [true, false] {
            let first = self.names.iter().filter(|name| matches!(name, Name::Parameter(..))).count();
            let count = definition.parameters.len();
            // It can be asked for within itself, which then needs all that it could need.
            let all = (0..first + count).try_fold(0u64, |bits, bit| Some(bits | bit_of(bit)?));
            let function: &'static Function = Box::leak(Box::new(Function {
                body: OnceCell::new(),
                need: Cell::new(if sure { all } else { None }),
                first,
                count,
                calls_itself: Cell::new(false),
                values: Cell::new(0),
                bound: Cell::new(0),
                number: self.shared.functions,
                trouble: OnceCell::new(),
            }));
            self.shared.functions += 1;
            let names = self.names.len();
            let own = (first..first + count).filter_map(bit_of).fold(0, |bits, bit| bits | bit);
            self.asked &= !own;
            self.names.push(Name::Function(definition.name.clone(), count, function));
            for (bit, (name, _)) in definition.parameters.iter().enumerate() {
                self.names.push(Name::Parameter(name.clone(), first + bit));
            }
            let values = definition.parameters.iter().enumerate();
            let values: Vec<_> = values.filter(|(_, (_, value))| *value).collect();
            // Each value is bound around all that follows.
            let mut outer = Vec::new();
            for (bit, (name, _)) in &values {
                let up = self.slots_after(names) - 1 - bit;
                outer.push(node(Kind::Parameter(up), bit_of(first + bit)));
                self.names.push(Name::Variable(name.clone()));
            }
            let mut body = self.tree(&definition.body);
            for source in outer.into_iter().rev() {
                let need = both(source.need, body.need);
                body = node(Kind::As(source, Shapes::One(Shape::Variable), body), need);
            }
            self.names.truncate(names + 1);
            let need = body.need;
            function.need.set(need);
            let _ = function.body.set(body);
            let own = values.iter().filter_map(|(bit, _)| bit_of(first + bit));
            let own = own.fold(0, |bits, bit| bits | bit);
            function.bound.set(own);
            function.values.set(own & !self.asked);
            let trouble = std::mem::take(&mut self.trouble);
            let done = need.is_some()
                || !function.calls_itself.get()
                || !trouble.mistakes.is_empty()
                || !sure;
            let _ = function.trouble.set(trouble);
            if done {
                break;
            }
            // It called itself as if it gave one output, which it does not.
            self.names.truncate(names);
        }
        self.trouble = outer_trouble;
    }
    /// How many places the names from here on take.
    fn slots_after(&self, from: usize) -> usize {
        let names = self.names[from..].iter();
        names.filter(|name| !matches!(name, Name::Function(..) | Name::Constant(..))).count()
    }

    fn call(&mut self, name: &str, arguments: &[Ast], at: usize) -> Tree {
        let mut up = 0;
        for index in (0..self.names.len()).rev() {
            match &self.names[index] {
                Name::Function(this, count, function)
                    if *count == arguments.len() && this == name =>
                {
                    let function = *function;
                    if function.body.get().is_none() {
                        function.calls_itself.set(true);
                    }
                    self.trouble.calls.push(function);
                    let arguments = arguments.iter().map(|tree| self.tree(tree)).collect();
                    return call(function, up, arguments);
                }
                Name::Parameter(this, bit) if arguments.is_empty() && this == name => {
                    let bit = bit_of(*bit);
                    self.asked |= bit.unwrap_or(0);
                    return node(Kind::Parameter(up), bit);
                }
                Name::Function(..) | Name::Constant(..) => {}
                _ => up += 1,
            }
        }
        if let Some(tree) = self.builtin(name, arguments, up) {
            return tree;
        }
        for argument in arguments {
            self.tree(argument);
        }
        self.mistake(format!("{name}/{} is not defined", arguments.len()), at)
    }

    /// A function of the language itself. UP is how many variables there are.
    fn builtin(&mut self, name: &str, arguments: &[Ast], up: usize) -> Option<Tree> {
        let count = arguments.len();
        if let Some(native) = builtins::native(name, count) {
            let arguments: Vec<_> = arguments.iter().map(|tree| self.tree(tree)).collect();
            let need = arguments.iter().fold(ONE, |need, tree| both(need, tree.need));
            return Some(node(Kind::Native(native, arguments), need));
        }
        if let Some(native) = builtins::each(name, count) {
            let arguments = arguments.iter().map(|tree| self.tree(tree)).collect();
            return Some(node(Kind::Iterate(node(Kind::Native(native, arguments), None)), None));
        }
        if let Some(special) = builtins::special(name, count) {
            let mut arguments: Vec<_> = arguments.iter().map(|tree| self.tree(tree)).collect();
            if special == Special::Substitute {
                let all = node(Kind::Literal("g".into()), ONE);
                match (name, arguments.get(2)) {
                    ("gsub", Some(&flags)) => {
                        arguments[2] = node(Kind::Binary(Operator::Add, all, flags), flags.need);
                    }
                    ("gsub", None) => arguments.push(all),
                    (_, None) => arguments.push(node(Kind::Literal(Value::Null), ONE)),
                    _ => {}
                }
            }
            let need = match special {
                Special::Path
                | Special::Empty
                | Special::Range
                | Special::Limit
                | Special::First
                | Special::Repeat
                | Special::Recurse
                | Special::Inputs
                | Special::Substitute
                | Special::ToStream
                | Special::FromStream => None,
                Special::GetPath => arguments[0].need,
                _ => ONE,
            };
            return Some(node(Kind::Special(special, arguments), need));
        }
        let key = (name.to_string(), count);
        let function = match self.shared.library.get(&key) {
            Some(function) => *function,
            None => {
                let text = builtins::library(name, count)?;
                let Ok(program) = Parser::new(text, "").program() else { return None };
                let mut inner = Compiler::new(text, "", self.shared);
                for definition in &program.definitions {
                    inner.define(definition);
                }
                let (_, _, function) = inner.exports(0).pop()?;
                self.shared.library.insert(key, function);
                function
            }
        };
        let arguments = arguments.iter().map(|tree| self.tree(tree)).collect();
        Some(call(function, up, arguments))
    }

    fn variable(&mut self, name: &str, at: usize) -> Tree {
        let mut up = 0;
        for (at, known) in self.names.iter().enumerate().rev() {
            match known {
                Name::Variable(this) if this == name && !self.hidden.contains(&at) => {
                    return node(Kind::Variable(up), ONE);
                }
                Name::Constant(this, value) if this == name => {
                    return node(Kind::Literal(value.clone()), ONE);
                }
                Name::Function(..) | Name::Constant(..) => {}
                _ => up += 1,
            }
        }
        if name == "ENV" {
            return node(Kind::Special(Special::Environment, Vec::new()), ONE);
        }
        if name == "JQ_BUILD_CONFIGURATION" {
            return node(Kind::Literal(crate::options::build().into()), ONE);
        }
        self.mistake(format!("${name} is not defined"), at)
    }

    /// The patterns, after which their variables are names.
    fn shapes(&mut self, patterns: &[Pattern]) -> (Shapes, Need) {
        let start = self.names.len();
        if let [pattern] = patterns {
            let (shape, need) = self.shape(pattern, start);
            return (Shapes::One(shape), need);
        }
        let mut all: Vec<String> = Vec::new();
        for pattern in patterns {
            variables(pattern, &mut all);
        }
        let mut shapes = Vec::new();
        for pattern in patterns {
            let (shape, _) = self.shape(pattern, start);
            let bound = &self.names[start..];
            let places = all.iter().map(|name| {
                bound.iter().rev().position(|this| matches!(this, Name::Variable(it) if it == name))
            });
            shapes.push((shape, places.collect()));
            self.names.truncate(start);
        }
        let count = all.len();
        self.names.extend(all.into_iter().map(Name::Variable));
        (Shapes::Many(shapes, count), None)
    }
    fn shape(&mut self, pattern: &Pattern, start: usize) -> (Shape, Need) {
        match pattern {
            Pattern::Variable(name) => {
                self.names.push(Name::Variable(name.clone()));
                (Shape::Variable, ONE)
            }
            Pattern::Array(items) => {
                let mut need = ONE;
                let items = items.iter().map(|item| {
                    let (shape, its) = self.shape(item, start);
                    need = both(need, its);
                    shape
                });
                (Shape::Array(items.collect()), need)
            }
            Pattern::Object(members) => {
                let mut need = ONE;
                let mut shapes = Vec::new();
                for (key, variable, pattern) in members {
                    let outer = std::mem::replace(&mut self.hidden, start..self.names.len());
                    let key = self.tree(key);
                    self.hidden = outer;
                    need = both(need, key.need);
                    if let Some(name) = variable {
                        self.names.push(Name::Variable(name.clone()));
                    }
                    let shape = pattern.as_ref().map(|pattern| {
                        let (shape, its) = self.shape(pattern, start);
                        need = both(need, its);
                        shape
                    });
                    shapes.push((key, variable.is_some(), shape));
                }
                (Shape::Object(shapes), need)
            }
        }
    }

    pub fn tree(&mut self, tree: &Ast) -> Tree {
        if !matches!(tree, Ast::Literal(_)) {
            if let Some(value) = constant(tree) {
                return node(Kind::Literal(value), ONE);
            }
        }
        match tree {
            Ast::Identity => node(Kind::Identity, ONE),
            Ast::Descend => node(Kind::Descend, None),
            Ast::Literal(value) => node(Kind::Literal(value.clone()), ONE),
            Ast::Format(name) => node(Kind::Format(name.clone()), ONE),
            Ast::Text(format, pieces) => {
                let mut need = ONE;
                let pieces = pieces.iter().map(|piece| match piece {
                    Piece::Text(text) => Ok(text.clone()),
                    Piece::Value(tree) => {
                        let tree = self.tree(tree);
                        need = both(need, tree.need);
                        Err(tree)
                    }
                });
                let pieces = pieces.collect();
                node(Kind::Text(format.clone(), pieces), need)
            }
            Ast::Index(of, key) => {
                let (of, key) = (self.tree(of), self.tree(key));
                node(Kind::Index(of, key), both(of.need, key.need))
            }
            Ast::Slice(of, from, to) => {
                let of = self.tree(of);
                let from = from.as_ref().map(|tree| self.tree(tree));
                let to = to.as_ref().map(|tree| self.tree(tree));
                let bounds = [from, to].into_iter().flatten();
                let need = bounds.fold(of.need, |need, tree| both(need, tree.need));
                node(Kind::Slice(of, from, to), need)
            }
            Ast::Iterate(of) => node(Kind::Iterate(self.tree(of)), None),
            Ast::Try(body, handler) => {
                let body = self.tree(body);
                let handler = handler.as_ref().map(|tree| self.tree(tree));
                let need = handler.and_then(|handler| both(body.need, handler.need));
                node(Kind::Try(body, handler), need)
            }
            Ast::Array(None) => node(Kind::Literal(Vec::new().into()), ONE),
            Ast::Array(Some(items)) => node(Kind::Array(self.tree(items)), ONE),
            Ast::Object(members) => {
                let mut need = ONE;
                let mut trees = Vec::new();
                for (key, value) in members {
                    let key = self.tree(key);
                    let value = match value {
                        Member::Value(value) => self.tree(value),
                        Member::Same => {
                            let own = node(Kind::Identity, ONE);
                            node(Kind::Index(own, key), key.need)
                        }
                    };
                    need = both(need, both(key.need, value.need));
                    trees.push((key, value));
                }
                node(Kind::Object(trees), need)
            }
            Ast::Negate(of) => {
                let of = self.tree(of);
                if let Kind::Literal(value) = &of.kind {
                    if let Ok(value) = negate(value) {
                        return node(Kind::Literal(value), ONE);
                    }
                }
                node(Kind::Negate(of), of.need)
            }
            Ast::Pipe(a, b) => {
                let (a, b) = (self.tree(a), self.tree(b));
                node(Kind::Pipe(a, b), both(a.need, b.need))
            }
            Ast::Comma(a, b) => {
                let (a, b) = (self.tree(a), self.tree(b));
                node(Kind::Comma(a, b), None)
            }
            Ast::Alternative(a, b) => {
                let (a, b) = (self.tree(a), self.tree(b));
                node(Kind::Alternative(a, b), both(a.need, b.need))
            }
            Ast::And(a, b) => {
                let (a, b) = (self.tree(a), self.tree(b));
                node(Kind::And(a, b), both(a.need, b.need))
            }
            Ast::Or(a, b) => {
                let (a, b) = (self.tree(a), self.tree(b));
                node(Kind::Or(a, b), both(a.need, b.need))
            }
            Ast::Binary(operator, a, b) => {
                let (a, b) = (self.tree(a), self.tree(b));
                node(Kind::Binary(*operator, a, b), both(a.need, b.need))
            }
            Ast::Update(change, path, value) => {
                let (path, value) = (self.tree(path), self.tree(value));
                let need = match change {
                    crate::syntax::Change::Through => ONE,
                    _ => value.need,
                };
                node(Kind::Update(*change, path, value), need)
            }
            Ast::If(condition, then, other) => {
                let condition = self.tree(condition);
                let then = self.tree(then);
                let other = match other {
                    Some(tree) => self.tree(tree),
                    None => node(Kind::Identity, ONE),
                };
                let need = both(condition.need, both(then.need, other.need));
                node(Kind::If(condition, then, other), need)
            }
            Ast::Reduce(source, patterns, steps) => {
                let source = self.tree(source);
                let first = self.tree(&steps[0]);
                let start = self.names.len();
                let (shapes, _) = self.shapes(patterns);
                let update = self.tree(&steps[1]);
                self.names.truncate(start);
                node(Kind::Reduce(source, shapes, first, update), first.need)
            }
            Ast::Foreach(source, patterns, steps, extract) => {
                let source = self.tree(source);
                let first = self.tree(&steps[0]);
                let start = self.names.len();
                let (shapes, _) = self.shapes(patterns);
                let update = self.tree(&steps[1]);
                let extract = extract.as_ref().map(|tree| self.tree(tree));
                self.names.truncate(start);
                node(Kind::Foreach(source, shapes, first, update, extract), None)
            }
            Ast::As(source, patterns, body) => {
                let source = self.tree(source);
                let start = self.names.len();
                let (shapes, need) = self.shapes(patterns);
                let body = self.tree(body);
                self.names.truncate(start);
                let need = both(need, both(source.need, body.need));
                node(Kind::As(source, shapes, body), need)
            }
            Ast::Label(name, body) => {
                self.names.push(Name::Label(name.clone()));
                let body = self.tree(body);
                self.names.pop();
                node(Kind::Label(body), None)
            }
            Ast::Break(name, at) => {
                let mut up = 0;
                for known in self.names.iter().rev() {
                    match known {
                        Name::Label(this) if this == name => return node(Kind::Break(up), None),
                        Name::Function(..) | Name::Constant(..) => {}
                        _ => up += 1,
                    }
                }
                self.mistake(format!("$*label-{name} is not defined"), *at)
            }
            Ast::Call(name, arguments, at) => self.call(name, arguments, *at),
            Ast::Variable(name, at) => self.variable(name, *at),
            Ast::Define(definition, rest) => {
                let start = self.names.len();
                self.define(definition);
                let rest = self.tree(rest);
                self.names.truncate(start);
                rest
            }
        }
    }
}

fn bit_of(bit: usize) -> Need {
    1u64.checked_shl(bit as u32)
}

fn call(function: &'static Function, up: usize, arguments: Vec<Tree>) -> Tree {
    let need = function.need.get().and_then(|bits| {
        let own = |at: usize| bit_of(function.first + at).unwrap_or(0);
        let outer = (0..function.count).fold(bits, |bits, at| bits & !own(at));
        let needed = arguments.iter().enumerate().filter(|(at, _)| bits & own(*at) != 0);
        needed.fold(Some(outer), |need, (_, tree)| both(need, tree.need))
    });
    node(Kind::Call(function, up, arguments), need)
}

fn variables(pattern: &Pattern, all: &mut Vec<String>) {
    let mut add = |name: &String| {
        if !all.contains(name) {
            all.push(name.clone());
        }
    };
    match pattern {
        Pattern::Variable(name) => add(name),
        Pattern::Array(items) => items.iter().for_each(|item| variables(item, all)),
        Pattern::Object(members) => {
            for (_, variable, _) in members {
                variable.iter().for_each(&mut add);
            }
            members.iter().filter_map(|member| member.2.as_ref()).for_each(|it| variables(it, all));
        }
    }
}

/// The values of `--arg` and its like, and those that a program always has.
pub fn constants(named: &Object, positional: &Value) -> Vec<(String, Value)> {
    let mut all = Object::default();
    all.insert("positional".into(), positional.clone());
    all.insert("named".into(), named.clone().into());
    let named = named.iter().map(|(name, value)| (name.as_str().to_string(), value.clone()));
    std::iter::once(("ARGS".to_string(), all.into())).chain(named).collect()
}
