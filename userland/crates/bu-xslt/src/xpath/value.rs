//! What expressions are worth.
use super::{walk::*, *};
use crate::{
    number,
    run::{Runner, KEPT},
    tree::*,
};
use std::{collections::HashSet, rc::Rc};
pub use walk::{parent, Node};

#[derive(Clone, Debug)]
pub enum Value {
    Number(f64),
    Text(Rc<str>),
    Truth(bool),
    /// In document order, each once.
    Nodes(Rc<Vec<Node>>),
    /// The root of a tree that a variable has made.
    Tree(Node),
}
/// Where an expression is asked for: the node, its place in the list, and how long that is. The
/// last node is the one that the template is at.
#[derive(Clone, Copy, Debug)]
pub struct Here {
    pub node: Node,
    pub position: usize,
    pub size: usize,
    pub current: Node,
}
impl Here {
    pub fn at(node: Node) -> Self {
        Self {
            node,
            position: 1,
            size: 1,
            current: node,
        }
    }
    fn in_list(self, node: Node, position: usize, size: usize) -> Self {
        Self {
            node,
            position,
            size,
            ..self
        }
    }
}

/// The number that a text says, by section 4.4 of XPath 1.0.
pub fn number_of(text: &str) -> f64 {
    let text = text.trim_matches([' ', '\n', '\t', '\r']);
    let digits = text.strip_prefix('-').unwrap_or(text);
    let is_right = digits
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
        && digits.bytes().any(|byte| byte.is_ascii_digit())
        && digits.bytes().filter(|byte| *byte == b'.').count() < 2;
    match is_right {
        true => text.parse().unwrap_or(f64::NAN),
        false => f64::NAN,
    }
}
/// A number as text: without an exponent, and with as many digits as tell it from others.
pub fn text_of(number: f64) -> String {
    if number.is_nan() {
        "NaN".into()
    } else if number.is_infinite() {
        if number > 0.0 {
            "Infinity"
        } else {
            "-Infinity"
        }
        .into()
    } else if number == 0.0 {
        "0".into()
    } else {
        number.to_string()
    }
}
pub fn round(number: f64) -> f64 {
    let below = number.floor();
    if number.is_nan() || number.is_infinite() || below == number {
        number
    } else if number - below >= 0.5 {
        // The sign of what becomes nothing stays.
        if number < 0.0 && below == -1.0 {
            -0.0
        } else {
            below + 1.0
        }
    } else {
        below
    }
}
/// Without space at the ends, and with one space in place of more.
fn single_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text
        .split([' ', '\n', '\t', '\r'])
        .filter(|word| !word.is_empty())
    {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}
fn holds(sign: Sign, one: f64, other: f64) -> bool {
    match sign {
        Sign::Equal => one == other,
        Sign::Other => one != other,
        Sign::Less => one < other,
        Sign::LessOrEqual => one <= other,
        Sign::More => one > other,
        _ => one >= other,
    }
}

impl<'a> Runner<'a> {
    pub fn tree(&self, node: Node) -> &Rc<Tree> {
        match node.tree & KEPT {
            0 => &self.trees[node.tree as usize],
            _ => &self.kept[(node.tree & !KEPT) as usize],
        }
    }
    /// The text of a node.
    pub fn text_at(&self, node: Node) -> &str {
        let tree = self.tree(node);
        match node.space {
            0 => tree.text(node.at),
            _ => self
                .names
                .text(tree.spaces(node.at)[node.space as usize - 1].1),
        }
    }
    fn number_at(&self, node: Node) -> f64 {
        number_of(self.text_at(node))
    }
    /// A text of this length has to fit into the memory that is left.
    pub fn room(&self, size: usize) -> Result<(), Fault> {
        self.meter.take(size)?;
        self.meter.give(size);
        Ok(())
    }

