//! The values of the script language: Vim's reference manual, eval.txt, variables.
use super::{functions::Function, Result};
use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    collections::BTreeMap,
    rc::{Rc, Weak},
};

pub(crate) const FLOAT_NUMBER: &str = "E805: Using a Float as a Number";
pub(crate) const FLOAT_REST: &str = "E804: Cannot use '%' with Float";
pub(crate) const LIST_NUMBER: &str = "E745: Using a List as a Number";
const LIST_TEXT: &str = "E730: Using a List as a String";
const DICT_NUMBER: &str = "E728: Using a Dictionary as a Number";
const DICT_TEXT: &str = "E731: Using a Dictionary as a String";
const FUNCTION_NUMBER: &str = "E703: Using a Funcref as a Number";
const FUNCTION_TEXT: &str = "E729: Using a Funcref as a String";
const LIST_FLOAT: &str = "E893: Using a List as a Float";
const DICT_FLOAT: &str = "E894: Using a Dictionary as a Float";
const FUNCTION_FLOAT: &str = "E891: Using a Funcref as a Float";
const ONLY_LISTS: &str = "E691: Can only compare List with List";
const NO_LISTS: &str = "E692: Invalid operation for List";
const ONLY_DICTS: &str = "E735: Can only compare Dictionary with Dictionary";
const NO_DICTS: &str = "E736: Invalid operation for Dictionary";
const NO_FUNCTIONS: &str = "E694: Invalid operation for Funcrefs";
const DEEP: &str = "E724: Variable nested too deep for displaying";
const DEEP_COPY: &str = "E698: Variable nested too deep for making a copy";
pub(crate) const FIXED: &str = "E741: Value is locked:";
/// How deep values are that are compared, copied, or shown.
const DEPTH: usize = 100;

#[derive(Clone, Debug)]
pub(crate) enum Value {
    Number(i64),
    Float(f64),
    Text(Vec<u8>),
    List(Rc<List>),
    Dict(Rc<Dict>),
    Function(Rc<Callee>),
    Special(Special),
}
use Value::{Float, Number, Text};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Special {
    False,
    True,
    None,
    Null,
}

/// The items of a list or of a dictionary, which all that have it share.
#[derive(Debug, Default)]
pub(crate) struct Shared<T: Default + Items> {
    pub items: RefCell<T>,
    /// Whether :lockvar or :const keeps items from coming and going, and from changing.
    pub locked: Cell<bool>,
    pub fixed: Cell<bool>,
    /// Which item each :for that goes through a list has next, if there is one.
    nexts: RefCell<Vec<Weak<Cell<Option<usize>>>>>,
}
pub(crate) type List = Shared<Vec<Value>>;
pub(crate) type Dict = Shared<BTreeMap<Vec<u8>, Value>>;

pub(crate) trait Items {
    fn give(&mut self, to: &mut Vec<Value>);
}
impl Items for Vec<Value> {
    fn give(&mut self, to: &mut Vec<Value>) {
        to.append(self);
    }
}
impl Items for BTreeMap<Vec<u8>, Value> {
    fn give(&mut self, to: &mut Vec<Value>) {
        to.extend(std::mem::take(self).into_values());
    }
}
impl List {
    /// A place for a :for, which follows its item when others come or go. Vim's reference manual,
    /// :for: the current item can be removed without effect.
    pub fn follow(&self) -> Rc<Cell<Option<usize>>> {
        let next = Rc::new(Cell::new(Some(0)));
        let mut nexts = self.nexts.borrow_mut();
        nexts.retain(|next| next.strong_count() > 0);
        nexts.push(Rc::downgrade(&next));
        next
    }
    /// Some items at a place gave way to others.
    pub fn moved(&self, at: usize, gone: usize, new: usize) {
        for next in self.nexts.borrow().iter().filter_map(Weak::upgrade) {
            next.set(next.get().map(|next| match next {
                next if next >= at + gone => next - gone + new,
                next => next.min(at),
            }));
        }
    }
}
/// One value can be in another a million deep, which goes away without a call for each.
impl<T: Default + Items> Drop for Shared<T> {
    fn drop(&mut self) {
        let mut left = Vec::new();
        self.items.get_mut().give(&mut left);
        while let Some(value) = left.pop() {
            match value {
                Value::List(list) => {
                    if let Some(mut list) = Rc::into_inner(list) {
                        list.items.get_mut().give(&mut left);
                    }
                }
                Value::Dict(dict) => {
                    if let Some(mut dict) = Rc::into_inner(dict) {
                        dict.items.get_mut().give(&mut left);
                    }
                }
                Value::Function(callee) => {
                    if let Some(callee) = Rc::into_inner(callee) {
                        left.extend(callee.given);
                        left.extend(callee.own.map(Value::Dict));
                    }
                }
                _ => {}
            }
        }
    }
}
impl<T: Default + Items> Shared<T> {
    pub fn new(items: T) -> Rc<Self> {
        Rc::new(Self {
            items: RefCell::new(items),
            locked: Cell::new(false),
            fixed: Cell::new(false),
            nexts: RefCell::default(),
        })
    }
    /// Fail if items cannot come or go.
    pub fn open(&self) -> Result<()> {
        match self.locked.get() {
            true => Err(FIXED),
            false => Ok(()),
        }
    }
}

