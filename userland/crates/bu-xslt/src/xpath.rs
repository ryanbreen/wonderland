//! Expressions of XPath 1.0, with the functions that XSLT 1.0 adds, as they are read. What they
//! are worth is in `value`.
mod functions;
mod value;
mod walk;
pub use functions::Function;
pub use value::*;

use crate::{names::*, Fault};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Child,
    Attribute,
    Descendant,
    DescendantOrSelf,
    Itself,
    Parent,
    Ancestor,
    AncestorOrSelf,
    Following,
    FollowingSibling,
    Preceding,
    PrecedingSibling,
    Namespace,
}
impl Axis {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "child" => Self::Child,
            "attribute" => Self::Attribute,
            "descendant" => Self::Descendant,
            "descendant-or-self" => Self::DescendantOrSelf,
            "self" => Self::Itself,
            "parent" => Self::Parent,
            "ancestor" => Self::Ancestor,
            "ancestor-or-self" => Self::AncestorOrSelf,
            "following" => Self::Following,
            "following-sibling" => Self::FollowingSibling,
            "preceding" => Self::Preceding,
            "preceding-sibling" => Self::PrecedingSibling,
            "namespace" => Self::Namespace,
            _ => return None,
        })
    }
    /// Whether it goes toward the start of the document.
    pub fn is_reverse(self) -> bool {
        matches!(
            self,
            Self::Ancestor | Self::AncestorOrSelf | Self::Preceding | Self::PrecedingSibling
        )
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Test {
    Node,
    /// Any element, or any attribute on the axis of these.
    Any,
    Space(Word),
    Name(Name),
    Text,
    Comment,
    Instruction(Option<Name>),
}
#[derive(Debug)]
pub enum Predicate {
    /// A place in the list.
    Nth(usize),
    /// Something that says yes or no, whatever the place.
    Plain(Expr),
    Any(Expr),
}
#[derive(Debug)]
pub struct Step {
    pub axis: Axis,
    pub test: Test,
    pub predicates: Vec<Predicate>,
}
#[derive(Debug)]
pub enum Start {
    Root,
    Here,
    From(Box<Expr>),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Equal,
    Other,
    Less,
    LessOrEqual,
    More,
    MoreOrEqual,
    Plus,
    Minus,
    Times,
    Divided,
    Rest,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variable {
    /// A place in the list of the template.
    Local(usize),
    Global(usize),
}
/// The element of a style sheet that an expression stands in: the number of the document, and
/// the node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub module: u32,
    pub at: u32,
}
#[derive(Debug)]
pub enum Expr {
    Number(f64),
    Text(Rc<str>),
    Variable(Variable),
    Or(Vec<Expr>),
    And(Vec<Expr>),
    Compare(Sign, Box<Expr>, Box<Expr>),
    Math(Sign, Box<Expr>, Box<Expr>),
    Negative(Box<Expr>),
    Union(Vec<Expr>),
    Path(Start, Vec<Step>),
    /// Predicates on all nodes of an expression at once.
    Filter(Box<Expr>, Vec<Predicate>),
    Call(Function, Vec<Expr>, Place),
    /// An error that counts only when somebody asks for the value.
    Wrong(Rc<str>),
}
/// What kind of value comes out, where that is known ahead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Number,
    Text,
    Truth,
    Nodes,
    Open,
}
impl Expr {
    pub fn sort(&self) -> Sort {
        match self {
            Self::Number(_) | Self::Math(..) | Self::Negative(_) => Sort::Number,
            Self::Text(_) => Sort::Text,
            Self::Or(..) | Self::And(..) | Self::Compare(..) => Sort::Truth,
            Self::Union(_) | Self::Path(..) | Self::Filter(..) => Sort::Nodes,
            Self::Call(function, ..) => function.sort(),
            Self::Variable(_) | Self::Wrong(_) => Sort::Open,
        }
    }
    /// Whether the value goes by the place in the list.
    fn has_place(&self) -> bool {
        match self {
            Self::Call(Function::Position | Function::Last, ..) => true,
            Self::Call(_, words, _) => words.iter().any(Self::has_place),
            Self::Compare(_, one, other) | Self::Math(_, one, other) => {
                one.has_place() || other.has_place()
            }
            Self::Negative(one) => one.has_place(),
            Self::Or(all) | Self::And(all) | Self::Union(all) => all.iter().any(Self::has_place),
            Self::Path(Start::From(one), _) | Self::Filter(one, _) => one.has_place(),
            _ => false,
        }
    }
    /// Whether a variable is in it, or a function that a pattern must not have.
    pub fn has(&self, is_it: &dyn Fn(&Expr) -> bool) -> bool {
        let inside = |list: &[Predicate]| {
            list.iter().any(|own| match own {
                Predicate::Nth(_) => false,
                Predicate::Plain(own) | Predicate::Any(own) => own.has(is_it),
            })
        };
        is_it(self)
            || match self {
                Self::Call(_, words, _) => words.iter().any(|word| word.has(is_it)),
                Self::Compare(_, one, other) | Self::Math(_, one, other) => {
                    one.has(is_it) || other.has(is_it)
                }
                Self::Negative(one) => one.has(is_it),
                Self::Or(all) | Self::And(all) | Self::Union(all) => {
                    all.iter().any(|one| one.has(is_it))
                }
                Self::Path(start, steps) => {
                    matches!(start, Start::From(one) if one.has(is_it))
                        || steps.iter().any(|step| inside(&step.predicates))
                }
                Self::Filter(one, list) => one.has(is_it) || inside(list),
                _ => false,
            }
    }
    fn into_predicate(self) -> Predicate {
        let whole = |number: f64| number >= 1.0 && number < 1e9 && number.fract() == 0.0;
        match self {
            Self::Number(number) if whole(number) => Predicate::Nth(number as usize),
            Self::Compare(Sign::Equal, one, other) => match (*one, *other) {
                (Self::Call(Function::Position, ..), Self::Number(number)) if whole(number) => {
                    Predicate::Nth(number as usize)
                }
                (one, other) => Self::Compare(Sign::Equal, one.into(), other.into()).as_plain(),
            },
            other => other.as_plain(),
        }
    }
    fn as_plain(self) -> Predicate {
        let is_plain = !matches!(self.sort(), Sort::Number | Sort::Open) && !self.has_place();
        match is_plain {
            true => Predicate::Plain(self),
            false => Predicate::Any(self),
        }
    }
}