    pub fn value(&mut self, expr: &Expr, here: &Here) -> Result<Value, Fault> {
        self.meter.step()?;
        Ok(match expr {
            Expr::Text(text) => Value::Text(text.clone()),
            Expr::Variable(variable) => self.variable(*variable)?,
            Expr::Wrong(why) => return Err(Fault::new(&**why)),
            Expr::Call(Function::SystemProperty, words, place) => {
                let name = self.text(&words[0], here)?;
                self.property(&name, *place)
            }
            expr => match expr.sort() {
                Sort::Number => Value::Number(self.number(expr, here)?),
                Sort::Truth => Value::Truth(self.truth(expr, here)?),
                Sort::Text => Value::Text(self.text(expr, here)?),
                _ => Value::Nodes(self.nodes(expr, here)?),
            },
        })
    }
    fn variable(&mut self, variable: Variable) -> Result<Value, Fault> {
        match variable {
            Variable::Local(at) => Ok(self.locals[self.base + at].clone()),
            Variable::Global(at) => self.global(at),
        }
    }
    pub fn truth(&mut self, expr: &Expr, here: &Here) -> Result<bool, Fault> {
        self.meter.step()?;
        Ok(match expr {
            Expr::Or(all) => {
                for one in all {
                    if self.truth(one, here)? {
                        return Ok(true);
                    }
                }
                false
            }
            Expr::And(all) => {
                for one in all {
                    if !self.truth(one, here)? {
                        return Ok(false);
                    }
                }
                true
            }
            Expr::Compare(sign, one, other) => self.compare(*sign, one, other, here)?,
            Expr::Call(function, words, place) if function.sort() == Sort::Truth => {
                self.answer(*function, words, *place, here)?
            }
            expr => match expr.sort() {
                Sort::Number => {
                    let number = self.number(expr, here)?;
                    number != 0.0 && !number.is_nan()
                }
                Sort::Text => !self.text(expr, here)?.is_empty(),
                Sort::Nodes => self.first(expr, here)?.is_some(),
                _ => match self.value(expr, here)? {
                    Value::Truth(truth) => truth,
                    Value::Number(number) => number != 0.0 && !number.is_nan(),
                    Value::Text(text) => !text.is_empty(),
                    Value::Nodes(nodes) => !nodes.is_empty(),
                    Value::Tree(_) => true,
                },
            },
        })
    }
    fn answer(
        &mut self,
        function: Function,
        words: &[Expr],
        place: Place,
        here: &Here,
    ) -> Result<bool, Fault> {
        Ok(match function {
            Function::True => true,
            Function::False => false,
            Function::Not => !self.truth(&words[0], here)?,
            Function::Boolean => self.truth(&words[0], here)?,
            Function::Contains => {
                let (whole, part) = (self.text(&words[0], here)?, self.text(&words[1], here)?);
                self.meter.work(whole.len() / 16)?;
                whole.contains(&*part)
            }
            Function::StartsWith => {
                let (whole, part) = (self.text(&words[0], here)?, self.text(&words[1], here)?);
                whole.starts_with(&*part)
            }
            Function::Lang => {
                let wanted = self.text(&words[0], here)?;
                let tree = self.tree(here.node);
                let lang = self.names.known_word("lang");
                let name = lang.and_then(|lang| self.names.known_name(XML_SPACE, lang));
                let mut at = here.node.at;
                let mut found = None;
                while let (Some(name), None) = (name, found) {
                    found = tree.attribute(at, name);
                    at = tree.item(at).parent;
                    if at == NONE {
                        break;
                    }
                }
                found.is_some_and(|found| {
                    let start = found.get(..wanted.len());
                    let is_right = start.is_some_and(|own| own.eq_ignore_ascii_case(&wanted));
                    is_right && matches!(found.as_bytes().get(wanted.len()), None | Some(b'-'))
                })
            }
            _ => {
                let name = self.text(&words[0], here)?;
                self.is_available(function, &name, place)
            }
        })
    }
    fn compare(
        &mut self,
        sign: Sign,
        one: &Expr,
        other: &Expr,
        here: &Here,
    ) -> Result<bool, Fault> {
        let one = self.value(one, here)?;
        let other = self.value(other, here)?;
        let as_nodes = |value: &Value| match value {
            Value::Nodes(nodes) => Some(nodes.clone()),
            Value::Tree(root) => Some(Rc::new(vec![*root])),
            _ => None,
        };
        let is_order = !matches!(sign, Sign::Equal | Sign::Other);
        match (as_nodes(&one), as_nodes(&other)) {
            (Some(one), Some(other)) => self.compare_nodes(sign, &one, &other),
            (Some(nodes), None) => self.compare_with(sign, &nodes, &other, false),
            (None, Some(nodes)) => self.compare_with(sign, &nodes, &one, true),
            _ => {
                let numbers = (self.as_number(&one), self.as_number(&other));
                Ok(match (&one, &other) {
                    _ if is_order => holds(sign, numbers.0, numbers.1),
                    (Value::Truth(_), _) | (_, Value::Truth(_)) => {
                        let truths = (self.as_truth(&one), self.as_truth(&other));
                        (truths.0 == truths.1) == (sign == Sign::Equal)
                    }
                    (Value::Text(one), Value::Text(other)) => {
                        (one == other) == (sign == Sign::Equal)
                    }
                    _ => holds(sign, numbers.0, numbers.1),
                })
            }
        }
    }
    fn as_truth(&self, value: &Value) -> bool {
        match value {
            Value::Truth(truth) => *truth,
            Value::Number(number) => *number != 0.0 && !number.is_nan(),
            Value::Text(text) => !text.is_empty(),
            Value::Nodes(nodes) => !nodes.is_empty(),
            Value::Tree(_) => true,
        }
    }
    pub fn as_number(&self, value: &Value) -> f64 {
        match value {
            Value::Truth(truth) => f64::from(u8::from(*truth)),
            Value::Number(number) => *number,
            Value::Text(text) => number_of(text),
            Value::Nodes(nodes) => nodes.first().map_or(f64::NAN, |node| self.number_at(*node)),
            Value::Tree(root) => self.number_at(*root),
        }
    }
    pub fn as_text(&self, value: &Value) -> Rc<str> {
        match value {
            Value::Truth(truth) => if *truth { "true" } else { "false" }.into(),
            Value::Number(number) => text_of(*number).into(),
            Value::Text(text) => text.clone(),
            Value::Nodes(nodes) => nodes.first().map_or("", |node| self.text_at(*node)).into(),
            Value::Tree(root) => self.text_at(*root).into(),
        }
    }
    /// Whether there are two nodes, one of each list, for which it holds.
    fn compare_nodes(&self, sign: Sign, one: &[Node], other: &[Node]) -> Result<bool, Fault> {
        self.meter.work(one.len() + other.len())?;
        if one.is_empty() || other.is_empty() {
            return Ok(false);
        }
        match sign {
            Sign::Equal if one.len() * other.len() < 32 => Ok(one.iter().any(|one| {
                let text = self.text_at(*one);
                other.iter().any(|other| self.text_at(*other) == text)
            })),
            Sign::Equal => {
                let texts: HashSet<&str> = one.iter().map(|one| self.text_at(*one)).collect();
                Ok(other
                    .iter()
                    .any(|other| texts.contains(self.text_at(*other))))
            }
            Sign::Other => {
                // Only where all are the same there are no two that are not.
                let text = self.text_at(one[0]);
                Ok(one
                    .iter()
                    .chain(other)
                    .any(|own| self.text_at(*own) != text))
            }
            _ => {
                let ends = |list: &[Node]| {
                    let numbers = list.iter().map(|node| self.number_at(*node));
                    let numbers = numbers.filter(|number| !number.is_nan());
                    let start = (f64::INFINITY, f64::NEG_INFINITY, false);
                    numbers.fold(start, |(least, most, _), own| {
                        (least.min(own), most.max(own), true)
                    })
                };
                let (one, other) = (ends(one), ends(other));
                let is_less = matches!(sign, Sign::Less | Sign::LessOrEqual);
                let (own, theirs) = if is_less {
                    (one.0, other.1)
                } else {
                    (one.1, other.0)
                };
                Ok(one.2 && other.2 && holds(sign, own, theirs))
            }
        }
    }
    fn compare_with(
        &self,
        sign: Sign,
        nodes: &[Node],
        value: &Value,
        is_turned: bool,
    ) -> Result<bool, Fault> {
        self.meter.work(nodes.len())?;
        let ordered = |own: f64, theirs: f64| match is_turned {
            true => holds(sign, theirs, own),
            false => holds(sign, own, theirs),
        };
        let is_order = !matches!(sign, Sign::Equal | Sign::Other);
        Ok(match value {
            Value::Truth(truth) => {
                let own = f64::from(u8::from(!nodes.is_empty()));
                ordered(own, f64::from(u8::from(*truth)))
            }
            Value::Text(text) if !is_order => {
                let is_equal = sign == Sign::Equal;
                nodes
                    .iter()
                    .any(|node| (self.text_at(*node) == &**text) == is_equal)
            }
            value => {
                let number = self.as_number(value);
                nodes
                    .iter()
                    .any(|node| ordered(self.number_at(*node), number))
            }
        })
    }
    pub fn number(&mut self, expr: &Expr, here: &Here) -> Result<f64, Fault> {
        self.meter.step()?;
        Ok(match expr {
            Expr::Number(number) => *number,
            Expr::Negative(one) => -self.number(one, here)?,
            Expr::Math(sign, one, other) => {
                let (one, other) = (self.number(one, here)?, self.number(other, here)?);
                match sign {
                    Sign::Plus => one + other,
                    Sign::Minus => one - other,
                    Sign::Times => one * other,
                    Sign::Divided => one / other,
                    _ => one % other,
                }
            }
            Expr::Call(function, words, _) if function.sort() == Sort::Number => match function {
                Function::Position => here.position as f64,
                Function::Last => here.size as f64,
                Function::Count => self.nodes(&words[0], here)?.len() as f64,
                Function::Sum => {
                    let nodes = self.nodes(&words[0], here)?;
                    self.meter.work(nodes.len())?;
                    nodes
                        .iter()
                        .map(|node| self.number_at(*node))
                        .fold(0.0, |sum, own| sum + own)
                }
                Function::Number => match words.first() {
                    Some(word) => self.number(word, here)?,
                    None => self.number_at(here.node),
                },
                Function::StringLength => {
                    let count = |text: &str| match text.is_ascii() {
                        true => text.len(),
                        false => text.chars().count(),
                    };
                    let count = match words.first() {
                        Some(word) => count(&self.text(word, here)?),
                        None => count(self.text_at(here.node)),
                    };
                    self.meter.work(count / 16)?;
                    count as f64
                }
                Function::Floor => self.number(&words[0], here)?.floor(),
                Function::Ceiling => self.number(&words[0], here)?.ceil(),
                _ => round(self.number(&words[0], here)?),
            },
            expr => match expr.sort() {
                Sort::Truth => f64::from(u8::from(self.truth(expr, here)?)),
                Sort::Text => number_of(&self.text(expr, here)?),
                Sort::Nodes => match self.first(expr, here)? {
                    Some(node) => self.number_at(node),
                    None => f64::NAN,
                },
                _ => {
                    let value = self.value(expr, here)?;
                    self.as_number(&value)
                }
            },
        })
    }
    pub fn text(&mut self, expr: &Expr, here: &Here) -> Result<Rc<str>, Fault> {
        if let Expr::Text(text) = expr {
            return Ok(text.clone());
        }
        let mut out = String::new();
        self.write(expr, here, &mut out)?;
        Ok(out.into())
    }
    /// Put a value behind a text.
    pub fn write(&mut self, expr: &Expr, here: &Here, out: &mut String) -> Result<(), Fault> {
        self.meter.step()?;
        match expr {
            Expr::Text(text) => out.push_str(text),
            Expr::Call(function, words, place) if function.sort() == Sort::Text => {
                self.write_call(*function, words, *place, here, out)?;
            }
            expr => match expr.sort() {
                Sort::Number => out.push_str(&text_of(self.number(expr, here)?)),
                Sort::Truth => {
                    out.push_str(if self.truth(expr, here)? {
                        "true"
                    } else {
                        "false"
                    });
                }
                Sort::Nodes => {
                    if let Some(node) = self.first(expr, here)? {
                        self.room(out.len() + self.text_at(node).len())?;
                        out.push_str(self.text_at(node));
                    }
                }
                _ => {
                    let value = self.value(expr, here)?;
                    match &value {
                        Value::Tree(node) => {
                            self.room(out.len() + self.text_at(*node).len())?;
                            out.push_str(self.text_at(*node));
                        }
                        value => {
                            let text = self.as_text(value);
                            self.room(out.len() + text.len())?;
                            out.push_str(&text);
                        }
                    }
                }
            },
        }
        self.meter.work(out.len() / 64)
    }
    fn write_call(
        &mut self,
        function: Function,
        words: &[Expr],
        place: Place,
        here: &Here,
        out: &mut String,
    ) -> Result<(), Fault> {
        match function {
            Function::Concat => {
                for word in words {
                    self.write(word, here, out)?;
                }
            }
            Function::String => match words.first() {
                Some(word) => self.write(word, here, out)?,
                None => out.push_str(self.text_at(here.node)),
            },
            Function::NormalizeSpace => match words.first() {
                Some(word) => out.push_str(&single_spaces(&self.text(word, here)?)),
                None => out.push_str(&single_spaces(self.text_at(here.node))),
            },
            Function::SubstringBefore | Function::SubstringAfter => {
                let (whole, mark) = (self.text(&words[0], here)?, self.text(&words[1], here)?);
                if let Some(at) = whole.find(&*mark) {
                    out.push_str(match function {
                        Function::SubstringBefore => &whole[..at],
                        _ => &whole[at + mark.len()..],
                    });
                }
            }
            Function::Substring => {
                let whole = self.text(&words[0], here)?;
                let first = round(self.number(&words[1], here)?);
                let end = match words.get(2) {
                    Some(count) => first + round(self.number(count, here)?),
                    None => f64::INFINITY,
                };
                if whole.is_ascii() && !first.is_nan() && !end.is_nan() {
                    let length = whole.len() as f64;
                    let from = (first.max(1.0).min(length + 1.0) - 1.0) as usize;
                    let end = (end.max(1.0).min(length + 1.0) - 1.0) as usize;
                    out.push_str(whole.get(from..end).unwrap_or(""));
                } else {
                    let places = whole.chars().zip(1u32..);
                    let is_in = |place: &u32| f64::from(*place) >= first && f64::from(*place) < end;
                    out.extend(places.filter(|(_, place)| is_in(place)).map(|(c, _)| c));
                }
            }
            Function::Translate => {
                let whole = self.text(&words[0], here)?;
                let (from, to) = (self.text(&words[1], here)?, self.text(&words[2], here)?);
                let to: Vec<char> = to.chars().collect();
                if from.is_ascii() && whole.is_ascii() {
                    // Nothing, or what comes in its place, for each byte.
                    let mut table: Vec<Option<char>> = (0..128u8).map(|c| Some(c.into())).collect();
                    for (at, c) in from
                        .bytes()
                        .enumerate()
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                    {
                        table[usize::from(c)] = to.get(at).copied();
                    }
                    out.extend(whole.bytes().filter_map(|c| table[usize::from(c)]));
                } else {
                    let mut table = std::collections::HashMap::new();
                    for (at, c) in from.chars().enumerate() {
                        table.entry(c).or_insert(to.get(at).copied());
                    }
                    out.extend(
                        whole
                            .chars()
                            .filter_map(|c| table.get(&c).copied().unwrap_or(Some(c))),
                    );
                }
            }
            Function::LocalName | Function::Name | Function::NamespaceUri => {
                let node = match words.first() {
                    Some(word) => self.first(word, here)?,
                    None => Some(here.node),
                };
                if let Some(node) = node {
                    self.write_name(function, node, out);
                }
            }
            Function::GenerateId => {
                let node = match words.first() {
                    Some(word) => self.first(word, here)?,
                    None => Some(here.node),
                };
                if let Some(Node { tree, at, space }) = node {
                    let kind = if tree & KEPT == 0 { 'v' } else { 'd' };
                    out.push_str(&format!("{kind}{}n{at}", tree & !KEPT));
                    if space > 0 {
                        out.push_str(&format!("s{space}"));
                    }
                }
            }
            Function::FormatNumber => {
                let number = self.number(&words[0], here)?;
                let pattern = self.text(&words[1], here)?;
                let name = match words.get(2) {
                    Some(name) => {
                        let name = self.text(name, here)?;
                        Some(self.name_at(&name, place)?)
                    }
                    None => None,
                };
                let Some(signs) = self.sheet.decimals.get(&name) else {
                    return Err(Fault::new("there is no xsl:decimal-format of that name"));
                };
                out.push_str(&number::by_pattern(number, &pattern, signs)?);
            }
            Function::UnparsedEntityUri => {
                let name = self.text(&words[0], here)?;
                let tree = self.tree(here.node);
                out.push_str(tree.unparsed.get(&*name).map_or("", |uri| uri));
            }
            _ => out.push_str(match self.value(&words[0], here)? {
                Value::Number(_) => "number",
                Value::Text(_) => "string",
                Value::Truth(_) => "boolean",
                Value::Nodes(_) => "node-set",
                Value::Tree(_) => "RTF",
            }),
        }
        self.room(out.len())
    }
    fn write_name(&self, function: Function, node: Node, out: &mut String) {
        let tree = self.tree(node);
        if node.space > 0 {
            if function != Function::NamespaceUri {
                out.push_str(
                    self.names
                        .text(tree.spaces(node.at)[node.space as usize - 1].0),
                );
            }
            return;
        }
        let item = tree.item(node.at);
        if !matches!(
            item.kind,
            Kind::Element | Kind::Attribute | Kind::Instruction
        ) {
            return;
        }
        let (space, local) = self.names.parts(item.name);
        match function {
            Function::NamespaceUri => out.push_str(self.names.text(space)),
            Function::Name if item.prefix != EMPTY => {
                out.push_str(self.names.text(item.prefix));
                out.push(':');
                out.push_str(self.names.text(local));
            }
            _ => out.push_str(self.names.text(local)),
        }
    }