/// What a variable holds that can be called: Vim's reference manual, Funcref and Partial.
#[derive(Clone, Debug)]
pub(crate) struct Callee {
    /// The name by which it is found when it is called, or that of one without a name.
    pub name: Vec<u8>,
    pub function: Option<Rc<Function>>,
    /// The first arguments, and the dictionary that is "self".
    pub given: Vec<Value>,
    pub own: Option<Rc<Dict>>,
}

impl From<bool> for Value {
    fn from(on: bool) -> Self {
        Number(on.into())
    }
}
impl From<usize> for Value {
    fn from(n: usize) -> Self {
        Number(n as i64)
    }
}
impl From<&[u8]> for Value {
    fn from(text: &[u8]) -> Self {
        Text(text.to_vec())
    }
}
impl From<Vec<Value>> for Value {
    fn from(items: Vec<Value>) -> Self {
        Value::List(Shared::new(items))
    }
}
impl From<BTreeMap<Vec<u8>, Value>> for Value {
    fn from(items: BTreeMap<Vec<u8>, Value>) -> Self {
        Value::Dict(Shared::new(items))
    }
}

/// The number that a text starts with, or 0.
pub(crate) fn number_of(text: &[u8]) -> i64 {
    let (sign, digits) = match text.strip_prefix(b"-") {
        Some(digits) => (-1, digits),
        None => (1, text),
    };
    sign * constant(&mut &digits[..]).unwrap_or(0)
}

impl Value {
    pub fn number(&self) -> Result<i64> {
        Ok(match self {
            Number(n) => *n,
            Float(_) => return Err(FLOAT_NUMBER),
            Text(text) => number_of(text),
            Value::Special(special) => (*special == Special::True).into(),
            Value::List(_) => return Err(LIST_NUMBER),
            Value::Dict(_) => return Err(DICT_NUMBER),
            Value::Function(_) => return Err(FUNCTION_NUMBER),
        })
    }
    pub fn text(&self) -> Result<Vec<u8>> {
        Ok(match self {
            Number(n) => n.to_string().into_bytes(),
            Float(x) => shown(*x).into_bytes(),
            Text(text) => text.clone(),
            Value::Special(special) => special.name().into(),
            Value::List(_) => return Err(LIST_TEXT),
            Value::Dict(_) => return Err(DICT_TEXT),
            Value::Function(_) => return Err(FUNCTION_TEXT),
        })
    }
    pub fn float(&self) -> Result<f64> {
        match self {
            Float(x) => Ok(*x),
            Value::List(_) => Err(LIST_FLOAT),
            Value::Dict(_) => Err(DICT_FLOAT),
            Value::Function(_) => Err(FUNCTION_FLOAT),
            other => Ok(other.number()? as f64),
        }
    }
    pub fn is_true(&self) -> Result<bool> {
        Ok(self.number()? != 0)
    }
    /// Whether it is more than nothing: Vim's reference manual, falsy-operator.
    pub fn is_something(&self) -> bool {
        match self {
            Number(n) => *n != 0,
            Float(x) => *x != 0.0,
            Text(text) => !text.is_empty(),
            Value::List(list) => !list.items.borrow().is_empty(),
            Value::Dict(dict) => !dict.items.borrow().is_empty(),
            Value::Function(_) => true,
            Value::Special(special) => *special == Special::True,
        }
    }
    /// The number that type() has for it.
    pub fn kind(&self) -> i64 {
        match self {
            Number(_) => 0,
            Text(_) => 1,
            Value::Function(_) => 2,
            Value::List(_) => 3,
            Value::Dict(_) => 4,
            Float(_) => 5,
            Value::Special(Special::True | Special::False) => 6,
            Value::Special(_) => 7,
        }
    }

