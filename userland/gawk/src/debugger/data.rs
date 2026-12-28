//! The variables, elements, and fields that commands name, and what they hold.
use super::{
    command::{Constant, Item, Root},
    Level,
};
use crate::{
    code::{NF, SPECIAL, SUBSEP},
    exact, raw,
    report::shown,
    syntax,
    table::Look,
    value::{Array, Value},
    vm::{subscripted, Place, Vm},
    Flow,
};
use bu_num::Context;

/// Where a name leads to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Slot {
    Global(usize),
    /// A parameter, by the number of functions that are active with this one, and its place.
    Local(usize, usize),
    Field(usize),
    /// SYMTAB, or else FUNCTAB.
    Table(bool),
    Function,
}

/// What is there.
#[derive(Clone, Debug)]
pub(super) enum Found {
    Value(Value),
    /// The array has no such element.
    Missing,
    /// The record has no such field.
    NoField,
    Function,
}
impl Found {
    pub(super) fn text(&self, exact: Option<Context>) -> String {
        match self {
            Self::Value(v) => shown(v, exact),
            Self::Missing => "element not in array".into(),
            Self::NoField => "uninitialized field".into(),
            Self::Function => "`function'".into(),
        }
    }
    fn array(&self) -> Option<Array> {
        match self {
            Self::Value(v) => v.array(),
            _ => None,
        }
    }
}

/// What a watchpoint has seen. An array is only its size.
#[derive(Clone, Debug)]
pub(super) enum Seen {
    Array(usize),
    Other(Found),
}
impl Seen {
    pub(super) fn of(found: Found) -> Self {
        match found.array() {
            Some(a) => Self::Array(a.borrow().len()),
            None => Self::Other(found),
        }
    }
    pub(super) fn text(&self, exact: Option<Context>) -> String {
        match self {
            Self::Array(size) => format!("array, {size} elements"),
            Self::Other(Found::NoField) => "\"\"".into(),
            Self::Other(found) => found.text(exact),
        }
    }
    pub(super) fn is(&self, other: &Self, exact: Option<Context>) -> bool {
        use Found::{Missing, NoField, Value as Held};
        match (self, other) {
            (Self::Array(a), Self::Array(b)) => a == b,
            (Self::Other(Held(a)), Self::Other(Held(b))) => match (a, b, exact) {
                (Value::Num(a), Value::Num(b), _) => a == b || a.is_nan() && b.is_nan(),
                // What is shown is only the first digits.
                (Value::Num(_) | Value::Big(_), Value::Num(_) | Value::Big(_), Some(context)) => {
                    a.exact(context).order(&b.exact(context)).is_eq()
                }
                // That it was read is no change.
                _ if a.is_unset() || b.is_unset() => a.is_unset() && b.is_unset(),
                _ => {
                    a.bytes() == b.bytes()
                        && a.is_input() == b.is_input()
                        && (a.bytes().is_some() || shown(a, exact) == shown(b, exact))
                }
            },
            (Self::Other(Missing), Self::Other(Missing))
            | (Self::Other(NoField), Self::Other(NoField)) => true,
            _ => false,
        }
    }
}

impl Item {
    /// The name without the subscripts.
    pub(super) fn name(&self) -> String {
        match &self.root {
            Root::Named(name) => name.clone(),
            Root::Field(n) => format!("${n}"),
        }
    }
    /// The name with the subscripts.
    pub(super) fn label(&self, vm: &Vm) -> String {
        let keys = self.keys.iter();
        let keys = keys.map(|key| format!("[\"{}\"]", syntax(&subscript(vm, key))));
        keys.fold(self.name(), |name, key| name + &key)
    }
    /// Where the name leads to from LEVEL.
    pub(super) fn slot(&self, vm: &Vm, level: &Level) -> Option<Slot> {
        let name = match &self.root {
            Root::Field(n) => return Some(Slot::Field(*n)),
            Root::Named(name) => name,
        };
        let functions = &vm.code.functions;
        if let Some(function) = level.function {
            let mut params = functions[function].params.iter();
            if let Some(i) = params.position(|p| p == name) {
                return Some(Slot::Local(level.depth, i));
            }
        }
        if let Some(i) = vm.names.iter().position(|n| n == name) {
            return Some(Slot::Global(i));
        }
        if vm.code.function(name).is_some() {
            return Some(Slot::Function);
        }
        match name.as_str() {
            _ if vm.cfg.traditional => None,
            "SYMTAB" => Some(Slot::Table(true)),
            "FUNCTAB" => Some(Slot::Table(false)),
            _ => None,
        }
    }
}