    pub fn nodes(&mut self, expr: &Expr, here: &Here) -> Result<Rc<Vec<Node>>, Fault> {
        self.meter.step()?;
        Ok(match expr {
            Expr::Path(start, steps) => {
                let mut now = match start {
                    Start::Here => vec![here.node],
                    Start::Root => vec![here.node.beside(0)],
                    Start::From(expr) => match self.nodes(expr, here)? {
                        nodes if steps.is_empty() => return Ok(nodes),
                        nodes => nodes.to_vec(),
                    },
                };
                for step in steps {
                    now = self.step(&now, step, here)?;
                    if now.is_empty() {
                        break;
                    }
                }
                Rc::new(now)
            }
            Expr::Union(all) => {
                let mut nodes = Vec::new();
                for one in all {
                    nodes.extend_from_slice(&self.nodes(one, here)?);
                }
                self.in_order(&mut nodes)?;
                Rc::new(nodes)
            }
            Expr::Filter(expr, list) => {
                let nodes = self.nodes(expr, here)?;
                let (mut nodes, list) = match &list[..] {
                    [Predicate::Nth(place), list @ ..] => {
                        (nodes.get(place - 1).copied().into_iter().collect(), list)
                    }
                    list => (nodes.to_vec(), list),
                };
                for predicate in list {
                    self.filter(&mut nodes, 0, predicate, here)?;
                }
                Rc::new(nodes)
            }
            Expr::Call(function, words, place) => match function {
                Function::Current => Rc::new(vec![here.current]),
                Function::Id => Rc::new(self.by_id(&words[0], here)?),
                Function::Key => self.by_key(words, *place, here)?,
                Function::Document => Rc::new(self.documents_of(words, *place, here)?),
                Function::NodeSet => match self.value(&words[0], here)? {
                    Value::Nodes(nodes) => nodes,
                    Value::Tree(root) => Rc::new(vec![root]),
                    _ => return Err(Fault::new("node-set() needs a tree or nodes")),
                },
                _ => return Err(Fault::new("a value is no nodes")),
            },
            Expr::Variable(variable) => match self.variable(*variable)? {
                Value::Nodes(nodes) => nodes,
                Value::Tree(root) => Rc::new(vec![root]),
                _ => return Err(Fault::new("the value of a variable is no nodes")),
            },
            Expr::Wrong(why) => return Err(Fault::new(&**why)),
            _ => return Err(Fault::new("a value is no nodes")),
        })
    }
    /// The first node in document order.
    fn first(&mut self, expr: &Expr, here: &Here) -> Result<Option<Node>, Fault> {
        if let Expr::Path(Start::Here, steps) = expr {
            match &steps[..] {
                [] => return Ok(Some(here.node)),
                [step] if step.predicates.is_empty() && !step.axis.is_reverse() => {
                    let mut found = None;
                    let tree = self.tree(here.node);
                    let tools = (&self.names, self.meter);
                    walk(
                        tree,
                        tools,
                        here.node,
                        (step.axis, step.test),
                        &mut |node| {
                            found = Some(node);
                            false
                        },
                    )?;
                    return Ok(found);
                }
                _ => (),
            }
        }
        Ok(self.nodes(expr, here)?.first().copied())
    }
    fn in_order(&self, nodes: &mut Vec<Node>) -> Result<(), Fault> {
        self.meter.work(nodes.len())?;
        if !nodes.is_sorted_by(|one, other| one < other) {
            self.meter.work(nodes.len() * 4)?;
            nodes.sort_unstable();
            nodes.dedup();
        }
        Ok(())
    }
    pub fn step(&mut self, from: &[Node], step: &Step, here: &Here) -> Result<Vec<Node>, Fault> {
        let mut out = Vec::new();
        let is_deep = matches!(step.axis, Axis::Descendant | Axis::DescendantOrSelf);
        let is_plain = |own: &Predicate| matches!(own, Predicate::Plain(_));
        let is_once = is_deep && step.predicates.iter().all(is_plain);
        // Where the walk from the last node has ended.
        let mut done: Option<Node> = None;
        for node in from {
            let tree = self.tree(*node).clone();
            if is_once {
                // What is in an element that was walked through is there already.
                if done.is_some_and(|end| end.tree == node.tree && node.at < end.at) {
                    continue;
                }
                done = Some(node.beside(tree.end(node.at)));
            }
            let first = out.len();
            let mut skip = match step.predicates.first() {
                Some(Predicate::Nth(place)) => *place,
                _ => 0,
            };
            let is_nth = skip > 0;
            let tools = (&self.names, self.meter);
            walk(&tree, tools, *node, (step.axis, step.test), &mut |node| {
                if is_nth {
                    skip -= 1;
                    if skip > 0 {
                        return true;
                    }
                }
                out.push(node);
                !is_nth
            })?;
            for predicate in &step.predicates[usize::from(is_nth)..] {
                self.filter(&mut out, first, predicate, here)?;
            }
            if step.axis.is_reverse() {
                out[first..].reverse();
            }
            if out.len() * size_of::<Node>() > 1 << 20 {
                self.room(out.len() * size_of::<Node>())?;
            }
        }
        if from.len() > 1 {
            self.in_order(&mut out)?;
        }
        Ok(out)
    }
    /// Keep the nodes from a place on for which a predicate holds.
    fn filter(
        &mut self,
        nodes: &mut Vec<Node>,
        first: usize,
        predicate: &Predicate,
        here: &Here,
    ) -> Result<(), Fault> {
        let size = nodes.len() - first;
        let mut kept = first;
        for at in first..nodes.len() {
            let node = nodes[at];
            let position = at - first + 1;
            let is_right = match predicate {
                Predicate::Nth(place) => *place == position,
                Predicate::Plain(expr) => self.truth(expr, &here.in_list(node, position, size))?,
                Predicate::Any(expr) => self.is_there(expr, &here.in_list(node, position, size))?,
            };
            if is_right {
                nodes[kept] = node;
                kept += 1;
            }
        }
        nodes.truncate(kept);
        Ok(())
    }
    /// Whether a predicate holds: a number has to be the place.
    pub fn is_there(&mut self, expr: &Expr, here: &Here) -> Result<bool, Fault> {
        if matches!(expr.sort(), Sort::Truth | Sort::Text | Sort::Nodes) {
            return self.truth(expr, here);
        }
        let value = self.value(expr, here)?;
        Ok(match value {
            Value::Number(number) => number == here.position as f64,
            value => self.as_truth(&value),
        })
    }
    fn by_id(&mut self, word: &Expr, here: &Here) -> Result<Vec<Node>, Fault> {
        let value = self.value(word, here)?;
        let texts: Vec<Rc<str>> = match &value {
            Value::Nodes(nodes) => nodes
                .iter()
                .map(|node| self.text_at(*node).into())
                .collect(),
            value => vec![self.as_text(value)],
        };
        let tree = self.tree(here.node);
        let mut out = Vec::new();
        for text in &texts {
            let words = text.split([' ', '\n', '\t', '\r']);
            let found = words.filter_map(|word| tree.ids.get(word));
            out.extend(found.map(|at| here.node.beside(*at)));
            self.meter.work(text.len() / 4 + 1)?;
        }
        self.in_order(&mut out)?;
        Ok(out)
    }
}