    /// The sum, the difference, the product, the quotient, or the remainder of two values: a
    /// floating-point number if one of them is.
    pub fn with(&self, sign: u8, other: &Value) -> Result<Value> {
        if let (Value::List(a), Value::List(b), b'+') = (self, other, sign) {
            let mut all = a.items.borrow().clone();
            all.extend(b.items.borrow().iter().cloned());
            return Ok(all.into());
        }
        if let (Float(_), _) | (_, Float(_)) = (self, other) {
            if sign == b'%' {
                return Err(FLOAT_REST);
            }
            let (a, b) = (self.float()?, other.float()?);
            return Ok(Float(match sign {
                b'+' => a + b,
                b'-' => a - b,
                b'*' => a * b,
                _ => a / b,
            }));
        }
        let (a, b) = (self.number()?, other.number()?);
        // Vim's reference manual, expr-/: a division by 0 has the largest number.
        Ok(Number(match (sign, b) {
            (b'+', _) => a.wrapping_add(b),
            (b'-', _) => a.wrapping_sub(b),
            (b'*', _) => a.wrapping_mul(b),
            (b'/', 0) if a == 0 => i64::MIN,
            (b'/', 0) if a < 0 => -i64::MAX,
            (b'/', 0) => i64::MAX,
            (b'/', _) => a.wrapping_div(b),
            (_, 0) => 0,
            _ => a.wrapping_rem(b),
        }))
    }