/// What the names in an expression stand for where it is.
pub trait Around {
    /// The namespace of a prefix.
    fn space(&mut self, prefix: &str) -> Option<Word>;
    fn names(&mut self) -> &mut Names;
    fn variable(&mut self, name: Name) -> Option<Variable>;
    fn place(&self) -> Place;
    /// Something that is wrong, but only once it is used.
    fn doubt(&mut self, why: &str);
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Literal(Rc<str>),
    /// A sign, or the name of an operator.
    Sign(&'static str),
    /// A name with its prefix, which can be a test, a function, or an axis.
    Name(Box<str>, Box<str>),
    /// Any name, with a prefix or without one.
    Star(Option<Box<str>>),
    Variable(Box<str>, Box<str>),
}
const SIGNS: [&str; 23] = [
    "::", "..", "//", "<=", ">=", "!=", "(", ")", "[", "]", ".", "@", ",", "/", "|", "+", "-", "=",
    "<", ">", "*", "$", ":",
];
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\n' | '\t' | '\r')
}
/// The pieces of an expression, by section 3.7 of XPath 1.0.
fn pieces(text: &str) -> Result<Vec<Token>, String> {
    let mut out: Vec<Token> = Vec::new();
    let mut rest = text.trim_start_matches(is_space);
    while let Some(first) = rest.chars().next() {
        let after_digit = rest.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
        // Behind something that is worth something, a star multiplies and a name is an operator.
        let is_behind = match out.last() {
            None => false,
            Some(Token::Sign(sign)) => matches!(*sign, ")" | "]" | "." | ".."),
            Some(_) => true,
        };
        if first.is_ascii_digit() || first == '.' && after_digit {
            let whole = rest.bytes().take_while(u8::is_ascii_digit).count();
            let mut end = whole;
            if rest.as_bytes().get(whole) == Some(&b'.') {
                let part = &rest[whole + 1..];
                end += 1 + part.bytes().take_while(u8::is_ascii_digit).count();
            }
            out.push(Token::Number(
                rest[..end]
                    .trim_end_matches('.')
                    .parse()
                    .unwrap_or(f64::NAN),
            ));
            rest = &rest[end..];
        } else if matches!(first, '"' | '\'') {
            let Some((literal, behind)) = rest[1..].split_once(first) else {
                return Err("a quote has no end".into());
            };
            out.push(Token::Literal(literal.into()));
            rest = behind;
        } else if first == '*' && !is_behind {
            out.push(Token::Star(None));
            rest = &rest[1..];
        } else if let Some(sign) = SIGNS.iter().find(|sign| rest.starts_with(**sign)) {
            rest = &rest[sign.len()..];
            if *sign == "$" {
                rest = rest.trim_start_matches(is_space);
                let end = name_length(rest);
                let Some((prefix, local)) = split(&rest[..end]) else {
                    return Err("the name of a variable is missing".into());
                };
                out.push(Token::Variable(prefix.into(), local.into()));
                rest = &rest[end..];
            } else if *sign == ":" {
                return Err("a colon is wrong".into());
            } else {
                out.push(Token::Sign(sign));
            }
        } else {
            let mut end = name_length(rest);
            // The two colons behind an axis are none of a name.
            if let Some(at) = rest[..end].find("::") {
                end = at;
            }
            let name = &rest[..end];
            if let Some(sign) = ["and", "or", "mod", "div"].iter().find(|own| **own == name) {
                if is_behind {
                    out.push(Token::Sign(sign));
                    rest = rest[end..].trim_start_matches(is_space);
                    continue;
                }
            }
            if is_behind {
                return Err(format!("an operator is missing in front of \"{rest}\""));
            }
            if let Some(prefix) = name.strip_suffix(':') {
                if is_simple(prefix) && rest[end..].starts_with('*') {
                    out.push(Token::Star(Some(prefix.into())));
                    rest = rest[end + 1..].trim_start_matches(is_space);
                    continue;
                }
            }
            let Some((prefix, local)) = split(name) else {
                return Err(format!("\"{rest}\" is wrong"));
            };
            out.push(Token::Name(prefix.into(), local.into()));
            rest = &rest[end..];
        }
        rest = rest.trim_start_matches(is_space);
    }
    Ok(out)
}

