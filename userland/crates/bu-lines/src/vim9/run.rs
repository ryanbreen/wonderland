//! The machine that runs what `compile` made of a script. Its functions call each other without
//! a look at any text.
use super::{
    builtins,
    classes::{Field, First},
    code::{
        Closure, Code, Def, Expr, Found, Goal, Order, Part, Says, State, Step, Target, Try, What,
    },
    scopes::{Entry, Import, Scope},
    types::Type,
    Slot, ALREADY,
};
use crate::{
    functions::{Frame, Function, WHOLE},
    script::{SAID, THROWN},
    startup::Source,
    value::{between, blob, counted, still_wanted, Change, Dict, List, Special, Value},
    Editor, Input, Result,
};
use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    io,
    io::Write,
    rc::Rc,
};
use Value::{Float, Number, Text};

const DEEP: &str = "E132: Function call depth is higher than 'maxfuncdepth'";
const NO_ITEMS: &str = "E1062: Cannot index a Number";
pub(super) const DIVIDED: &str = "E1154: Divide by zero";

/// What comes after a command.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Flow {
    Next,
    Break,
    Continue,
    Return,
}

/// All that a function has while it runs. It waits here while the editor does a part of a
/// command.
#[derive(Debug, Default)]
pub(crate) struct Held {
    stack: Vec<Value>,
    base: usize,
    cells: Vec<Slot>,
    cell_base: usize,
    outer: Option<Rc<[Slot]>>,
    given: Option<Value>,
    /// What :defer keeps, whether that was in the sandbox, and where that of this function
    /// starts.
    deferred: Vec<(Value, Vec<Value>, bool)>,
    deferred_base: usize,
    pub scope: Rc<Scope>,
    /// Whether a command of a script runs, and not one of a function.
    pub loose: bool,
    /// The text of that command.
    pub said: Vec<u8>,
    /// Whether :echoerr said something, and whether the value that a function gives is wrong.
    failed: bool,
}
/// The commands that a modifier is in front of, and what came of them.
#[derive(Debug)]
pub(crate) struct Parked {
    held: Held,
    steps: Rc<Vec<Step>>,
    flow: Option<Flow>,
}

pub(super) struct Machine<'a> {
    pub editor: &'a mut Editor,
    pub out: &'a mut dyn Write,
    pub own: Held,
}

/// A place whose value a command reads and then writes.
enum Place {
    Local(usize),
    Slot(Slot),
    Named(Vec<u8>),
    Older(Vec<u8>),
    Item(Rc<List>, usize),
    Byte(Rc<crate::value::Blob>, usize),
    Key(Rc<Dict>, Vec<u8>),
    Field(Rc<super::Object>, usize),
    /// One whose type only the object tells.
    Checked(Rc<super::Object>, usize),
    Nowhere,
}

/// What the turns of loops and the calls do now and then.
#[cold]
#[inline(never)]
fn looks() -> Result<()> {
    crate::cycles::tidy();
    still_wanted()
}
/// Whether other values, or an object with a text of its own, can be in it.
fn holds(value: &&Value) -> bool {
    value.holds()
}
fn shown(text: &[u8]) -> String {
    String::from_utf8_lossy(text).into_owned()
}

/// The sum, the product, and the like of two numbers.
fn worked(sign: u8, a: i64, b: i64) -> Result<i64> {
    Ok(match (sign, b) {
        (b'+', _) => a.wrapping_add(b),
        (b'-', _) => a.wrapping_sub(b),
        (b'*', _) => a.wrapping_mul(b),
        (b'/' | b'%', 0) => return Err(DIVIDED),
        (b'/', -1) => a.saturating_neg(),
        (b'/', _) => a.wrapping_div(b),
        (b'%', _) => a.wrapping_rem(b),
        (_, ..0) => return Err("E1283: Bitshift amount must be a positive number"),
        (_, 64..) => 0,
        (b'<', _) => ((a as u64) << b) as i64,
        _ => ((a as u64) >> b) as i64,
    })
}
/// The place of an item: one below 0 counts from the end.
fn at(n: i64, length: usize) -> Option<usize> {
    let at = usize::try_from(counted(n, length)).ok();
    at.filter(|&at| at < length)
}
/// A constant that a script can change, such as a blob, is another one each time.
fn again(value: &Value) -> Value {
    match value {
        Number(n) => Number(*n),
        Value::List(_) | Value::Dict(_) | Value::Blob(_) => value.fresh(),
        value => value.clone(),
    }
}

impl<'a> Machine<'a> {
    pub fn new(editor: &'a mut Editor, out: &'a mut dyn Write, own: Held) -> Self {
        Self { editor, out, own }
    }
    /// One for the commands of a script.
    pub fn loose(editor: &'a mut Editor, out: &'a mut dyn Write, scope: &Rc<Scope>) -> Self {
        let own = Held {
            loose: true,
            scope: scope.clone(),
            ..editor.nine.spare.pop().unwrap_or_default()
        };
        Self::new(editor, out, own)
    }
    fn fail<T>(&mut self, text: impl Into<String>) -> Result<T> {
        self.editor.detail = text.into().into_bytes();
        Err(WHOLE)
    }
    fn blame<T>(&mut self, about: &[u8], error: &'static str) -> Result<T> {
        self.editor.detail = about.to_vec();
        Err(error)
    }
    /// The number that a value is, and nothing else.
    fn number_of(&mut self, value: &Value) -> Result<i64> {
        match value {
            Number(n) => Ok(*n),
            Text(text) => {
                let text = shown(text);
                self.fail(format!("E1030: Using a String as a Number: \"{text}\""))
            }
            Value::Special(special) if special.is_truth() => Err("E1138: Using a Bool as a Number"),
            Value::Special(_) => Err("E611: Using a Special as a Number"),
            Value::Class(Some(class)) => self.no_value(class),
            Value::Object(Some(object)) if object.class.is_enum() => {
                let name = shown(&object.class.name);
                self.fail(format!("E1424: Using an Enum \"{name}\" as a Number"))
            }
            other => other.number(),
        }
    }