    /// Whether two values are the same one, or for those that nobody shares, equal.
    pub fn is(&self, other: &Value, any_case: bool) -> Result<bool> {
        Ok(match (self, other) {
            (Value::List(a), Value::List(b)) => Rc::ptr_eq(a, b),
            (Value::Dict(a), Value::Dict(b)) => Rc::ptr_eq(a, b),
            _ => self.kind() == other.kind() && self.equals(other, any_case)?,
        })
    }
    /// Whether two values are equal, for == and for items: those of two kinds are not.
    fn equals(&self, other: &Value, any_case: bool) -> Result<bool> {
        self.equal(other, any_case, 0)
    }
    fn equal(&self, other: &Value, any_case: bool, depth: usize) -> Result<bool> {
        if depth > DEPTH {
            // Two that hold themselves have no difference that anybody could find.
            return Ok(true);
        }
        Ok(match (self, other) {
            (Value::List(a), Value::List(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(true);
                }
                let (a, b) = (a.items.borrow(), b.items.borrow());
                if a.len() != b.len() {
                    return Ok(false);
                }
                for (a, b) in a.iter().zip(b.iter()) {
                    if a.kind() != b.kind() || !a.equal(b, any_case, depth + 1)? {
                        return Ok(false);
                    }
                }
                true
            }
            (Value::Dict(a), Value::Dict(b)) => {
                if Rc::ptr_eq(a, b) {
                    return Ok(true);
                }
                let (a, b) = (a.items.borrow(), b.items.borrow());
                if a.len() != b.len() {
                    return Ok(false);
                }
                for ((key, a), (other, b)) in a.iter().zip(b.iter()) {
                    let same = key == other && a.kind() == b.kind();
                    if !same || !a.equal(b, any_case, depth + 1)? {
                        return Ok(false);
                    }
                }
                true
            }
            (Value::Function(a), Value::Function(b)) => {
                let own = match (&a.own, &b.own) {
                    (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                    (a, b) => a.is_none() && b.is_none(),
                };
                a.name == b.name && a.given.len() == b.given.len() && own
            }
            (a, b) => a.compare(b"==", b, any_case)?,
        })
    }
    /// What a comparison with a sign of eval.txt, expr4, says, but for the ones with patterns.
    pub fn compare(&self, sign: &[u8], other: &Value, any_case: bool) -> Result<bool> {
        let equal = matches!(sign, b"==" | b"!=");
        let order = match (self, other) {
            (Value::List(_), _) | (_, Value::List(_)) => {
                return match self.kind() == other.kind() {
                    false => Err(ONLY_LISTS),
                    true if !equal => Err(NO_LISTS),
                    true => Ok(self.equals(other, any_case)? == (sign == b"==")),
                };
            }
            (Value::Dict(_), _) | (_, Value::Dict(_)) => {
                return match self.kind() == other.kind() {
                    false => Err(ONLY_DICTS),
                    true if !equal => Err(NO_DICTS),
                    true => Ok(self.equals(other, any_case)? == (sign == b"==")),
                };
            }
            (Value::Function(_), _) | (_, Value::Function(_)) => {
                let same = self.kind() == other.kind();
                return match equal {
                    false => Err(NO_FUNCTIONS),
                    true => Ok((same && self.equals(other, any_case)?) == (sign == b"==")),
                };
            }
            (Text(a), Text(b)) if any_case => folded(a).cmp(&folded(b)),
            (Text(a), Text(b)) => a.cmp(b),
            (Float(_), _) | (_, Float(_)) => {
                let order = self.float()?.partial_cmp(&other.float()?);
                // What is not a number is only different.
                return Ok(order.map_or(sign == b"!=", |order| holds(sign, order)));
            }
            _ => self.number()?.cmp(&other.number()?),
        };
        Ok(holds(sign, order))
    }

    /// Another value with the same items, or with copies of all that are in it.
    pub fn copy(&self, deep: bool) -> Result<Value> {
        self.copied(deep, 0)
    }
    fn copied(&self, deep: bool, depth: usize) -> Result<Value> {
        if depth > DEPTH {
            return Err(DEEP_COPY);
        }
        let item = |value: &Value| match deep {
            true => value.copied(true, depth + 1),
            false => Ok(value.clone()),
        };
        Ok(match self {
            Value::List(list) => {
                let items: Result<Vec<_>> = list.items.borrow().iter().map(item).collect();
                items?.into()
            }
            Value::Dict(dict) => {
                let items = dict.items.borrow();
                let items = items
                    .iter()
                    .map(|(key, value)| Ok((key.clone(), item(value)?)));
                items.collect::<Result<BTreeMap<_, _>>>()?.into()
            }
            other => other.clone(),
        })
    }

    /// The text that string() makes, which is an expression with this value.
    pub fn written(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.write(true, &mut Vec::new(), &mut out)?;
        Ok(out)
    }
    /// The text that :echo shows: a text without its quotation marks.
    pub fn echoed(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.write(false, &mut Vec::new(), &mut out)?;
        Ok(out)
    }
    fn write(&self, quotes: bool, above: &mut Vec<*const ()>, out: &mut Vec<u8>) -> Result<()> {
        if above.len() > DEPTH {
            return Err(DEEP);
        }
        match self {
            Text(text) if quotes => quote(text, out),
            Value::List(list) => {
                let here = Rc::as_ptr(list).cast();
                if above.contains(&here) {
                    out.extend(b"[...]");
                    return Ok(());
                }
                above.push(here);
                out.push(b'[');
                for (i, item) in list.items.borrow().iter().enumerate() {
                    out.extend(if i > 0 { &b", "[..] } else { b"" });
                    item.write(true, above, out)?;
                }
                out.push(b']');
                above.pop();
            }
            Value::Dict(dict) => {
                let here = Rc::as_ptr(dict).cast();
                if above.contains(&here) {
                    out.extend(b"{...}");
                    return Ok(());
                }
                above.push(here);
                out.push(b'{');
                for (i, (key, item)) in dict.items.borrow().iter().enumerate() {
                    out.extend(if i > 0 { &b", "[..] } else { b"" });
                    quote(key, out);
                    out.extend(b": ");
                    item.write(true, above, out)?;
                }
                out.push(b'}');
                above.pop();
            }
            Value::Function(callee) => {
                let named = !callee.name.starts_with(b"<lambda>");
                let bound = !callee.given.is_empty() || callee.own.is_some();
                let whole = quotes || bound || !named;
                if !whole {
                    out.extend(&callee.name);
                    return Ok(());
                }
                out.extend(b"function(");
                quote(&callee.name, out);
                if !callee.given.is_empty() {
                    out.extend(b", ");
                    Value::from(callee.given.clone()).write(true, above, out)?;
                }
                if let Some(own) = &callee.own {
                    out.extend(b", ");
                    Value::Dict(own.clone()).write(true, above, out)?;
                }
                out.push(b')');
            }
            other => out.extend(other.text()?),
        }
        Ok(())
    }

    /// Lock what a variable holds, or unlock it, so many levels deep.
    pub fn lock(&self, on: bool, depth: usize) {
        if depth == 0 {
            return;
        }
        match self {
            Value::List(list) => {
                list.locked.set(on);
                if depth > 1 {
                    list.fixed.set(on);
                    list.items
                        .borrow()
                        .iter()
                        .for_each(|item| item.lock(on, depth - 1));
                }
            }
            Value::Dict(dict) => {
                dict.locked.set(on);
                if depth > 1 {
                    dict.fixed.set(on);
                    dict.items
                        .borrow()
                        .values()
                        .for_each(|item| item.lock(on, depth - 1));
                }
            }
            _ => {}
        }
    }
}

impl Special {
    fn name(self) -> &'static str {
        match self {
            Special::False => "v:false",
            Special::True => "v:true",
            Special::None => "v:none",
            Special::Null => "v:null",
        }
    }
}