pub struct Parser<'a> {
    tokens: Vec<Token>,
    at: usize,
    around: &'a mut dyn Around,
    depth: usize,
    /// How many levels the tree of what was read last has.
    levels: usize,
}
/// How many levels a tree may have, since what asks for its value calls itself.
const MOST: usize = 100;
/// Read an expression.
pub fn parse(text: &str, around: &mut dyn Around) -> Result<Expr, Fault> {
    let wrong = |why: String| Fault(format!("the expression \"{text}\" is wrong: {why}"));
    let mut parser = Parser {
        tokens: pieces(text).map_err(wrong)?,
        at: 0,
        around,
        depth: 0,
        levels: 0,
    };
    let expr = parser.either().map_err(wrong)?;
    match parser.tokens.get(parser.at) {
        None => Ok(expr),
        Some(_) => Err(wrong("there is something behind its end".into())),
    }
}
type Result2<T> = Result<T, String>;
impl Parser<'_> {
    fn takes(&mut self, sign: &str) -> bool {
        let is_here = matches!(self.tokens.get(self.at), Some(Token::Sign(own)) if *own == sign);
        self.at += usize::from(is_here);
        is_here
    }
    fn sign(&self, ahead: usize) -> Option<&'static str> {
        match self.tokens.get(self.at + ahead) {
            Some(Token::Sign(sign)) => Some(sign),
            _ => None,
        }
    }
    fn expect(&mut self, sign: &str) -> Result2<()> {
        match self.takes(sign) {
            true => Ok(()),
            false => Err(format!("\"{sign}\" is missing")),
        }
    }
    /// A whole expression, which is one level of what it is in.
    fn either(&mut self) -> Result2<Expr> {
        self.depth += 1;
        let beside = std::mem::take(&mut self.levels);
        let first = self.both()?;
        let expr = if self.sign(0) == Some("or") {
            let mut all = vec![first];
            while self.takes("or") {
                all.push(self.both()?);
            }
            Expr::Or(all)
        } else {
            first
        };
        self.depth -= 1;
        self.levels = beside.max(self.levels + 1);
        self.fits()?;
        Ok(expr)
    }
    fn fits(&self) -> Result2<()> {
        match self.depth.max(self.levels) > MOST {
            true => Err("too much is in each other".into()),
            false => Ok(()),
        }
    }
    fn both(&mut self) -> Result2<Expr> {
        self.fits()?;
        let first = self.levels(0)?;
        if self.sign(0) != Some("and") {
            return Ok(first);
        }
        let mut all = vec![first];
        while self.takes("and") {
            all.push(self.levels(0)?);
        }
        Ok(Expr::And(all))
    }
    /// The operators that go from the left, the loosest first.
    fn levels(&mut self, level: usize) -> Result2<Expr> {
        const LEVELS: [&[(&str, Sign)]; 4] = [
            &[("=", Sign::Equal), ("!=", Sign::Other)],
            &[
                ("<=", Sign::LessOrEqual),
                ("<", Sign::Less),
                (">=", Sign::MoreOrEqual),
                (">", Sign::More),
            ],
            &[("+", Sign::Plus), ("-", Sign::Minus)],
            &[
                ("*", Sign::Times),
                ("div", Sign::Divided),
                ("mod", Sign::Rest),
            ],
        ];
        let Some(signs) = LEVELS.get(level) else {
            return self.negative();
        };
        let beside = std::mem::take(&mut self.levels);
        let mut left = self.levels(level + 1)?;
        while let Some((_, sign)) = signs.iter().find(|(sign, _)| self.takes(sign)) {
            let own = std::mem::take(&mut self.levels);
            let right = self.levels(level + 1)?.into();
            self.levels = own.max(self.levels) + 1;
            self.fits()?;
            left = match level {
                0 | 1 => Expr::Compare(*sign, left.into(), right),
                _ => Expr::Math(*sign, left.into(), right),
            };
        }
        self.levels = beside.max(self.levels);
        Ok(left)
    }
    fn negative(&mut self) -> Result2<Expr> {
        let mut count = 0;
        while self.takes("-") {
            count += 1;
        }
        let expr = self.union()?;
        Ok(match count {
            0 => expr,
            count if count % 2 == 1 => Expr::Negative(expr.into()),
            _ => Expr::Negative(Expr::Negative(expr.into()).into()),
        })
    }
    fn union(&mut self) -> Result2<Expr> {
        let first = self.path()?;
        if self.sign(0) != Some("|") {
            return Ok(first);
        }
        let mut all = vec![first];
        while self.takes("|") {
            all.push(self.path()?);
        }
        match all
            .iter()
            .all(|one| matches!(one.sort(), Sort::Nodes | Sort::Open))
        {
            true => Ok(Expr::Union(all)),
            false => Err("| is only for nodes".into()),
        }
    }
    fn path(&mut self) -> Result2<Expr> {
        let is_step = match self.tokens.get(self.at) {
            Some(Token::Star(_)) => true,
            Some(Token::Sign(sign)) => matches!(*sign, "." | ".." | "@" | "/" | "//"),
            Some(Token::Name(prefix, local)) => {
                let is_type = ["node", "text", "comment", "processing-instruction"];
                let is_type = prefix.is_empty() && is_type.contains(&&**local);
                self.sign(1) != Some("(") || is_type
            }
            _ => false,
        };
        if is_step {
            let mut steps = Vec::new();
            let start = if self.takes("//") {
                steps.push(Self::any_depth());
                Start::Root
            } else if self.takes("/") {
                let goes_on = match self.tokens.get(self.at) {
                    Some(Token::Star(_) | Token::Name(..)) => true,
                    Some(Token::Sign(sign)) => matches!(*sign, "." | ".." | "@"),
                    _ => false,
                };
                if !goes_on {
                    return Ok(Expr::Path(Start::Root, steps));
                }
                Start::Root
            } else {
                Start::Here
            };
            self.steps(&mut steps)?;
            return Ok(Expr::Path(start, steps));
        }
        let expr = self.primary()?;
        let mut list = Vec::new();
        while self.takes("[") {
            list.push(self.predicate()?);
        }
        let is_nodes = matches!(expr.sort(), Sort::Nodes | Sort::Open);
        let goes_on = matches!(self.sign(0), Some("/" | "//"));
        if !is_nodes && (!list.is_empty() || goes_on) {
            return Err("something that is no nodes has a [ or a / behind it".into());
        }
        let expr = match list.is_empty() {
            true => expr,
            false => Expr::Filter(expr.into(), list),
        };
        if !goes_on {
            return Ok(expr);
        }
        let mut steps = Vec::new();
        if self.takes("//") {
            steps.push(Self::any_depth());
        } else {
            self.at += 1;
        }
        self.steps(&mut steps)?;
        Ok(Expr::Path(Start::From(expr.into()), steps))
    }
    fn any_depth() -> Step {
        Step {
            axis: Axis::DescendantOrSelf,
            test: Test::Node,
            predicates: Vec::new(),
        }
    }
    fn steps(&mut self, steps: &mut Vec<Step>) -> Result2<()> {
        loop {
            let mut step = self.step()?;
            let is_plain = |own: &Predicate| matches!(own, Predicate::Plain(_));
            let is_deep = steps.last().is_some_and(|last| {
                last.axis == Axis::DescendantOrSelf
                    && last.test == Test::Node
                    && last.predicates.is_empty()
            });
            // The same nodes in one walk.
            if is_deep && step.axis == Axis::Child && step.predicates.iter().all(is_plain) {
                step.axis = Axis::Descendant;
                steps.pop();
            }
            steps.push(step);
            if self.takes("//") {
                steps.push(Self::any_depth());
            } else if !self.takes("/") {
                return Ok(());
            }
        }
    }
    fn step(&mut self) -> Result2<Step> {
        for (sign, axis) in [(".", Axis::Itself), ("..", Axis::Parent)] {
            if self.takes(sign) {
                return Ok(Step {
                    axis,
                    test: Test::Node,
                    predicates: Vec::new(),
                });
            }
        }
        let mut axis = Axis::Child;
        if self.takes("@") {
            axis = Axis::Attribute;
        } else if self.sign(1) == Some("::") {
            axis = match self.tokens.get(self.at) {
                Some(Token::Name(prefix, name)) if prefix.is_empty() => {
                    Axis::of(name).ok_or_else(|| format!("there is no axis \"{name}\""))?
                }
                _ => return Err("an axis is missing".into()),
            };
            self.at += 2;
        }
        let test = self.test()?;
        let mut predicates = Vec::new();
        while self.takes("[") {
            predicates.push(self.predicate()?);
        }
        Ok(Step {
            axis,
            test,
            predicates,
        })
    }
    fn space(&mut self, prefix: &str) -> Result2<Word> {
        let found = self.around.space(prefix);
        found.ok_or_else(|| format!("the prefix \"{prefix}\" is not declared"))
    }
    fn full_name(&mut self, prefix: &str, local: &str) -> Result2<Name> {
        let space = match prefix {
            "" => EMPTY,
            _ => self.space(prefix)?,
        };
        let names = self.around.names();
        let local = names.word(local);
        Ok(names.name(space, local))
    }
    fn test(&mut self) -> Result2<Test> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        match token {
            Some(Token::Star(None)) => Ok(Test::Any),
            Some(Token::Star(Some(prefix))) => Ok(Test::Space(self.space(&prefix)?)),
            Some(Token::Name(prefix, local)) if self.sign(0) == Some("(") => {
                self.at += 1;
                let test = match (&*prefix, &*local) {
                    ("", "node") => Test::Node,
                    ("", "text") => Test::Text,
                    ("", "comment") => Test::Comment,
                    ("", "processing-instruction") => match self.tokens.get(self.at).cloned() {
                        Some(Token::Literal(name)) => {
                            self.at += 1;
                            Test::Instruction(Some(self.full_name("", &name)?))
                        }
                        _ => Test::Instruction(None),
                    },
                    _ => return Err(format!("\"{local}\" is no kind of nodes")),
                };
                self.expect(")")?;
                Ok(test)
            }
            Some(Token::Name(prefix, local)) => Ok(Test::Name(self.full_name(&prefix, &local)?)),
            _ => Err("the name of a node is missing".into()),
        }
    }
    fn predicate(&mut self) -> Result2<Predicate> {
        let expr = self.either()?;
        self.expect("]")?;
        Ok(expr.into_predicate())
    }
    fn primary(&mut self) -> Result2<Expr> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        match token {
            Some(Token::Number(number)) => Ok(Expr::Number(number)),
            Some(Token::Literal(text)) => Ok(Expr::Text(text)),
            Some(Token::Variable(prefix, local)) => {
                let name = self.full_name(&prefix, &local)?;
                match self.around.variable(name) {
                    Some(variable) => Ok(Expr::Variable(variable)),
                    None => {
                        let why = format!("there is no variable \"{local}\" here");
                        self.around.doubt(&why);
                        Ok(Expr::Wrong(why.into()))
                    }
                }
            }
            Some(Token::Sign("(")) => {
                let expr = self.either()?;
                self.expect(")")?;
                Ok(expr)
            }
            Some(Token::Name(prefix, local)) => {
                self.expect("(")?;
                let mut words = Vec::new();
                if !self.takes(")") {
                    loop {
                        words.push(self.either()?);
                        if !self.takes(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                }
                let space = match &*prefix {
                    "" => EMPTY,
                    prefix => self.space(prefix)?,
                };
                let space = self.around.names().text(space).to_string();
                let Some(function) = Function::of(&space, &local) else {
                    let shown = match &*prefix {
                        "" => local.to_string(),
                        _ => format!("{prefix}:{local}"),
                    };
                    let why = format!("there is no function \"{shown}\"");
                    // One of somebody else can stand where it is not called.
                    if space.is_empty() {
                        self.around.doubt(&why);
                    }
                    return Ok(Expr::Wrong(why.into()));
                };
                function.check(&words, &local)?;
                Ok(Expr::Call(function, words, self.around.place()))
            }
            _ => Err("something is missing".into()),
        }
    }
}