pub(super) fn constant(vm: &Vm, constant: &Constant) -> Value {
    match (constant, vm.exact) {
        (Constant::Text(text), _) => Value::text(&raw(text)),
        (Constant::Number(text, _), Some(context)) => exact::typed(text, context).into(),
        (Constant::Number(_, n), _) => Value::Num(*n),
    }
}
/// The text of a subscript, which can have several parts.
fn subscript(vm: &Vm, key: &[Constant]) -> Vec<u8> {
    let separator = vm.globals[SUBSEP as usize].plain();
    let mut text = Vec::new();
    for (i, part) in key.iter().enumerate() {
        if i > 0 {
            text.extend_from_slice(&separator);
        }
        let part = constant(vm, part);
        text.extend_from_slice(&vm.text(&part).unwrap_or_else(|_| part.plain()));
    }
    text
}

/// Where a parameter of the function is that is active with DEPTH functions.
pub(super) fn base(vm: &Vm, depth: usize) -> usize {
    vm.frames.get(depth).map_or(vm.base, |f| f.base)
}

fn held(vm: &mut Vm, slot: Slot) -> Found {
    let value = match slot {
        Slot::Function => return Found::Function,
        Slot::Global(i) if i == NF as usize => {
            let count = vm.record.count(&vm.splitter).unwrap_or(0);
            Value::Num(count as f64)
        }
        Slot::Global(i) => vm.globals.get(i).cloned().unwrap_or_default(),
        Slot::Local(depth, i) => {
            let at = base(vm, depth) + i;
            vm.stack.get(at).cloned().unwrap_or_default()
        }
        Slot::Field(0) => {
            if vm.build_record().is_err() {
                return Found::NoField;
            }
            match vm.record.value() {
                v if v.is_unset() => Value::text(b""),
                v => v,
            }
        }
        Slot::Field(n) => match vm.record.count(&vm.splitter) {
            Ok(count) if n <= count => match vm.record.field(n, &vm.splitter) {
                Ok(v) if v.is_unset() => Value::text(b""),
                Ok(v) => v,
                Err(_) => return Found::NoField,
            },
            _ => return Found::NoField,
        },
        Slot::Table(symbols) => vm.table(symbols).unwrap_or_default(),
    };
    Found::Value(value)
}

/// What ITEM is in SLOT, with the name of the array that it is in, and its subscript there.
pub(super) struct Part {
    pub(super) name: String,
    pub(super) key: Option<String>,
    pub(super) found: Found,
}
impl Part {
    /// The name of an element, or that of an array, which is its subscript if it is in another.
    pub(super) fn label(&self) -> String {
        match &self.key {
            Some(key) if self.found.array().is_some() => key.clone(),
            Some(key) => format!("{}[\"{key}\"]", self.name),
            None => self.name.clone(),
        }
    }
    /// The name and what is there, or why there is nothing.
    pub(super) fn line(&self, label: &str, exact: Option<Context>) -> String {
        match (&self.found, &self.key) {
            (Found::Missing, Some(key)) => {
                format!("subscript \"{key}\" is not in array `{}'", self.name)
            }
            (found, _) => format!("{label} = {}", found.text(exact)),
        }
    }
    /// A line for each element of the array that this is.
    pub(super) fn elements(&self, exact: Option<Context>) -> Option<Vec<String>> {
        let name = match &self.key {
            Some(key) => key,
            None => &self.name,
        };
        let mut lines = Vec::new();
        list(name, &self.found.array()?, exact, &mut lines);
        Some(lines)
    }
}
fn list(name: &str, array: &Array, exact: Option<Context>, lines: &mut Vec<String>) {
    let table = array.borrow();
    let mut all: Vec<_> = table
        .iter()
        .map(|(k, v)| (k.spelled().to_vec(), v))
        .collect();
    all.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    for (key, v) in all {
        let key = syntax(&key);
        match v.array() {
            Some(inner) => list(&key, &inner, exact, lines),
            None => {
                let value = shown(&own(v.clone()), exact);
                lines.push(format!("{name}[\"{key}\"] = {value}"));
            }
        }
    }
}