pub(crate) fn folded(text: &[u8]) -> Vec<u8> {
    match text.is_ascii() {
        true => text.to_ascii_lowercase(),
        false => String::from_utf8_lossy(text).to_lowercase().into(),
    }
}

fn quote(text: &[u8], out: &mut Vec<u8>) {
    out.push(b'\'');
    for &b in text {
        out.push(b);
        if b == b'\'' {
            out.push(b);
        }
    }
    out.push(b'\'');
}

fn holds(sign: &[u8], order: Ordering) -> bool {
    match sign {
        b"==" => order.is_eq(),
        b"!=" => order.is_ne(),
        b">=" => order.is_ge(),
        b"<=" => order.is_le(),
        b">" => order.is_gt(),
        _ => order.is_lt(),
    }
}

/// A floating-point number with six digits after the point, but no zeros at the end past the
/// first. Vim's reference manual, floating-point-precision, and measured.
fn shown(x: f64) -> String {
    if !x.is_finite() {
        return x.to_string().to_lowercase();
    }
    let short = |text: &str| {
        let text = text.trim_end_matches('0');
        let last = if text.ends_with('.') { "0" } else { "" };
        format!("{text}{last}")
    };
    if x == 0.0 || (0.001..1e7).contains(&x.abs()) {
        return short(&format!("{x:.6}"));
    }
    let text = format!("{x:.6e}");
    let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
    format!("{}e{power}", short(digits))
}

/// How long the floating-point number is that a text starts with, or None if it is none:
/// digits, a point, digits, and perhaps an exponent. Vim's reference manual,
/// floating-point-format, and measured: with a letter or another point after it, it is none.
pub(crate) fn float_length(s: &[u8]) -> Option<usize> {
    let digits = |from: usize| s[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let point = digits(0);
    if point == 0 || s.get(point) != Some(&b'.') || digits(point + 1) == 0 {
        return None;
    }
    let mut end = point + 1 + digits(point + 1);
    if let Some(b'e' | b'E') = s.get(end) {
        let sign = usize::from(matches!(s.get(end + 1), Some(b'+' | b'-')));
        let power = s.get(end + 1 + sign).map_or(0, |_| digits(end + 1 + sign));
        end += usize::from(power > 0) * (1 + sign + power);
    }
    let after = s.get(end);
    after
        .is_none_or(|b| !b.is_ascii_alphabetic() && *b != b'.')
        .then_some(end)
}
pub(crate) fn parsed(s: &[u8]) -> f64 {
    let text = std::str::from_utf8(s).unwrap_or_default();
    text.parse().unwrap_or(0.0)
}

/// A number of a script: decimal, or hexadecimal, octal, and binary with their prefixes.
pub(crate) fn constant(s: &mut &[u8]) -> Option<i64> {
    let (radix, start) = match s {
        [b'0', b'x' | b'X', d, ..] if d.is_ascii_hexdigit() => (16, 2),
        [b'0', b'b' | b'B', b'0' | b'1', ..] => (2, 2),
        [b'0', b'o' | b'O', b'0'..=b'7', ..] => (8, 2),
        [b'0', b'0'..=b'7', ..] => (8, 1),
        _ => (10, 0),
    };
    digits(s, radix, start)
}
/// The digits of a number after `start` bytes.
pub(crate) fn digits(s: &mut &[u8], radix: u32, start: usize) -> Option<i64> {
    let digit = |b: &u8| char::from(*b).to_digit(radix);
    let digits: Vec<_> = s[start..].iter().map_while(digit).collect();
    if digits.is_empty() {
        return None;
    }
    *s = &s[start + digits.len()..];
    let add = |n: i64, d: &u32| n.saturating_mul(radix.into()).saturating_add(i64::from(*d));
    Some(digits.iter().fold(0, add))
}