    /// The number that a sign is in front of.
    fn signed(&mut self, value: &Value) -> Result<i64> {
        if self.own.loose {
            return self.number_of(value);
        }
        self.fail(super::expressions::mismatch(
            &Type::Number,
            &Type::of(value),
            0,
        ))
    }
    fn local(&self, at: usize) -> &Value {
        &self.own.stack[self.own.base + at]
    }
    fn cell(&self, at: usize) -> &Slot {
        &self.own.cells[self.own.cell_base + at]
    }
    /// A variable of the function around this one.
    fn outer(&self, at: usize) -> &Slot {
        match &self.own.outer {
            Some(outer) => &outer[at],
            None => unreachable!("only a closure has variables around it"),
        }
    }
    /// Look at a value without a copy of it where it has a place.
    fn look<T>(&mut self, code: &Expr, see: impl FnOnce(&Value) -> T) -> Result<T> {
        Ok(match code {
            Expr::Local(at) => see(self.local(*at)),
            Expr::Value(value) => see(value),
            Expr::Cell(at) => see(&self.cell(*at).borrow()),
            Expr::Outer(at) => see(&self.outer(*at).borrow()),
            Expr::Shared(slot) => match &*slot.borrow() {
                Value::Alias(_) => return self.gone(),
                value => see(value),
            },
            code => see(&self.value(code)?),
        })
    }
    fn number(&mut self, code: &Expr) -> Result<i64> {
        match code {
            Expr::Value(Number(n)) => return Ok(*n),
            Expr::Local(at) => {
                if let Number(n) = self.local(*at) {
                    return Ok(*n);
                }
            }
            Expr::Math(sign, pair) => {
                let (a, b) = (self.number(&pair.0)?, self.number(&pair.1)?);
                return worked(*sign, a, b);
            }
            Expr::Length(of) => return self.length(of),
            _ => {}
        }
        match self.value(code)? {
            Number(n) => Ok(n),
            value => self.number_of(&value),
        }
    }
    pub fn is_true(&mut self, code: &Expr) -> Result<bool> {
        Ok(match code {
            Expr::Compare(order, pair) => {
                let (a, b) = (self.number(&pair.0)?, self.number(&pair.1)?);
                order.holds(a.cmp(&b))
            }
            Expr::And(pair) => self.is_true(&pair.0)? && self.is_true(&pair.1)?,
            Expr::Or(pair) => self.is_true(&pair.0)? || self.is_true(&pair.1)?,
            Expr::Not(of) => !self.is_true(of)?,
            Expr::Truth(of) if matches!(**of, Expr::Compare(..) | Expr::And(_) | Expr::Or(_)) => {
                self.is_true(of)?
            }
            Expr::Truth(of) => {
                let value = self.value(of)?;
                match &value {
                    Value::Object(Some(_)) => self.number_of(&value)? != 0,
                    value => value.truth()?,
                }
            }
            Expr::Something(of) => self.look(of, |value| match value {
                // Measured: ! makes true of any object.
                Value::Object(_) => false,
                value => value.is_something(),
            })?,
            Expr::IsNull(wanted, of) => match **of {
                Expr::Value(Value::Special(Special::Null)) => *wanted,
                _ => self.look(of, Value::is_null)? == *wanted,
            },
            Expr::TextCompare(order, folds, pair) => {
                return self.texts_compared(*order, *folds, pair)
            }
            Expr::AnyCompare(order, folds, pair) => {
                if let (Order::Equal | Order::Differs, Expr::Value(Value::Object(None))) =
                    (order, &pair.1)
                {
                    let there = |value: &Value| match value {
                        Value::Object(object) => Some(object.is_some()),
                        _ => None,
                    };
                    // Only one that has a place, so that nothing runs twice.
                    if let Expr::Local(_) | Expr::Cell(_) | Expr::Outer(_) = pair.0 {
                        if let Some(there) = self.look(&pair.0, there)? {
                            return Ok(there == (*order == Order::Differs));
                        }
                    }
                }
                let (a, b) = (self.value(&pair.0)?, self.value(&pair.1)?);
                self.compared(&a, *order, *folds, &b)?
            }
            code => {
                let value = self.value(code)?;
                value.truth()?
            }
        })
    }
    fn texts_compared(&mut self, order: Order, folds: bool, pair: &(Expr, Expr)) -> Result<bool> {
        let (a, b) = (self.value(&pair.0)?, self.value(&pair.1)?);
        let (Text(one), Text(two)) = (&a, &b) else {
            return self.compared(&a, order, folds, &b);
        };
        Ok(match order {
            Order::Matches | Order::MatchesNot => {
                self.editor.matches(one, two, folds)? == (order == Order::Matches)
            }
            // Texts are not kept twice, so that no two are the same one.
            Order::Is => false,
            Order::IsNot => true,
            order if folds => {
                order.holds(crate::value::folded(one).cmp(&crate::value::folded(two)))
            }
            order => order.holds(one.cmp(two)),
        })
    }
    fn compared(&mut self, a: &Value, order: Order, folds: bool, b: &Value) -> Result<bool> {
        use Order::*;
        let null = |value: &Value| matches!(value, Value::Special(Special::Null | Special::None));
        let (equal, wants) = (
            matches!(order, Equal | Differs | Is | IsNot),
            matches!(order, Equal | Is | Matches),
        );
        let loose = self.own.loose;
        let kinds = |a: &Value, b: &Value| {
            let short = |value: &Value| value.kind_name();
            format!("E1072: Cannot compare {} with {}", short(a), short(b))
        };
        if let Is | IsNot = order {
            let (jobs, channels) = (
                matches!((a, b), (Value::Job(_), Value::Job(_))),
                matches!((a, b), (Value::Channel(_), Value::Channel(_))),
            );
            if jobs || channels {
                return self.fail(kinds(a, b));
            }
            // Measured: where it is not in a function, nothing else is null itself.
            if loose && null(a) != null(b) {
                return Ok(!wants);
            }
        }
        if equal && null(a) != null(b) {
            return Ok((if null(a) { b } else { a }).is_null() == wants);
        }
        if let (Value::Object(_), Value::Object(_), false) = (a, b, equal) {
            return Err("E1153: Invalid operation for object");
        }
        if let Matches | MatchesNot = order {
            let (one, two) = match (a, b) {
                (Text(one), Text(two)) => (one, two),
                (Text(_), two) if null(two) => return Ok(!wants),
                (Value::Dict(_) | Value::Function(_), _) if a.kind() == b.kind() || null(b) => {
                    return a.compare(b"<", b, folds);
                }
                _ if null(b) && matches!(a, Value::List(_)) => return a.compare(b"<", b, folds),
                _ => return self.fail(kinds(a, b)),
            };
            return Ok(self.editor.matches(one, two, folds)? == wants);
        }
        if let (Number(_) | Float(_), true, false) = (a, null(b), equal) {
            return Err(match a {
                Number(_) => "E611: Using a Special as a Number",
                _ => "E907: Using a special value as a Float",
            });
        }
        let fits = match (a, b) {
            (Number(_) | Float(_), Number(_) | Float(_)) | (Text(_), Text(_)) => true,
            _ if null(a) != null(b) => {
                !matches!((a, b), (Value::Special(x), Value::Special(y)) if x.is_truth() || y.is_truth())
            }
            _ => {
                a.kind() == b.kind() && (equal || matches!(a, Value::Dict(_) | Value::Function(_)))
            }
        };
        if !fits {
            if let (false, Number(_), Text(text)) | (false, Text(text), Number(_)) = (loose, a, b) {
                let text = shown(text);
                return self.fail(format!("E1030: Using a String as a Number: \"{text}\""));
            }
            return match order {
                // Those of a function can have any type, and then two that differ are not one.
                Is | IsNot if !loose => Ok(!wants),
                _ => self.fail(kinds(a, b)),
            };
        }
        if let Is | IsNot = order {
            if loose
                && matches!(a, Number(_) | Float(_) | Value::Special(_))
                && a.kind() == b.kind()
            {
                let (sign, kind) = (order.sign(), a.kind_name());
                return self.fail(format!("E1037: Cannot use \"{sign}\" with {kind}"));
            }
            let none = a.kind() == b.kind() && a.is_null() && b.is_null();
            let same = none || !matches!(a, Text(_)) && a.kind() == b.kind() && a.is(b, folds)?;
            return Ok(same == wants);
        }
        a.compare(order.sign().as_bytes(), b, folds)
    }
    fn math(&mut self, sign: u8, a: &Value, b: &Value) -> Result<Value> {
        if let (Number(a), Number(b)) = (a, b) {
            return worked(sign, *a, *b).map(Number);
        }
        if let b'<' | b'>' = sign {
            return Err("E1282: Bitshift operands must be numbers");
        }
        if let Value::Class(Some(class)) = if let Value::Class(_) = a { a } else { b } {
            return self.no_value(class);
        }
        let joins = matches!(
            (a, b),
            (Value::List(_), Value::List(_)) | (Value::Blob(_), Value::Blob(_))
        );
        if !(joins && sign == b'+') {
            for one in [a, b] {
                if !matches!(one, Float(_)) {
                    self.number_of(one)?;
                }
            }
        }
        a.with(sign, b)
    }
    /// A class is no value of its own.
    fn no_value<T>(&mut self, class: &super::Class) -> Result<T> {
        let name = shown(&class.name);
        self.fail(match class.is_enum() {
            true => format!("E1421: Enum \"{name}\" cannot be used as a value"),
            false => format!("E1405: Class \"{name}\" cannot be used as a value"),
        })
    }
    /// What an object says for len(), empty(), or string(), if its class has such a method.
    fn says(&mut self, value: &Value, name: &[u8]) -> Result<Option<Value>> {
        let Value::Object(Some(object)) = value else {
            return Ok(None);
        };
        let Some((_, method)) = object.class.method(name) else {
            return Ok(None);
        };
        let given = Given::Values(Vec::new());
        self.call_def(&method.def, None, Some(value.clone()), given)
            .map(Some)
    }
    /// Ask the objects in a value for their texts, before it is written. One list can be in
    /// another many times, and in itself: each is looked through once.
    fn ask_texts(&mut self, value: &Value) -> Result<()> {
        let mut seen = HashSet::new();
        let mut next = VecDeque::from([value.clone()]);
        while let Some(value) = next.pop_front() {
            self.goes_on()?;
            if value.place().is_none_or(|place| !seen.insert(place)) {
                continue;
            }
            match &value {
                Value::List(list) => next.extend(list.items.borrow().iter().filter(holds).cloned()),
                Value::Dict(dict) => {
                    next.extend(dict.items.borrow().values().filter(holds).cloned());
                }
                Value::Object(Some(object)) => {
                    if let Some(said) = self.says(&value, b"string")? {
                        let (place, text) = (Rc::as_ptr(object), said.text()?);
                        super::TEXTS.with_borrow_mut(|texts| texts.insert(place, text));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    /// Write a value whose objects can have texts of their own.
    fn written<T>(
        &mut self,
        value: &Value,
        write: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if !self.editor.nine.texts || !matches!(value, Value::List(_) | Value::Dict(_)) {
            return write(self);
        }
        // The text of an object can have that of another value in it.
        let before = super::TEXTS.take();
        let result = self.ask_texts(value).and_then(|()| write(self));
        super::TEXTS.set(before);
        result
    }
    /// The text of a value in a text.
    fn text_of(&mut self, value: &Value, fills: bool) -> Result<Vec<u8>> {
        match value {
            Value::Class(Some(class)) => self.no_value(class),
            Value::Object(Some(object)) if object.class.is_enum() && self.own.loose => {
                let name = shown(&object.class.name);
                self.fail(format!("E1425: Using an Enum \"{name}\" as a String"))
            }
            Text(text) => Ok(text.clone()),
            Value::List(_) | Value::Dict(_) if fills => value.echoed(),
            Value::Dict(_) | Value::Blob(_) if !self.own.loose => value.echoed(),
            Value::List(_) | Value::Function(_) if !self.own.loose => {
                let kind = value.kind_name();
                self.fail(format!("E1105: Cannot convert {kind} to string"))
            }
            value => value.text(),
        }
    }
    fn length(&mut self, of: &Expr) -> Result<i64> {
        let count = self.look(of, |value| match value {
            Text(text) => Some(text.len()),
            Value::List(list) => Some(list.items.borrow().len()),
            Value::Dict(dict) => Some(dict.items.borrow().len()),
            Value::Blob(bytes) => Some(bytes.items.borrow().len()),
            Number(n) => Some(n.to_string().len()),
            _ => None,
        })?;
        if count.is_none() {
            let value = self.value(of)?;
            if let Value::Object(_) = value {
                return self
                    .says(&value, b"len")?
                    .map_or(Ok(0), |said| said.number());
            }
        }
        count
            .map(|n| n as i64)
            .ok_or("E701: Invalid type for len()")
    }
    /// A variable of a script is wanted that was read again since the function was made. There
    /// is `Value::Alias` in its place, which no variable has.
    #[cold]
    fn gone<T>(&mut self) -> Result<T> {
        let function = self.editor.sources.iter().rev().find(|one| one.function);
        let name = function.map_or(String::new(), |one| shown(&one.name));
        self.fail(format!(
            "E1149: Script variable is invalid after reload in function {name}"
        ))
    }
    fn all(&mut self, codes: &[Expr]) -> Result<Vec<Value>> {
        codes.iter().map(|code| self.value(code)).collect()
    }

    pub fn value(&mut self, code: &Expr) -> Result<Value> {
        Ok(match code {
            Expr::Value(value) => again(value),
            Expr::Local(at) => self.local(*at).clone(),
            Expr::Cell(at) => self.cell(*at).borrow().clone(),
            Expr::Outer(at) => self.outer(*at).borrow().clone(),
            Expr::Shared(slot) => match &*slot.borrow() {
                Value::Alias(_) => return self.gone(),
                value => value.clone(),
            },
            Expr::Math(..) | Expr::Length(_) => Number(self.number(code)?),
            Expr::Compare(..)
            | Expr::TextCompare(..)
            | Expr::AnyCompare(..)
            | Expr::IsNull(..)
            | Expr::And(_)
            | Expr::Or(_)
            | Expr::Not(_)
            | Expr::Something(_)
            | Expr::Truth(_) => Value::from_truth(self.is_true(code)?),
            Expr::AnyMath(sign, pair) => {
                let a = self.value(&pair.0)?;
                if self.own.loose
                    && !matches!(
                        (&a, sign),
                        (Float(_), _) | (Value::List(_) | Value::Blob(_), b'+') | (_, b'<' | b'>')
                    )
                {
                    // What is wrong with the first one is said first.
                    self.number_of(&a)?;
                }
                let b = self.value(&pair.1)?;
                self.math(*sign, &a, &b)?
            }
            Expr::Join(parts) => {
                let mut text: Vec<u8> = Vec::new();
                for part in parts {
                    match part {
                        Expr::Value(Text(part)) => text.extend(part),
                        Expr::Local(at) => match self.local(*at) {
                            Text(part) => {
                                crate::value::fits(text.len().saturating_add(part.len()))?;
                                let part = &self.own.stack[self.own.base + at];
                                if let Text(part) = part {
                                    text.extend(part);
                                }
                            }
                            Number(n) => text.extend(n.to_string().bytes()),
                            value => {
                                let value = value.clone();
                                text.extend(self.text_of(&value, false)?);
                            }
                        },
                        part => {
                            let value = self.value(part)?;
                            let more = match value {
                                Text(more) => more,
                                value => self.text_of(&value, false)?,
                            };
                            crate::value::fits(text.len().saturating_add(more.len()))?;
                            if text.is_empty() {
                                text = more;
                            } else {
                                text.extend(more);
                            }
                        }
                    }
                }
                Text(text)
            }
            Expr::Text(of) => match self.value(of)? {
                Text(text) => Text(text),
                Value::Blob(_) if !self.own.loose => {
                    return Err("E1105: Cannot convert blob to string");
                }
                value => Text(self.text_of(&value, true)?),
            },
            Expr::Minus(of) => match self.value(of)? {
                Number(n) => Number(n.wrapping_neg()),
                Float(x) => Float(-x),
                value => Number(self.signed(&value)?.wrapping_neg()),
            },
            Expr::Plus(of) => match self.value(of)? {
                value @ (Number(_) | Float(_)) => value,
                value => Number(self.signed(&value)?),
            },
            Expr::Either(parts) => match self.is_true(&parts.0)? {
                true => self.value(&parts.1)?,
                false => self.value(&parts.2)?,
            },
            Expr::Falsy(pair) => {
                let value = self.value(&pair.0)?;
                match value.is_something() {
                    true => value,
                    false => self.value(&pair.1)?,
                }
            }
            Expr::List(items, kind) => {
                let list = match Value::from(self.all(items)?) {
                    Value::List(list) => list,
                    other => return Ok(other),
                };
                if let Some(kind) = kind {
                    list.declare(kind);
                }
                Value::List(list)
            }
            Expr::Dict(items, kind) => {
                let mut all = std::collections::BTreeMap::new();
                for (key, item) in items {
                    let key = match self.value(key)? {
                        Text(key) => key,
                        key => self.text_of(&key, false)?,
                    };
                    let item = self.value(item)?;
                    if all.contains_key(&key) {
                        let key = shown(&key);
                        return self.fail(format!("E721: Duplicate key in Dictionary: \"{key}\""));
                    }
                    all.insert(key, item);
                }
                let dict = Dict::new(all);
                if let Some(kind) = kind {
                    dict.declare(kind);
                }
                Value::Dict(dict)
            }
            Expr::Item(pair) => self.item(&pair.0, &pair.1)?,
            Expr::Items(parts) => {
                let value = self.value(&parts.0)?;
                match value {
                    Value::Dict(_) => return Err("E719: Cannot slice a Dictionary"),
                    Number(_) => return Err(NO_ITEMS),
                    _ => self.has_items(&value)?,
                }
                let from = parts.1.as_ref().map_or(Ok(0), |code| self.number(code))?;
                let to = parts.2.as_ref().map_or(Ok(-1), |code| self.number(code))?;
                match &value {
                    Value::List(list) => {
                        let items = list.items.borrow();
                        // Measured: a part of a list is a new one, which can take anything.
                        Value::from(items[between(from, to, items.len())].to_vec())
                    }
                    Value::Blob(bytes) => {
                        let bytes = bytes.items.borrow();
                        blob(bytes[between(from, to, bytes.len())].to_vec())
                    }
                    Text(text) if text.is_ascii() => {
                        Text(text[between(from, to, text.len())].into())
                    }
                    Text(text) => {
                        let starts = crate::texts::starts(text, true);
                        let part = between(from, to, starts.len() - 1);
                        Text(text[starts[part.start]..starts[part.end]].into())
                    }
                    _ => return Err(NO_ITEMS),
                }
            }
            Expr::Member(of, name) | Expr::NamedField(of, name) => {
                let known = matches!(code, Expr::Member(..));
                match self.value(of)? {
                    Value::Dict(dict) => {
                        let item = dict.items.borrow().get(name).cloned();
                        match item {
                            Some(item) => item,
                            None => return self.no_key(name),
                        }
                    }
                    value => return self.named_field(&value, name, known),
                }
            }
            Expr::Field(of, place, _) => {
                let object = match of.as_ref() {
                    Expr::Local(at) => match self.local(*at) {
                        Value::Object(Some(object)) => {
                            return Ok(object.fields.borrow()[*place].clone());
                        }
                        value => value.clone(),
                    },
                    of => self.value(of)?,
                };
                let object = self.object(object)?;
                let value = object.fields.borrow()[*place].clone();
                value
            }
            Expr::Named(name) => self.named(name)?,
            Expr::Older(name) => self.older(name)?,
            Expr::Call(def, given) => self.call_def(def, None, None, Given::Codes(given))?,
            Expr::Fixed(def, object, given) => {
                let object = self.value(object)?;
                self.call_def(def, None, Some(object), Given::Codes(given))?
            }
            Expr::Method(object, place, given) => {
                let object = self.value(object)?;
                let object = self.object(object)?;
                let def = object.class.methods.borrow()[*place].def.clone();
                let object = Value::Object(Some(object));
                self.call_def(&def, None, Some(object), Given::Codes(given))?
            }
            Expr::NamedMethod(of, name, given) => {
                let value = self.value(of)?;
                let given = self.all(given)?;
                self.call_member(value, name, given)?
            }
            Expr::New(class, maker, given) => self.made(class, maker.as_ref(), given)?,
            Expr::Bound(object, place) => {
                let object = self.value(object)?;
                let object = self.object(object)?;
                let def = object.class.methods.borrow()[*place].def.clone();
                let object = Some(Value::Object(Some(object)));
                super::new_def(self.editor, &def, Rc::default(), object)
            }
            Expr::Builtin(name, found, given) => return self.builtin(name, *found, given),
            Expr::CallNamed(name, given) => {
                let given = self.all(given)?;
                self.called(name, given)?
            }
            Expr::CallValue(callee, given) => {
                let callee = self.value(callee)?;
                match &callee {
                    Value::Function(callee) if callee.given.is_empty() && !callee.boxed => {
                        let nine = callee.function.as_ref().and_then(super::closure_of);
                        if let Some(closure) = nine {
                            let closure = closure.clone();
                            let given = Given::Checked(given);
                            let this = closure.this.clone();
                            return self.call_def(&closure.def, Some(&closure), this, given);
                        }
                        if callee.name.is_empty() {
                            return self.fail("E117: Unknown function: [unknown]");
                        }
                    }
                    Value::Function(_) | Text(_) => {}
                    other => {
                        let kind = other.kind_name();
                        return self.fail(format!("E1085: Not a callable type: {kind}"));
                    }
                }
                let given = self.all(given)?;
                self.call_other(&callee, given)?
            }
            Expr::Closure(def, outer) => {
                let outer: Vec<Slot> = outer.iter().map(|code| self.slot(code)).collect();
                for slot in &outer {
                    crate::cycles::know_slot(slot);
                }
                super::new_def(self.editor, def, outer.into(), None)
            }
            Expr::Function(def) => super::named_def(self.editor, def),
            Expr::Check(of, kind, argument) => {
                let value = self.value(of)?;
                self.checked(value, kind, *argument)?
            }
            Expr::Marked(of, kind) => {
                let value = self.value(of)?;
                kind.mark(&value);
                value
            }
            Expr::Kept(of) => {
                let value = self.value(of)?;
                value.lock(true, 100)?;
                value
            }
            Expr::There(import, name) => self.called_there(import, name)?,
            Expr::Fail(error, about) => return self.blame(about, error),
        })
    }
    /// Call what is no function of this language. One is map(), which has to know the type.
    #[inline(never)]
    fn call_other(&mut self, callee: &Value, given: Vec<Value>) -> Result<Value> {
        self.editor.nine.maps = builtins::item_of_called(callee, &given);
        let value = self.outside(|editor, out| editor.call_value(callee, given, out));
        self.editor.nine.maps = None;
        value
    }
    /// A function of a script that is read now.
    fn called_there(&mut self, import: &Import, name: &[u8]) -> Result<Value> {
        let entry = self.outside(|editor, out| editor.exported_by(import, name, out));
        let known = match &entry {
            Ok(entry) => Some(entry.clone()),
            Err(_) => {
                let script = self.editor.nine.scripts.get(&import.script.get());
                script.and_then(|scope| scope.names.borrow().get(name).cloned())
            }
        };
        match (known, entry) {
            // Measured: whether the script exports a function is not asked.
            (Some(Entry::Function(def)), _) => Ok(super::named_def(self.editor, &def)),
            (Some(Entry::Var(var)), Ok(_)) => Ok(var.slot.borrow().clone()),
            (_, Err(error)) if !self.editor.detail.starts_with(b"E104") => Err(error),
            _ => {
                let name = String::from_utf8_lossy(name).into_owned();
                self.fail(format!("E117: Unknown function: <SNR>_{name}"))
            }
        }
    }
    /// The place of a variable that a function in this one uses.
    fn slot(&self, code: &Expr) -> Slot {
        match code {
            Expr::Cell(at) => self.cell(*at).clone(),
            Expr::Outer(at) => self.outer(*at).clone(),
            // This is made again with a place of its own for it.
            _ => Rc::new(RefCell::new(Number(0))),
        }
    }
    /// Fail unless a value has the type that is wanted.
    pub fn checked(&mut self, value: Value, kind: &Type, argument: u8) -> Result<Value> {
        if let (Type::Bool, Number(n @ (0 | 1))) = (kind, &value) {
            return Ok(Value::from_truth(*n == 1));
        }
        if !kind.admits(&value) {
            let have = Type::exactly(&value);
            return self.fail(super::expressions::mismatch(kind, &have, argument));
        }
        Ok(value)
    }
    /// Run a part of the editor that can call functions of a script again.
    fn outside<T>(
        &mut self,
        run: impl FnOnce(&mut Editor, &mut dyn Write) -> Result<T>,
    ) -> Result<T> {
        let gave_up = std::mem::take(&mut self.editor.gave_up);
        let result = run(self.editor, self.out);
        let failed = std::mem::replace(&mut self.editor.gave_up, gave_up);
        if failed && self.editor.nine.broken.replace(false) {
            // One of this language had an error, which ends this one too.
            return result.and(Err(ALREADY));
        }
        result
    }
    fn called(&mut self, name: &[u8], given: Vec<Value>) -> Result<Value> {
        let plain = name.strip_prefix(b"g:").unwrap_or(name);
        if self.editor.hides_function(name) {
            return self.blame(name, "E117: Unknown function:");
        }
        if let Some(function) = self.editor.functions.get(plain) {
            if let Some(closure) = super::closure_of(function).cloned() {
                let given = Given::Values(given);
                return self.call_def(&closure.def, Some(&closure), None, given);
            }
        }
        self.outside(|editor, out| editor.call_named(name, given, out))
    }
    /// Call an item of a dictionary, or a method of an object, by its name.
    fn call_member(&mut self, value: Value, name: &[u8], given: Vec<Value>) -> Result<Value> {
        let object = match value {
            Value::Dict(dict) => {
                let item = dict.items.borrow().get(name).cloned();
                let Some(item) = item else {
                    return self.no_key(name);
                };
                let Value::Function(callee) = item else {
                    return Err("E718: Funcref required");
                };
                return self.outside(|editor, out| editor.call(&callee, given, Some(dict), out));
            }
            Value::Object(Some(object)) => object,
            value => return self.named_field(&value, name, false),
        };
        if let Some((_, method)) = object.class.method(name) {
            if name.starts_with(b"_") {
                let name = shown(name);
                return self.fail(format!("E1366: Cannot access protected method: {name}"));
            }
            let object = Value::Object(Some(object));
            return self.call_def(&method.def, None, Some(object), Given::Values(given));
        }
        if let Some((place, _)) = object.class.field(name) {
            let callee = object.fields.borrow()[place].clone();
            return self.outside(|editor, out| editor.call_value(&callee, given, out));
        }
        let only = object.class.function(name).is_some();
        let (name, class) = (shown(name), shown(&object.class.name));
        self.fail(match only {
            _ if !self.own.loose => {
                format!("E1326: Variable \"{name}\" not found in object \"{class}\"")
            }
            true => {
                format!("E1385: Class method \"{name}\" accessible only using class \"{class}\"")
            }
            false => format!("E1325: Method \"{name}\" not found in class \"{class}\""),
        })
    }
    fn no_key<T>(&mut self, name: &[u8]) -> Result<T> {
        let name = shown(name);
        self.fail(format!("E716: Key not present in Dictionary: \"{name}\""))
    }
    fn named_field(&mut self, value: &Value, name: &[u8], known: bool) -> Result<Value> {
        let said = shown(name);
        match value {
            Value::Object(Some(object)) => {
                if let Some((place, field)) = object.class.field(name) {
                    if field.access == super::classes::Access::Own {
                        let class = shown(&object.class.name);
                        return self.fail(format!(
                            "E1333: Cannot access protected variable \"{said}\" in class \"{class}\""
                        ));
                    }
                    return Ok(object.fields.borrow()[place].clone());
                }
                if let Some((_, method)) = object.class.method(name) {
                    let object = Value::Object(Some(object.clone()));
                    let own = Rc::default();
                    return Ok(super::new_def(self.editor, &method.def, own, Some(object)));
                }
                let class = shown(&object.class.name);
                if self.own.loose && object.class.shared(name).is_some() {
                    return self.fail(format!(
                        "E1375: Class variable \"{said}\" accessible only using class \"{class}\""
                    ));
                }
                self.fail(format!(
                    "E1326: Variable \"{said}\" not found in object \"{class}\""
                ))
            }
            Value::Object(None) => Err("E1360: Using a null object"),
            _ if self.own.loose && !known => {
                self.fail(format!("E488: Trailing characters: .{said}"))
            }
            _ => Err("E715: Dictionary required"),
        }
    }
    fn object(&mut self, value: Value) -> Result<Rc<super::Object>> {
        match value {
            Value::Object(Some(object)) => Ok(object),
            Value::Object(None) => Err("E1360: Using a null object"),
            _ => Err("E1325: Object required"),
        }
    }
    fn has_items(&self, value: &Value) -> Result<()> {
        match value {
            Value::Function(_) => Err("E695: Cannot index a Funcref"),
            Value::Special(_) => Err("E909: Cannot index a special variable"),
            Float(_) => Err("E806: Using a Float as a String"),
            Number(_) => Err(NO_ITEMS),
            Value::Object(_) => Err("E909: Cannot index a special variable"),
            Value::Class(_) => Err("E689: Index not allowed after a class"),
            _ => Ok(()),
        }
    }
    fn item(&mut self, of: &Expr, place: &Expr) -> Result<Value> {
        // The most common one: a number for an item of a list.
        if let (Expr::Local(from), Expr::Local(_) | Expr::Math(..) | Expr::Value(Number(_))) =
            (of, place)
        {
            if let Value::List(list) = self.local(*from) {
                let list = list.clone();
                let n = match self.value(place)? {
                    Number(n) => n,
                    key => self.place_number(&key)?,
                };
                let items = list.items.borrow();
                if let Some(at) = at(n, items.len()) {
                    return Ok(items[at].clone());
                }
                drop(items);
                return self.fail(format!("E684: List index out of range: {n}"));
            }
        }
        let value = self.value(of)?;
        self.has_items(&value)?;
        let key = self.value(place)?;
        if let Value::Dict(dict) = &value {
            let key = match key {
                Text(key) => key,
                Value::List(_) => return key.text().map(Text),
                key => key.text()?,
            };
            let item = dict.items.borrow().get(&key).cloned();
            return match item {
                Some(item) => Ok(item),
                None => self.no_key(&key),
            };
        }
        let n = self.place_number(&key)?;
        match &value {
            Value::List(list) => {
                let items = list.items.borrow();
                if let Some(at) = at(n, items.len()) {
                    return Ok(items[at].clone());
                }
                drop(items);
                self.fail(format!("E684: List index out of range: {n}"))
            }
            Value::Blob(bytes) => {
                let bytes = bytes.items.borrow();
                if let Some(at) = at(n, bytes.len()) {
                    return Ok(Number(bytes[at].into()));
                }
                drop(bytes);
                self.fail(format!("E979: Blob index out of range: {n}"))
            }
            Text(text) if text.is_ascii() => Ok(Text(
                at(n, text.len()).map_or(Vec::new(), |at| vec![text[at]]),
            )),
            Text(text) => {
                let starts = crate::texts::starts(text, true);
                let at = at(n, starts.len() - 1);
                Ok(Text(at.map_or(Vec::new(), |at| {
                    text[starts[at]..starts[at + 1]].to_vec()
                })))
            }
            _ => Err(NO_ITEMS),
        }
    }
    fn place_number(&mut self, key: &Value) -> Result<i64> {
        match key {
            Number(n) => Ok(*n),
            key => self.number_of(key),
        }
    }
    /// A variable that is found by its name.
    fn named(&mut self, name: &[u8]) -> Result<Value> {
        let value = self.editor.variable_or_loaded(name, self.out)?;
        match value {
            Some(value) => Ok(value),
            // A function for all is a value by its name too.
            None if super::is_global(self.editor, name) => {
                self.editor.callee(&[Text(name.to_vec())], false, self.out)
            }
            None => self.blame(name, crate::script::UNDEFINED),
        }
    }
    /// An option, a register, or a variable of the environment.
    fn older(&mut self, name: &[u8]) -> Result<Value> {
        Ok(match name {
            [b'&', rest @ ..] => {
                let scope = usize::from(matches!(rest, [b'g' | b'l', b':', ..])) * 2;
                let (scope, name) = rest.split_at(scope);
                match self.editor.read_option(scope, name) {
                    Some(Number(n))
                        if std::str::from_utf8(name).is_ok_and(crate::settings::is_flag) =>
                    {
                        Value::from_truth(n != 0)
                    }
                    Some(value) => value,
                    None => return self.blame(name, crate::script::NO_OPTION),
                }
            }
            [b'@', register, ..] => Text(self.editor.register_text(*register)),
            name => Text(crate::script::environment(
                name.get(1..).unwrap_or_default(),
            )),
        })
    }
    /// A new object of a class.
    fn made(
        &mut self,
        class: &Rc<super::Class>,
        maker: Option<&Rc<Def>>,
        given: &[Expr],
    ) -> Result<Value> {
        let given = match maker {
            // Nobody can tell whether the object or the arguments are there first.
            Some(_) if !class.fields.borrow().iter().any(Field::runs) => Given::Codes(given),
            _ => Given::Ready(self.all(given)?),
        };
        self.made_of(class, maker, given)
    }
    /// The same with other arguments.
    pub fn made_of(
        &mut self,
        class: &Rc<super::Class>,
        maker: Option<&Rc<Def>>,
        given: Given,
    ) -> Result<Value> {
        let fields = class.fields.borrow().clone();
        let firsts = fields.iter().map(|field| match field.plain() {
            Some(first) => first.clone(),
            None => field.kind.first(),
        });
        let object = super::Object::new(class, firsts.collect());
        let value = Value::Object(Some(object.clone()));
        let (mut values, given) = match (maker, given) {
            (None, Given::Values(values) | Given::Ready(values)) => (values, None),
            (_, given) => (Vec::new(), Some(given)),
        };
        let mut values = values.drain(..);
        for (place, field) in fields.iter().enumerate() {
            let own = values.next();
            let own = own.filter(|own| !matches!(own, Value::Special(Special::None)));
            if own.is_none() && field.plain().is_some() {
                continue;
            }
            // The first value is worked out though a call gives another one.
            let first = match &field.first {
                Some(First::Value(first)) => Some(again(first)),
                Some(First::Code(first)) => {
                    Some(self.call_def(first, None, Some(value.clone()), Given::Codes(&[]))?)
                }
                None => None,
            };
            let Some(new) = own.or(first) else {
                continue;
            };
            let new = self.checked(new, &field.kind, 0)?;
            // This function has it twice.
            drop(object.put(place, new, 2));
        }
        if let Some((maker, given)) = maker.zip(given) {
            self.call_def(maker, None, Some(value.clone()), given)?;
        }
        object.young.set(false);
        Ok(value)
    }

    /// A function of the editor.
    fn builtin(&mut self, name: &'static str, found: Found, given: &[Expr]) -> Result<Value> {
        // The most common ones need nothing of the editor.
        match (name, given) {
            ("get", [of, key, ..]) => {
                let of = self.value(of)?;
                let found = match &of {
                    Value::Dict(dict) => self.look(key, |key| match key {
                        Text(key) => Ok(dict.items.borrow().get(key).cloned()),
                        key => {
                            let key = key.text()?;
                            Ok(dict.items.borrow().get(&key).cloned())
                        }
                    })??,
                    Value::List(list) => {
                        let n = self.number(key)?;
                        let items = list.items.borrow();
                        at(n, items.len()).map(|at| items[at].clone())
                    }
                    _ => {
                        let mut all = vec![of];
                        all.extend(self.all(&given[1..])?);
                        return self.call_builtin(name, found, all);
                    }
                };
                return match (found, given.get(2)) {
                    (Some(found), _) => Ok(found),
                    (None, Some(usual)) => self.value(usual),
                    (None, None) => Ok(Number(0)),
                };
            }
            ("has_key", [of, key]) => {
                if let (Value::Dict(dict), key) = (self.value(of)?, self.value(key)?) {
                    let key = match key {
                        Text(key) => key,
                        key => key.text()?,
                    };
                    let there = dict.items.borrow().contains_key(&key);
                    return Ok(Number(there.into()));
                }
                return Err("E1206: Dictionary required for argument 1");
            }
            ("empty" | "string", [of]) => {
                let value = self.value(of)?;
                if let Some(said) = self.says(&value, name.as_bytes())? {
                    return Ok(match name {
                        "empty" => Number(said.is_something().into()),
                        _ => said,
                    });
                }
                if name == "string" {
                    let given = vec![value.clone()];
                    return self.written(&value, |own| own.call_builtin(name, found, given));
                }
                let none = matches!(value, Value::Object(_)) || !value.is_something();
                return Ok(Number(none.into()));
            }
            ("add", [holder, item]) => {
                let (of, item) = (self.value(holder)?, self.value(item)?);
                if let Value::List(list) = &of {
                    if list.is_null() {
                        return Err("E1130: Cannot add to null list");
                    }
                    self.accepts(&**list, [&item])?;
                    list.allows(Change::Items).or_else(|error| {
                        if let Expr::Field(..) | Expr::NamedField(..) = holder {
                            return self.blame(b"add() argument", error);
                        }
                        self.locked(error, "E741: Value is locked", b"add() argument")
                    })?;
                    crate::value::fits_items(1)?;
                    list.takes([&item]);
                    list.items.borrow_mut().push(item);
                    return Ok(of);
                }
                return self.call_builtin(name, found, vec![of, item]);
            }
            _ => {}
        }
        let given = self.all(given)?;
        self.call_builtin(name, found, given)
    }
    fn call_builtin(
        &mut self,
        name: &'static str,
        found: Found,
        given: Vec<Value>,
    ) -> Result<Value> {
        builtins::fits(self.editor, name, found.kinds, &given)?;
        if let ("add" | "extend", Some(first)) = (name, given.first()) {
            match (first.is_null(), first) {
                (true, Value::Blob(_)) if name == "add" => {
                    return Err("E1131: Cannot add to null blob");
                }
                (true, Value::List(_)) => return Err("E1134: Cannot extend a null list"),
                (true, Value::Dict(_)) => return Err("E1133: Cannot extend a null dict"),
                _ => {}
            }
        }
        let maps = matches!(name, "map" | "call");
        if maps {
            self.editor.nine.maps = match &given[..] {
                [callee, Value::List(all), ..] if name == "call" => {
                    builtins::item_of_called(callee, &all.items.borrow())
                }
                given => builtins::item_of_map(given, found.free),
            };
        }
        let value = self.outside(|editor, out| match found.known {
            Some(known) => editor.builtin_known(known, given, out),
            None => editor.builtin(name.as_bytes(), given, out),
        });
        if maps {
            self.editor.nine.maps = None;
        }
        value
    }
    /// The error of something that stays as it is.
    fn locked<T>(&mut self, error: &'static str, own: &'static str, about: &[u8]) -> Result<T> {
        if error == crate::value::FIXED && !self.own.loose {
            return Err(own);
        }
        let about = match self.own.said.is_empty() {
            true => about.to_vec(),
            false => self.own.said.clone(),
        };
        self.blame(&about, error)
    }
}

/// The arguments of a call.
pub(super) enum Given<'e> {
    /// What the compiler checked, and what only the call can check.
    Codes(&'e [Expr]),
    Checked(&'e [Expr]),
    Values(Vec<Value>),
    /// Values that the compiler checked.
    Ready(Vec<Value>),
}

/// What a call found, for the way back.
struct Around {
    base: usize,
    cell_base: usize,
    cells: usize,
    outer: Option<Rc<[Slot]>>,
    loose: bool,
    deferred: usize,
    scope: Option<(Rc<Scope>, usize)>,
}

impl Machine<'_> {
    fn enter_scope(&mut self, scope: &Rc<Scope>) -> Option<(Rc<Scope>, usize)> {
        if Rc::ptr_eq(scope, &self.own.scope) {
            return None;
        }
        let before = std::mem::replace(&mut self.own.scope, scope.clone());
        self.editor.speak(Some(scope.clone()));
        let script = std::mem::replace(&mut self.editor.script, scope.script);
        Some((before, script))
    }
    fn leave_scope(&mut self, before: Option<(Rc<Scope>, usize)>) {
        if let Some((scope, script)) = before {
            self.editor.speak(Some(scope.clone()));
            self.own.scope = scope;
            self.editor.script = script;
        }
    }
    /// The count of the arguments that a function gets is wrong.
    fn count(&mut self, def: &Def, count: usize, least: usize, most: usize) -> Result<()> {
        // What a function of the editor calls with more than it takes is said in other words.
        let lambda = def.name.starts_with(b"<lambda>") && !self.own.loose;
        let name = shown(&def.name);
        match (count < least, lambda) {
            (false, true) => match count - most {
                1 => self.fail("E1106: One argument too many"),
                n => self.fail(format!("E1106: {n} arguments too many")),
            },
            (true, _) => self.fail(format!("E119: Not enough arguments for function: {name}")),
            (false, _) => self.fail(format!("E118: Too many arguments for function: {name}")),
        }
    }
    /// Call a function: its arguments go right to the places of its first variables. No function
    /// of this language runs but through here, and so one that was made in the sandbox is in
    /// there again from its first step to its last one. Its arguments are those of the caller.
    pub fn call_def(
        &mut self,
        def: &Rc<Def>,
        closure: Option<&Closure>,
        this: Option<Value>,
        given: Given,
    ) -> Result<Value> {
        self.goes_on()?;
        let made = match &*def.state.borrow() {
            State::Made(code) => Some(code.clone()),
            _ => None,
        };
        let code = match made {
            Some(code) => code,
            None if matches!(*def.state.borrow(), State::Gone) => {
                return self.call_gone(def, closure, given);
            }
            None => self.editor.make_def(def, self.out)?,
        };
        let deepest = self.editor.nine.depth + self.editor.frames.len();
        if deepest >= self.editor.nine.deepest {
            let most = self
                .editor
                .num("maxfuncdepth")
                .min(crate::functions::DEEPEST);
            if deepest >= most {
                return Err(DEEP);
            }
            self.editor.nine.deepest = most;
        }
        if self.editor.nine.floor.is_far() {
            return Err(DEEP);
        }
        let base = self.own.stack.len();
        let there = match self.push_all(def, this, given) {
            Ok(()) => self.own.stack.len() - base,
            Err(error) => {
                self.own.stack.truncate(base);
                return Err(error);
            }
        };
        for _ in there..code.slots {
            self.own.stack.push(Number(0));
        }
        // Many methods and lambdas do nothing but give a value.
        let alone = match &code.steps[..] {
            [Step {
                row,
                what: What::Return(Some(value)),
            }] if code.cells == 0 && code.usual.is_empty() => Some((*row, value)),
            _ => None,
        };
        self.editor.sources.push(Source {
            name: def.name.clone(),
            file: None,
            row: alone.map_or(0, |(row, _)| row as usize),
            function: true,
            from: (
                def.scope.script,
                def.lines.get(def.head.row).map_or(0, |(row, _)| *row),
            ),
        });
        self.editor.nine.depth += 1;
        let boxed = closure.map_or(def.boxed, |closure| closure.boxed);
        if boxed {
            self.editor.sandboxes += 1;
        }
        let outer = closure.map(|closure| closure.outer.clone());
        let around = Around {
            base: std::mem::replace(&mut self.own.base, base),
            cell_base: std::mem::replace(&mut self.own.cell_base, self.own.cells.len()),
            cells: self.own.cells.len(),
            outer: std::mem::replace(&mut self.own.outer, outer),
            loose: std::mem::replace(&mut self.own.loose, false),
            deferred: std::mem::replace(&mut self.own.deferred_base, self.own.deferred.len()),
            scope: self.enter_scope(&def.scope),
        };
        let failed = std::mem::take(&mut self.own.failed);
        let mut result = match alone {
            Some((_, value)) => self.value(value),
            None => {
                let before = self.own.given.take();
                let result = self.body(&code, there);
                let given = std::mem::replace(&mut self.own.given, before);
                result.map(|()| given.unwrap_or(Number(0)))
            }
        };
        if std::mem::replace(&mut self.own.failed, failed) && result.is_ok() {
            result = Err(ALREADY);
        }
        let result = result.map_err(|error| self.editor.fail_def(error, b"", false, self.out));
        if self.own.deferred.len() > self.own.deferred_base {
            self.run_deferred();
        }
        self.leave_scope(around.scope);
        self.own.stack.truncate(base);
        self.own.cells.truncate(around.cells);
        (self.own.base, self.own.cell_base) = (around.base, around.cell_base);
        self.own.outer = around.outer;
        (self.own.loose, self.own.deferred_base) = (around.loose, around.deferred);
        self.editor.nine.depth -= 1;
        if boxed {
            self.editor.sandboxes -= 1;
        }
        self.editor.sources.pop();
        result
    }
    /// Call a function of a script that was read again since then. Measured: who has it as a
    /// value or from an import calls what has the name now, and only the script itself does not.
    /// What it takes and what it gives can be something else, so that both are looked at.
    #[cold]
    fn call_gone(
        &mut self,
        def: &Rc<Def>,
        closure: Option<&Closure>,
        given: Given,
    ) -> Result<Value> {
        if closure.is_none() && def.scope.script == self.own.scope.script {
            return self.blame(&def.name, "E933: Function was deleted:");
        }
        let given = match given {
            Given::Codes(codes) | Given::Checked(codes) => self.all(codes)?,
            Given::Values(values) | Given::Ready(values) => values,
        };
        let boxed = usize::from(closure.map_or(def.boxed, |closure| closure.boxed));
        self.editor.sandboxes += boxed;
        let result = self.called(&def.name, given);
        self.editor.sandboxes -= boxed;
        match &def.signature().returns {
            Type::Void => result,
            kind => self.checked(result?, kind, 0),
        }
    }
    /// Put the arguments of a call on the stack, behind the object that it is for.
    fn push_all(&mut self, def: &Rc<Def>, this: Option<Value>, given: Given) -> Result<()> {
        if super::members::has_object(def) {
            self.own.stack.push(this.unwrap_or(Value::Object(None)));
        }
        if let Given::Codes(codes) = &given {
            let signature = def.signature.borrow();
            let most = signature.params.len();
            let fits = !signature.rest && (signature.least..=most).contains(&codes.len());
            drop(signature);
            if fits {
                for code in *codes {
                    let value = self.value(code)?;
                    self.own.stack.push(value);
                }
                return Ok(());
            }
        }
        let signature = def.signature();
        let most = signature.params.len();
        let first = self.own.stack.len();
        let (checks, count) = match &given {
            Given::Codes(codes) => (false, codes.len()),
            Given::Checked(codes) => (true, codes.len()),
            Given::Values(values) => (true, values.len()),
            Given::Ready(values) => (false, values.len()),
        };
        if count < signature.least || count > most && !signature.rest {
            return self.count(def, count, signature.least, most);
        }
        match given {
            Given::Codes(codes) | Given::Checked(codes) => {
                for code in codes {
                    let value = self.value(code)?;
                    self.own.stack.push(value);
                }
            }
            Given::Values(values) | Given::Ready(values) => self.own.stack.extend(values),
        }
        if checks {
            for place in 0..count {
                let Some(kind) = signature.param(place) else {
                    continue;
                };
                let value = std::mem::replace(&mut self.own.stack[first + place], Number(0));
                let usual =
                    place >= signature.least && matches!(value, Value::Special(Special::None));
                self.own.stack[first + place] = match usual {
                    true => value,
                    false => self.checked(value, kind, place.min(200) as u8 + 1)?,
                };
            }
        }
        if signature.rest {
            let fixed = most - 1;
            let rest: Vec<Value> = match count > fixed {
                true => self.own.stack.drain(first + fixed..).collect(),
                false => Vec::new(),
            };
            self.own
                .stack
                .resize(first + fixed, Value::Special(Special::None));
            self.own.stack.push(Value::List(List::new(rest)));
        }
        Ok(())
    }
    /// Run a function, of whose variables that many have a value.
    fn body(&mut self, code: &Code, there: usize) -> Result<()> {
        for _ in 0..code.cells {
            self.own.cells.push(Rc::new(RefCell::new(Number(0))));
        }
        for (slot, usual) in &code.usual {
            let given =
                *slot < there && !matches!(self.local(*slot), Value::Special(Special::None));
            if !given {
                // The ones before it can be in a place that others see too.
                self.share(code);
                let value = self.value(usual)?;
                let base = self.own.base;
                self.own.stack[base + slot] = value;
            }
        }
        self.share(code);
        self.steps(&code.steps).map(drop)
    }
    /// Copy the parameters that functions in this one use to where those find them.
    fn share(&mut self, code: &Code) {
        for (slot, cell) in &code.shared {
            let value = self.local(*slot).clone();
            self.cell(*cell).replace(value);
        }
    }
    /// Call what :defer kept, the last one first.
    fn run_deferred(&mut self) {
        let thrown = self.editor.thrown.take();
        let detail = std::mem::take(&mut self.editor.detail);
        while self.own.deferred.len() > self.own.deferred_base {
            let Some((callee, given, boxed)) = self.own.deferred.pop() else {
                break;
            };
            let result = self.outside(|editor, out| {
                editor.run_stored(boxed, |editor| editor.call_value(&callee, given, out))
            });
            if let Err(error) = result {
                if error != THROWN {
                    self.editor.fail_def(error, b"", false, self.out);
                }
            }
        }
        (self.editor.thrown, self.editor.detail) = (thrown, detail);
    }

    /// Run commands, one after the other.
    pub fn steps(&mut self, steps: &[Step]) -> Result<Flow> {
        for step in steps {
            if step.row > 0 && !self.own.loose {
                if let Some(source) = self.editor.sources.last_mut() {
                    source.row = step.row as usize;
                }
            }
            let flow = self.step(&step.what)?;
            if flow != Flow::Next {
                return Ok(flow);
            }
        }
        Ok(Flow::Next)
    }
    fn step(&mut self, what: &What) -> Result<Flow> {
        match what {
            What::Set(goal, code) => {
                if let (Target::Local(at), None) = (&goal.target, &goal.check) {
                    let value = self.value(code)?;
                    let base = self.own.base;
                    let old = std::mem::replace(&mut self.own.stack[base + at], value);
                    drop(old);
                    return Ok(Flow::Next);
                }
                let value = self.value(code)?;
                if let (Target::Field(of, field), None, false) =
                    (&goal.target, &goal.check, self.own.loose)
                {
                    if let Expr::Local(at) = **of {
                        if let Value::Object(Some(object)) = self.local(at) {
                            // Those that make it have it twice, and the method has it.
                            drop(object.put(*field, value, 3));
                            return Ok(Flow::Next);
                        }
                    }
                }
                self.set(goal, value)?;
            }
            What::Declare(at, code) => {
                let value = self.value(code)?;
                let place = self.own.cell_base + at;
                self.own.cells[place] = Rc::new(RefCell::new(value));
            }
            What::Count(at, code) => {
                let more = self.number(code)?;
                let place = self.own.base + at;
                match &mut self.own.stack[place] {
                    Number(n) => *n = n.wrapping_add(more),
                    other => {
                        let old = other.clone();
                        self.own.stack[place] = self.math(b'+', &old, &Number(more))?;
                    }
                }
            }
            What::Append(goal, code) => self.append(goal, code)?,
            What::Change(goal, sign, code) => self.change(goal, *sign, code)?,
            What::Spread(goals, rest, code, count) => {
                let value = self.value(code)?;
                self.spread(goals, *rest, value, *count)?;
            }
            What::Do(code) => drop(self.value(code)?),
            What::If(parts) => {
                for (condition, body) in parts {
                    let holds = match condition {
                        Some(condition) => self.is_true(condition)?,
                        None => true,
                    };
                    if holds {
                        return self.steps(body);
                    }
                }
            }
            What::While(condition, body) => {
                while self.is_true(condition)? {
                    self.goes_on()?;
                    match self.steps(body)? {
                        Flow::Break => break,
                        Flow::Return => return Ok(Flow::Return),
                        _ => {}
                    }
                }
            }
            What::For(goals, many, code, body, rest) => {
                return self.each(goals, *many, code, body, *rest == 1);
            }
            What::Try(parts) => return self.try_all(parts),
            What::Block(body) => return self.steps(body),
            What::Return(code) => {
                if let Some(code) = code {
                    self.own.given = Some(self.value(code)?);
                }
                return Ok(Flow::Return);
            }
            What::Break => return Ok(Flow::Break),
            What::Continue => return Ok(Flow::Continue),
            What::Throw(code) => {
                let value = self.value(code)?;
                let text = self.text_of(&value, false)?;
                if text.is_empty() && !self.own.loose {
                    return Err("E1129: Throw with empty string");
                }
                return Err(self.editor.throw_text(text));
            }
            What::Say(says, codes) => self.say(*says, codes)?,
            What::Execute(codes) => {
                let mut text = Vec::new();
                for (i, code) in codes.iter().enumerate() {
                    let value = self.value(code)?;
                    text.extend(if i > 0 { &b" "[..] } else { b"" });
                    text.extend(value.text()?);
                }
                return self.commands(|editor, out| {
                    let mut nobody = io::empty();
                    editor.execute_text(&text, &mut Input::typed(&mut nobody), out)
                });
            }
            What::Command(parts) => {
                let mut text = Vec::new();
                for part in parts {
                    match part {
                        Part::Text(part) => text.extend(part),
                        Part::Value(code) => {
                            let value = self.value(code)?;
                            text.extend(match &value {
                                Value::List(list) => {
                                    let items = list.items.borrow();
                                    let all: Result<Vec<_>> =
                                        items.iter().map(Value::text).collect();
                                    all?.join(&b' ')
                                }
                                value => value.text()?,
                            });
                        }
                    }
                }
                return self.commands(|editor, out| {
                    let mut nobody = io::empty();
                    editor.nine.pass = true;
                    let result = editor.execute(&text, &mut Input::typed(&mut nobody), out);
                    editor.nine.pass = false;
                    result
                });
            }
            What::Older(text) if text.starts_with(b"function") && text.contains(&b'\n') => {
                let mut lines = text[8..].split(|b| *b == b'\n');
                let head = lines.next().unwrap_or_default().trim_ascii_start().to_vec();
                let mut lines = (1..).zip(lines.map(<[u8]>::to_vec));
                let before = self.editor.speak(None);
                let result = self
                    .editor
                    .define_function(&head, || lines.next(), self.out);
                self.editor.speak(before);
                result?;
            }
            What::Older(text) => {
                return self.commands(|editor, out| {
                    let mut nobody = io::empty();
                    let before = editor.speak(None);
                    let result = editor.execute(text, &mut Input::typed(&mut nobody), out);
                    editor.speak(before);
                    result
                });
            }
            What::Under(modifiers, body) => {
                let held = std::mem::take(&mut self.own);
                self.editor.nine.parked = Some(Parked {
                    held,
                    steps: body.clone(),
                    flow: None,
                });
                let text = [&modifiers[..], b"\x01"].concat();
                let mut nobody = io::empty();
                self.editor.nine.pass = true;
                let result = self
                    .editor
                    .execute(&text, &mut Input::typed(&mut nobody), self.out);
                self.editor.nine.pass = false;
                let parked = self.editor.nine.parked.take();
                let Some(Parked { held, flow, .. }) = parked else {
                    return result.and(Err(ALREADY));
                };
                self.own = held;
                result?;
                return Ok(flow.unwrap_or(Flow::Next));
            }
            What::Redirect(end) => {
                let mut text = self.editor.redirect_apart(end.is_none());
                if let Some((goal, more)) = end {
                    if *more {
                        let place = self.place(&goal.target)?;
                        text.splice(0..0, self.get(&place)?.text()?);
                    }
                    self.set(goal, Text(text))?;
                }
            }
            What::Defer(callee, given) => {
                let callee = self.value(callee)?;
                let given = self.all(given)?;
                let boxed = self.editor.is_boxed();
                self.own.deferred.push((callee, given, boxed));
            }
            What::Unlet(all) => {
                for (target, force) in all {
                    self.unlet(target, *force)?;
                }
            }
            What::Lock(goal, on, depth, name) => {
                let place = self.place(&goal.target)?;
                match &place {
                    Place::Slot(slot) => {
                        let done = self.editor.lock_slot(slot, name, *on, *depth);
                        return done.map(|()| Flow::Next);
                    }
                    Place::Item(list, at) => list.fix(&crate::value::list_key(*at), *on),
                    Place::Key(dict, key) => dict.fix(key, *on),
                    Place::Field(object, at) | Place::Checked(object, at) => {
                        let class = &object.class;
                        let name = shown(&class.fields.borrow()[*at].name);
                        let class = shown(&class.name);
                        return self.fail(format!(
                            "E1391: Cannot (un)lock variable \"{name}\" in class \"{class}\""
                        ));
                    }
                    Place::Named(name) if self.editor.variable(name).is_none() => {
                        let name = shown(name);
                        return self
                            .fail(format!("E1246: Cannot find variable to (un)lock: {name}"));
                    }
                    Place::Named(name) => {
                        return self
                            .editor
                            .lock_variable(name, *on, *depth)
                            .map(|()| Flow::Next)
                    }
                    _ => {}
                }
                let value = self.get(&place)?;
                value.lock(*on, *depth)?;
            }
            What::Global(name, code) => {
                let Value::Function(callee) = self.value(code)? else {
                    return Ok(Flow::Next);
                };
                if self.editor.functions.contains_key(name) {
                    let name = shown(name);
                    return self.fail(format!(
                        "E122: Function {name} already exists, add ! to replace it"
                    ));
                }
                if let Some(function) = &callee.function {
                    let function = Rc::new(Function {
                        name: name.clone(),
                        ..(**function).clone()
                    });
                    self.editor.functions.insert(name.clone(), function);
                }
            }
            What::Nothing => {}
        }
        Ok(Flow::Next)
    }
    /// Run a command of the editor.
    fn commands(
        &mut self,
        run: impl FnOnce(&mut Editor, &mut dyn Write) -> Result<()>,
    ) -> Result<Flow> {
        self.outside(run)?;
        Ok(match self.editor.done() || self.editor.ended {
            true => Flow::Return,
            false => Flow::Next,
        })
    }
    /// Count the turn of a loop or a call, and look when it is time.
    #[inline(always)]
    fn goes_on(&mut self) -> Result<()> {
        match crate::value::step() {
            true => looks(),
            false => Ok(()),
        }
    }
    /// :for, whose list can change while it runs.
    fn each(
        &mut self,
        goals: &[Goal],
        many: bool,
        code: &Expr,
        body: &[Step],
        rest: bool,
    ) -> Result<Flow> {
        macro_rules! turn {
            ($value:expr) => {
                self.goes_on()?;
                let value = $value;
                match many {
                    true => self.spread(goals, rest, value, goals.len())?,
                    false => self.set(&goals[0], value)?,
                }
                match self.steps(body)? {
                    Flow::Break => break,
                    Flow::Return => return Ok(Flow::Return),
                    _ => {}
                }
            };
        }
        if let (Expr::Builtin("range", _, given), false) = (code, many) {
            let from = self.number(&given[0])?;
            let to = given.get(1).map(|code| self.number(code)).transpose()?;
            let step = given.get(2).map_or(Ok(1), |code| self.number(code))?;
            let (mut n, to) = match to {
                Some(to) => (from, to),
                None => (0, from.saturating_sub(1)),
            };
            if step == 0 {
                return Err("E726: Stride is zero");
            }
            if step > 0 && n > to.saturating_add(1) || step < 0 && n < to.saturating_sub(1) {
                return Err("E727: Start past end");
            }
            while if step > 0 { n <= to } else { n >= to } {
                turn!(Number(n));
                match n.checked_add(step) {
                    Some(next) => n = next,
                    None => break,
                }
            }
            return Ok(Flow::Next);
        }
        match self.value(code)? {
            Value::List(list) if !self.own.loose => {
                let mut at = 0;
                loop {
                    let item = list.items.borrow().get(at).cloned();
                    let Some(item) = item else { break };
                    at += 1;
                    turn!(item);
                }
            }
            Value::List(list) => {
                let next = list.follow();
                while let Some(at) = next.get() {
                    let item = list.items.borrow().get(at).cloned();
                    let Some(item) = item else { break };
                    next.set(Some(at + 1));
                    turn!(item);
                }
            }
            Text(text) => {
                for one in crate::builtin::characters(&text) {
                    turn!(Text(one));
                }
            }
            Value::Blob(bytes) => {
                let bytes = bytes.items.borrow().clone();
                for b in bytes {
                    turn!(Number(b.into()));
                }
            }
            value => {
                let kind = Type::of(&value).name();
                return match self.own.loose {
                    true => Err("E1098: String, List or Blob required"),
                    false => self.fail(format!("E1177: For loop on {kind} not supported")),
                };
            }
        }
        Ok(Flow::Next)
    }
    /// :try. Whatever way its commands end, those of :finally run after them, and what the
    /// editor knows of exceptions is as it was before.
    fn try_all(&mut self, parts: &Try) -> Result<Flow> {
        self.editor.trying += 1;
        let before = self.editor.caught.clone();
        let mut result = self.caught_by(parts);
        // Measured: what was caught is over when :finally comes.
        self.editor.caught.clone_from(&before);
        if let Some(last) = &parts.last {
            let thrown = self.editor.thrown.take();
            let given = self.own.given.take();
            match self.steps(last) {
                Ok(Flow::Next) => {
                    self.editor.thrown = thrown;
                    self.own.given = given;
                }
                other => {
                    result = other.map_err(|error| self.editor.caught_error(error, b""));
                }
            }
        }
        self.editor.trying = self.editor.trying.saturating_sub(1);
        self.editor.caught = before;
        result
    }
    /// The commands of a :try, and those of the :catch that takes what they throw.
    fn caught_by(&mut self, parts: &Try) -> Result<Flow> {
        let error = match self.steps(&parts.body) {
            Ok(flow) => return Ok(flow),
            Err(error) => self.editor.caught_error(error, b""),
        };
        if error != THROWN {
            return Err(error);
        }
        let Some(thrown) = self.editor.thrown.take() else {
            return Err(error);
        };
        for (row, pattern, body) in &parts.catches {
            if let Some(source) = self.editor.sources.last_mut().filter(|_| !self.own.loose) {
                source.row = *row as usize;
            }
            let found = match pattern {
                None => Ok(true),
                Some(pattern) => self.editor.matches(&thrown.text, pattern, false),
            };
            match found {
                Ok(true) => {
                    self.editor.caught = Some(thrown);
                    let result = self.steps(body);
                    return result.map_err(|error| self.editor.caught_error(error, b""));
                }
                Ok(false) => {}
                // Measured: a pattern that is none is thrown in the place of what was.
                Err(error) => return Err(self.editor.caught_error(error, b"")),
            }
        }
        self.editor.thrown = Some(thrown);
        Err(THROWN)
    }
    pub fn say(&mut self, says: Says, codes: &[Expr]) -> Result<()> {
        let mut text = Vec::new();
        // At the level of a script, each value is there before the next one.
        let (mut shows, mut shown) = (0, 0);
        for (i, code) in codes.iter().enumerate() {
            let plain = matches!(code, Expr::Value(_) | Expr::Local(_));
            if self.own.loose && i > shows && !plain && matches!(says, Says::Echo | Says::On) {
                let detail = std::mem::take(&mut self.editor.detail);
                let goes_on = shows > 0 || says == Says::On;
                self.editor.echo(&text[shown..], goes_on, self.out)?;
                self.editor.detail = detail;
                (shows, shown) = (i, text.len());
            }
            let value = self.value(code)?;
            text.extend(if i > 0 && says != Says::On {
                &b" "[..]
            } else {
                b""
            });
            match self.says(&value, b"string")? {
                Some(said) => text.extend(said.text()?),
                None => text.extend(self.written(&value, |_| value.echoed())?),
            }
        }
        match says {
            _ if codes.is_empty() && !matches!(says, Says::Echo | Says::On) => Ok(()),
            Says::Window => {
                self.editor.messages.push(text.clone());
                self.editor.say_in_window(text, None, self.out)
            }
            Says::Echo | Says::Console => self.editor.echo(&text[shown..], shows > 0, self.out),
            Says::On => self.editor.echo(&text[shown..], true, self.out),
            Says::Message => {
                self.editor.messages.push(text.clone());
                self.editor.echo(&text, false, self.out)
            }
            Says::Error => {
                self.editor.detail = text;
                let name = if self.own.loose { &b"echoerr"[..] } else { b"" };
                match self.editor.caught_error(SAID, name) {
                    SAID => {
                        // What called this function ends, but not this one.
                        self.own.failed |= !self.own.loose;
                        self.editor.wrong_line(SAID, self.out)
                    }
                    error => Err(error),
                }
            }
        }
    }

    /// Find the place that a target names.
    fn place(&mut self, target: &Target) -> Result<Place> {
        Ok(match target {
            Target::Local(at) => Place::Local(self.own.base + at),
            Target::Cell(at) => Place::Slot(self.cell(*at).clone()),
            Target::Outer(at) => Place::Slot(self.outer(*at).clone()),
            Target::Shared(slot) => match &*slot.borrow() {
                Value::Alias(_) => return self.gone(),
                _ => Place::Slot(slot.clone()),
            },
            Target::Named(name) => Place::Named(name.clone()),
            Target::Older(name) => Place::Older(name.clone()),
            Target::Nowhere => Place::Nowhere,
            Target::Item(pair) => {
                let holder = self.value(&pair.0)?;
                if let Value::Dict(dict) = holder {
                    let key = self.value(&pair.1)?;
                    let key = self.text_of(&key, false)?;
                    return Ok(Place::Key(dict, key));
                }
                self.has_items(&holder)?;
                let n = self.number(&pair.1)?;
                match holder {
                    Value::List(list) => {
                        let length = list.items.borrow().len();
                        match usize::try_from(counted(n, length)) {
                            // One right after the last one is new.
                            Ok(at) if at <= length => Place::Item(list, at),
                            _ => return self.fail(format!("E684: List index out of range: {n}")),
                        }
                    }
                    Value::Blob(bytes) => {
                        let length = bytes.items.borrow().len();
                        match usize::try_from(n) {
                            Ok(at) if at <= length => Place::Byte(bytes, at),
                            _ => return self.fail(format!("E979: Blob index out of range: {n}")),
                        }
                    }
                    _ => return Err("E1141: Indexable type required"),
                }
            }
            Target::Member(of, name) | Target::NamedField(of, name) => match self.value(of)? {
                Value::Dict(dict) => Place::Key(dict, name.clone()),
                Value::Object(Some(object)) => {
                    let Some((at, field)) = object.class.field(name) else {
                        let (name, class) = (shown(name), shown(&object.class.name));
                        return self.fail(format!(
                            "E1326: Variable \"{name}\" not found in object \"{class}\""
                        ));
                    };
                    let error = match field.access {
                        super::classes::Access::Public if !field.fixed => {
                            return Ok(Place::Checked(object, at));
                        }
                        super::classes::Access::Public => {
                            "E1409: Cannot change read-only variable \"{name}\" in class \"{class}\""
                        }
                        super::classes::Access::Own => {
                            "E1333: Cannot access protected variable \"{name}\" in class \"{class}\""
                        }
                        _ => "E1335: Variable \"{name}\" in class \"{class}\" is not writable",
                    };
                    let (name, class) = (shown(name), shown(&object.class.name));
                    let error = error.replace("{name}", &name).replace("{class}", &class);
                    return self.fail(error);
                }
                Value::Object(None) => return Err("E1360: Using a null object"),
                value => {
                    let (kind, name) = (value.kind_name(), shown(name));
                    return match self.own.loose {
                        true => self.fail(format!("E1203: Dot not allowed after a {kind}: {name}")),
                        false => Err("E1148: Cannot index a "),
                    }
                    .or_else(|error| match error {
                        WHOLE => Err(error),
                        _ => self.fail(format!("E1148: Cannot index a {kind}")),
                    });
                }
            },
            Target::Field(of, at) => {
                let object = self.value(of)?;
                let object = self.object(object)?;
                match self.own.loose {
                    true => Place::Checked(object, *at),
                    false => Place::Field(object, *at),
                }
            }
            Target::Items(_) => return Err("E1141: Indexable type required"),
        })
    }
    fn get(&mut self, place: &Place) -> Result<Value> {
        Ok(match place {
            Place::Local(at) => self.own.stack[*at].clone(),
            Place::Slot(slot) => slot.borrow().clone(),
            Place::Named(name) => self.named(name)?,
            Place::Older(name) => self.older(name)?,
            Place::Item(list, at) => {
                let item = list.items.borrow().get(*at).cloned();
                match item {
                    Some(item) => item,
                    None => return self.fail(format!("E684: List index out of range: {at}")),
                }
            }
            Place::Byte(bytes, at) => {
                let byte = bytes.items.borrow().get(*at).copied();
                match byte {
                    Some(byte) => Number(byte.into()),
                    None => return self.fail(format!("E979: Blob index out of range: {at}")),
                }
            }
            Place::Key(dict, key) => {
                let item = dict.items.borrow().get(key).cloned();
                match item {
                    Some(item) => item,
                    None => return self.no_key(key),
                }
            }
            Place::Field(object, at) | Place::Checked(object, at) => {
                object.fields.borrow()[*at].clone()
            }
            Place::Nowhere => Number(0),
        })
    }
    /// Fail if new items have another type than those of a list or a dictionary.
    fn accepts<'v, T: Default + crate::value::Items>(
        &mut self,
        holder: &crate::value::Shared<T>,
        new: impl IntoIterator<Item = &'v Value>,
    ) -> Result<()> {
        match holder.refuses(new) {
            Some((kind, have)) => self.fail(super::expressions::mismatch(&kind, &have, 0)),
            None => Ok(()),
        }
    }
    /// Fail if :lockvar keeps the variable that a place is.
    fn is_free(&mut self, place: &Place) -> Result<()> {
        match place {
            Place::Slot(slot) => {
                let loose = self.own.loose;
                self.editor.slot_is_free(slot, loose, None)
            }
            _ => Ok(()),
        }
    }
    fn put(&mut self, place: Place, value: Value) -> Result<()> {
        self.is_free(&place)?;
        if !self.own.loose {
            // Measured: a script can put things into null, and a function cannot.
            let null = |null: bool, empty: bool| null && empty;
            match &place {
                Place::Item(list, _) if null(list.is_null(), list.items.borrow().is_empty()) => {
                    return Err("E1147: List not set");
                }
                Place::Key(dict, _) if null(dict.is_null(), dict.items.borrow().is_empty()) => {
                    return Err("E1103: Dictionary not set");
                }
                Place::Byte(blob, _) if null(blob.is_null(), blob.items.borrow().is_empty()) => {
                    return Err("E1184: Blob not set");
                }
                _ => {}
            }
        }
        let old = match place {
            Place::Local(at) => std::mem::replace(&mut self.own.stack[at], value),
            Place::Slot(slot) => slot.replace(value),
            Place::Named(name) => return self.editor.set_variable(&name, value),
            Place::Older(name) => return self.editor.give_new(&name, b"=", value),
            Place::Item(list, at) => {
                self.accepts(&*list, [&value])?;
                let new = at == list.items.borrow().len();
                let change = if new { Change::Items } else { Change::At(at) };
                list.allows(change).or_else(|error| {
                    self.locked(error, "E1119: Cannot change locked list item", b"")
                })?;
                list.takes([&value]);
                let mut items = list.items.borrow_mut();
                if new {
                    items.push(value);
                    return Ok(());
                }
                std::mem::replace(&mut items[at], value)
            }
            Place::Byte(bytes, at) => {
                let n = self.number_of(&value)?;
                if !(0..256).contains(&n) {
                    return self.fail(format!("E1239: Invalid value for blob: 0x{n:X}"));
                }
                bytes
                    .allows(Change::Items)
                    .or_else(|error| self.locked(error, "E741: Value is locked", b""))?;
                let mut bytes = bytes.items.borrow_mut();
                match bytes.get_mut(at) {
                    Some(byte) => *byte = n as u8,
                    None => bytes.push(n as u8),
                }
                return Ok(());
            }
            Place::Key(dict, key) => {
                // Measured: a function can put anything into a dictionary through a name that
                // says nothing of its items, and what is known of them was asked before.
                if self.own.loose {
                    self.accepts(&*dict, [&value])?;
                }
                let mut items = dict.items.borrow_mut();
                if let Some(item) = items.get_mut(&key) {
                    dict.allows(Change::Key(&key)).or_else(|error| {
                        self.locked(error, "E1121: Cannot change locked dict item", b"")
                    })?;
                    dict.takes([&value]);
                    let old = std::mem::replace(item, value);
                    drop(items);
                    old
                } else {
                    dict.allows(Change::Items).or_else(|error| {
                        self.locked(error, "E1120: Cannot change locked dict", b"")
                    })?;
                    dict.takes([&value]);
                    items.insert(key, value);
                    return Ok(());
                }
            }
            Place::Checked(object, at) => {
                let kind = object.class.fields.borrow()[at].kind.clone();
                let value = self.checked(value, &kind, 0)?;
                object.put(at, value, 4)
            }
            Place::Field(object, at) => {
                // Those that make it have it twice, the method has it, and so does this place.
                object.put(at, value, 4)
            }
            Place::Nowhere => value,
        };
        drop(old);
        Ok(())
    }
    /// Give a target its value.
    pub fn set(&mut self, goal: &Goal, value: Value) -> Result<()> {
        let value = match &goal.check {
            Some(kind) => {
                let value = self.checked(value, kind, 0)?;
                if let Target::Shared(_) = goal.target {
                    kind.mark(&value);
                }
                value
            }
            None => value,
        };
        if let Target::Items(parts) = &goal.target {
            let (from, to) = (parts.1.as_ref(), parts.2.as_ref());
            let from = from.map_or(Ok(0), |code| self.number(code))?;
            let to = to.map(|code| self.number(code)).transpose()?;
            let holder = self.value(&parts.0)?;
            if let (Value::List(list), Value::List(new)) = (&holder, &value) {
                let new = new.items.borrow().clone();
                self.accepts(&**list, &new)?;
            }
            return self.editor.put_items(holder, from, to, value);
        }
        let place = self.place(&goal.target)?;
        self.put(place, value)
    }
    fn change(&mut self, goal: &Goal, sign: u8, code: &Expr) -> Result<()> {
        if let Target::Older(name) = &goal.target {
            let value = self.value(code)?;
            return self.editor.give_new(name, &[sign, b'='], value);
        }
        let place = self.place(&goal.target)?;
        self.is_free(&place)?;
        let old = self.get(&place)?;
        let more = self.value(code)?;
        if let (b'+', Value::List(_) | Value::Blob(_) | Value::Dict(_)) = (sign, &old) {
            let both = matches!(
                (&old, &more),
                (Value::List(_), Value::List(_)) | (Value::Blob(_), Value::Blob(_))
            );
            if both && goal.check.is_none() && !self.own.loose {
                // Measured: a function makes a new one for a name that says nothing of its value.
                let new = self.math(sign, &old, &more)?;
                return self.put(place, new);
            }
            // The value itself grows.
            if let (Value::List(list), Value::List(new)) = (&old, &more) {
                if let Some(kind) = list
                    .item()
                    .filter(|kind| new.items.borrow().iter().any(|one| !kind.admits(one)))
                {
                    if self.own.loose {
                        return self.accepts(&**list, &*new.items.borrow());
                    }
                    let have = Type::of(&more);
                    return self.fail(super::expressions::mismatch(&Type::List(kind), &have, 0));
                }
                if list.is_null() {
                    let copy = more.copy();
                    return self.put(place, copy);
                }
            }
            if let (Value::Dict(_), false) = (&old, self.own.loose) {
                return Err("E728: Using a Dictionary as a Number");
            }
            match old.may_grow(&more) {
                Some(may) => {
                    may.or_else(|error| self.locked(error, error, b""))?;
                    return old.grow(&more).map(drop);
                }
                None => return self.blame(b"+=", "E734: Wrong variable type for %s"),
            }
        }
        if let (true, Text(_) | Value::Special(_) | Value::Function(_) | Value::Object(_), sign) =
            (self.own.loose, &old, sign)
        {
            if let Text(text) = &old {
                let text = shown(text);
                return self.fail(format!("E1030: Using a String as a Number: \"{text}\""));
            }
            return self.blame(&[sign, b'='], "E734: Wrong variable type for %s");
        }
        let new = self.math(sign, &old, &more)?;
        let new = match &goal.check {
            Some(kind) => self.checked(new, kind, 0)?,
            None => new,
        };
        self.put(place, new)
    }
    /// Put a text at the end of the one that a target has.
    fn append(&mut self, goal: &Goal, code: &Expr) -> Result<()> {
        if let Target::Older(name) = &goal.target {
            let value = self.value(code)?;
            return self.editor.give_new(name, b"..=", value);
        }
        let place = self.place(&goal.target)?;
        let more = match self.value(code)? {
            Text(more) => more,
            value => self.text_of(&value, false)?,
        };
        let grow = |old: &mut Value| match old {
            Text(old) => {
                crate::value::fits(old.len().saturating_add(more.len()))?;
                old.extend(&more);
                Ok(true)
            }
            _ => Ok::<bool, &'static str>(false),
        };
        self.is_free(&place)?;
        let done = match &place {
            Place::Local(at) => grow(&mut self.own.stack[*at])?,
            Place::Slot(slot) => grow(&mut slot.borrow_mut())?,
            Place::Field(object, at) => grow(&mut object.fields.borrow_mut()[*at])?,
            _ => false,
        };
        if done {
            return Ok(());
        }
        let old = self.get(&place)?;
        let mut old = match old {
            Text(old) => old,
            Number(_) | Float(_) => old.text()?,
            _ => return self.blame(b".=", "E734: Wrong variable type for %s"),
        };
        old.extend(more);
        self.put(place, Text(old))
    }
    pub fn spread(&mut self, goals: &[Goal], rest: bool, value: Value, count: usize) -> Result<()> {
        let Value::List(list) = &value else {
            let have = Type::of(&value);
            if self.own.loose {
                return Err("E714: List required");
            }
            return self.fail(super::expressions::mismatch(
                &Type::list(Type::Any),
                &have,
                0,
            ));
        };
        let items = list.items.borrow().clone();
        let least = count - usize::from(rest);
        if items.len() < least || items.len() > least && !rest {
            let have = items.len();
            return match self.own.loose {
                true if have < least => Err("E688: More targets than List items"),
                true => Err("E687: Less targets than List items"),
                false => self.fail(format!("E1093: Expected {least} items but got {have}")),
            };
        }
        let mut items = items.into_iter();
        for (at, goal) in goals.iter().enumerate() {
            let value = match rest && at + 1 == goals.len() {
                true => {
                    let rest = List::new(items.by_ref().collect());
                    if let Some(kind) = list.item() {
                        rest.declare(&kind);
                    }
                    Value::List(rest)
                }
                false => items.next().unwrap_or(Number(0)),
            };
            if let Some(kind) = goal.check.as_ref().filter(|kind| !kind.admits(&value)) {
                let (want, have) = (kind.name(), Type::exactly(&value).name());
                let place = at + 1;
                return self.fail(format!(
                    "E1163: Variable {place}: type mismatch, expected {want} but got {have}"
                ));
            }
            if let (Some(kind), Target::Local(_) | Target::Cell(_) | Target::Outer(_)) =
                (&goal.check, &goal.target)
            {
                kind.mark(&value);
            }
            if !matches!(goal.target, Target::Nowhere) {
                self.set(goal, value)?;
            }
        }
        Ok(())
    }
    fn unlet(&mut self, target: &Target, force: bool) -> Result<()> {
        let (holder, name) = match target {
            Target::Named(name) => {
                let target = crate::expression::Target::plain(name);
                return self.editor.take_away(&target, force);
            }
            Target::Older(name) => return self.editor.unset(name.get(1..).unwrap_or_default()),
            Target::Member(of, name) | Target::NamedField(of, name) => {
                (self.value(of)?, Text(name.clone()))
            }
            Target::Item(pair) => (self.value(&pair.0)?, self.value(&pair.1)?),
            Target::Items(parts) => {
                let Value::List(list) = self.value(&parts.0)? else {
                    return Err("E1141: Indexable type required");
                };
                let from = parts.1.as_ref().map_or(Ok(0), |code| self.number(code))?;
                let to = parts.2.as_ref().map_or(Ok(-1), |code| self.number(code))?;
                let place = between(from, to, list.items.borrow().len());
                list.allows(Change::Items)
                    .or_else(|error| self.locked(error, "E741: Value is locked", b""))?;
                list.moved(place.start, place.len(), 0);
                let old: Vec<_> = list.items.borrow_mut().drain(place).collect();
                drop(old);
                return Ok(());
            }
            _ => return self.fail("E1081: Cannot unlet"),
        };
        match holder {
            Value::Dict(dict) => {
                let key = self.text_of(&name, false)?;
                if !dict.items.borrow().contains_key(&key) {
                    return match force {
                        true => Ok(()),
                        false => self.no_key(&key),
                    };
                }
                dict.allows(Change::Items)
                    .or_else(|error| self.locked(error, "E1120: Cannot change locked dict", b""))?;
                dict.loosen(&key);
                let old = dict.items.borrow_mut().remove(&key);
                drop(old);
            }
            Value::List(list) => {
                let n = self.number_of(&name)?;
                let place = at(n, list.items.borrow().len());
                let Some(place) = place else {
                    return self.fail(format!("E684: List index out of range: {n}"));
                };
                list.allows(Change::Items)
                    .or_else(|error| self.locked(error, "E741: Value is locked", b""))?;
                list.moved(place, 1, 0);
                let old = list.items.borrow_mut().remove(place);
                drop(old);
            }
            _ => return Err("E1148: Cannot index a"),
        }
        Ok(())
    }
    /// Give the room that it has back, for the next one.
    pub fn end(self) -> Option<Value> {
        let Self {
            editor, mut own, ..
        } = self;
        let given = own.given.take();
        own.stack.clear();
        own.cells.clear();
        (own.base, own.cell_base) = (0, 0);
        own.scope.clone_from(&editor.nine.nowhere);
        own.outer = None;
        if editor.nine.spare.len() < 8 {
            editor.nine.spare.push(own);
        }
        given
    }
}

impl Editor {
    /// Call a function of this language from outside: a mapping, a command, a function of the
    /// older language, or one of the editor.
    pub(crate) fn run_closure(
        &mut self,
        closure: &Closure,
        given: Vec<Value>,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let caller = self.speak(Some(closure.def.scope.clone()));
        let frame = self.nine.frame.get_or_insert_with(Frame::none).clone();
        self.frames.push(frame);
        let branches = std::mem::take(&mut self.branches);
        let (here, ended) = (self.here.take(), std::mem::take(&mut self.ended));
        let returned = self.returned.take();
        let script = std::mem::replace(&mut self.script, closure.def.scope.script);
        let (pattern, before) = (self.last_pattern.clone(), self.pattern_given.take());
        let change = self.typist.as_mut().map(|typist| typist.lend_change());
        let own = self.nine.spare.pop().unwrap_or_default();
        let mut machine = Machine::new(self, out, own);
        machine.own.scope.clone_from(&closure.def.scope);
        machine.own.loose = false;
        let this = closure.this.clone();
        let result = machine.call_def(&closure.def, Some(closure), this, Given::Values(given));
        machine.end();
        self.last_pattern = self.pattern_given.clone().unwrap_or(pattern);
        self.pattern_given = self.pattern_given.take().or(before);
        if let Some((typist, change)) = self.typist.as_mut().zip(change) {
            typist.take_change(change);
        }
        (self.script, self.returned) = (script, returned);
        (self.branches, self.here, self.ended) = (branches, here, ended);
        self.frames.pop();
        let new = caller.is_some();
        self.speak(caller);
        match result {
            Err(ALREADY) if !new => {
                // The older language goes on after an error of a function.
                self.gave_up = true;
                self.nine.broken.set(true);
                Ok(Number(-1))
            }
            result => result,
        }
    }
    /// Go on with the commands that a modifier is in front of.
    pub(crate) fn go_on_new(&mut self, out: &mut dyn Write) -> Result<()> {
        let Some(Parked { held, steps, .. }) = self.nine.parked.take() else {
            return Err(crate::script::BAD_INNER);
        };
        let mut machine = Machine::new(self, out, held);
        let result = machine.steps(&steps);
        let held = std::mem::take(&mut machine.own);
        self.nine.parked = Some(Parked {
            held,
            steps,
            flow: result.as_ref().ok().copied(),
        });
        result.map(drop)
    }
}