/// An element that was made and never assigned holds nothing.
fn own(v: Value) -> Value {
    match v {
        Value::Unset | Value::Pending(_) if v.is_unset() => Value::text(b""),
        v => v,
    }
}
/// Look ITEM up, whose name leads to SLOT. The error is one of the name.
pub(super) fn find(vm: &mut Vm, item: &Item, slot: Slot) -> Result<Part, String> {
    let mut part = Part {
        name: item.name(),
        key: None,
        found: held(vm, slot),
    };
    for key in &item.keys {
        let Some(array) = part.found.array() else {
            if part.key.is_none() {
                return Err(format!("`{}' is not an array", part.name));
            }
            // An element that is no array ends the subscripts.
            break;
        };
        if let Some(outer) = part.key.take() {
            part.name = outer;
        }
        let key = subscript(vm, key);
        let element = array.borrow().get(Look::text(&key)).cloned();
        part.key = Some(syntax(&key));
        part.found = element.map_or(Found::Missing, |v| Found::Value(own(v)));
        if matches!(part.found, Found::Missing) {
            break;
        }
    }
    Ok(part)
}

/// Assign VALUE to ITEM, whose name leads to SLOT. The result is the line that says so.
pub(super) fn assign(vm: &mut Vm, item: &Item, slot: Slot, value: Value) -> Result<String, String> {
    let text = shown(&value, vm.exact);
    let misused = |name: &str| format!("error: `{name}' is not a scalar variable");
    let (place, label) = match item.keys.split_last() {
        None => {
            let name = item.name();
            let place = match slot {
                Slot::Function | Slot::Table(_) => return Err(misused(&name)),
                Slot::Field(n) if n > 10_000_000 => {
                    return Err("error: invalid field index".into());
                }
                Slot::Field(n) => Place::Field(n),
                Slot::Global(i) if i < SPECIAL.len() => Place::Special(i as u32),
                Slot::Global(i) => Place::Global(i),
                Slot::Local(depth, i) => Place::Local(base(vm, depth) + i),
            };
            if held(vm, slot).array().is_some() {
                return Err(misused(&name));
            }
            (place, name)
        }
        Some((last, outer)) => {
            let Some(mut array) = held(vm, slot).array() else {
                return Err(format!("`{}' is not an array", item.name()));
            };
            let mut name = item.name();
            for key in outer {
                let key = subscript(vm, key);
                let mut table = array.borrow_mut();
                let Some(inner) = subscripted(table.entry(Look::text(&key))).cloned() else {
                    let key = syntax(&key);
                    return Err(format!(
                        "error: attempt to use scalar `{name}[\"{key}\"]' as array"
                    ));
                };
                drop(table);
                name = syntax(&key);
                array = inner;
            }
            let key = subscript(vm, last);
            let label = format!("{name}[\"{}\"]", syntax(&key));
            let old = array.borrow().get(Look::text(&key)).and_then(Value::array);
            if old.is_some() {
                return Err(misused(&label));
            }
            (Place::Item(array, Value::text(&key)), label)
        }
    };
    match vm.write(place, value) {
        Err(Flow::Fail(e)) => Err(format!("error: {}", syntax(e.text().as_bytes()))),
        _ => Ok(format!("{label} = {text}")),
    }
}
