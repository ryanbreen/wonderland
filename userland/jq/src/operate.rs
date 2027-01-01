//! What operators do with values, and the values inside of others.
use crate::object::Object;
use crate::print::Style;
use crate::syntax::Operator;
use crate::utf8;
use crate::value::{Kind, Text, Value, MOST};
use std::cmp::Ordering;

/// Why an expression ends before its end.
#[derive(Clone)]
pub enum Stop {
    /// What `try` catches.
    Error(Value),
    /// The end of the `label` with this number.
    Break(u64),
    /// The end of the program, with its status.
    Exit(u8),
}
pub type Result<T> = std::result::Result<T, Stop>;

pub fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(Stop::Error(message.into().into()))
}

/// A value for a message, cut to at most so many bytes.
pub fn shown(value: &Value, most: usize) -> String {
    let mut text = Vec::new();
    Style::default().write(&mut text, value);
    if text.len() > most {
        text.truncate(most - 3);
        text.extend_from_slice(b"...");
    }
    utf8::lossy(&text)
}
/// A value for a message, after the name of its kind.
pub fn told(value: &Value) -> String {
    format!("{} ({})", value.kind().name(), shown(value, 14))
}

fn compared(operator: Operator, order: Ordering) -> bool {
    match operator {
        Operator::Less => order.is_lt(),
        Operator::LessOrEqual => order.is_le(),
        Operator::Greater => order.is_gt(),
        _ => order.is_ge(),
    }
}

/// Values that are only looked at.
#[inline]
pub fn compare(operator: Operator, left: &Value, right: &Value) -> bool {
    match operator {
        Operator::Equal => left == right,
        Operator::Unequal => left != right,
        _ => match (left.number(), right.number()) {
            // It is less than all numbers, itself too.
            (Some(a), Some(b)) if a.is_nan() && b.is_nan() => {
                matches!(operator, Operator::Less | Operator::LessOrEqual)
            }
            _ => compared(operator, left.against(right)),
        },
    }
}

/// The left side is changed in place if nobody else has it.
#[inline]
pub fn binary(operator: Operator, left: Value, right: Value) -> Result<Value> {
    if let (Value::Number(a), Value::Number(b)) = (&left, &right) {
        match operator {
            Operator::Add => return Ok(Value::Number(a + b)),
            Operator::Subtract => return Ok(Value::Number(a - b)),
            Operator::Multiply => return Ok(Value::Number(a * b)),
            _ => {}
        }
    }
    match operator {
        Operator::Add => add(left, right),
        Operator::Subtract => subtract(left, right),
        Operator::Multiply => multiply(left, right),
        Operator::Divide => divide(left, right),
        Operator::Remainder => remainder(left, right),
        _ => Ok(Value::Bool(compare(operator, &left, &right))),
    }
}
fn cannot<T>(left: &Value, right: &Value, what: &str) -> Result<T> {
    fail(format!("{} and {} cannot be {what}", told(left), told(right)))
}

pub fn add(left: Value, right: Value) -> Result<Value> {
    match (left, right) {
        (Value::Null, other) | (other, Value::Null) => Ok(other),
        (Value::Array(mut left), Value::Array(right)) => {
            if left.as_slice().is_empty() {
                return Ok(Value::Array(right));
            }
            left.to_mut().extend_from_slice(right.as_slice());
            Ok(Value::Array(left))
        }
        (Value::Object(mut left), Value::Object(right)) => {
            let object = std::rc::Rc::make_mut(&mut left);
            for (name, value) in right.iter() {
                object.insert(name.clone(), value.clone());
            }
            Ok(Value::Object(left))
        }
        (left, right) => {
            if let (Some(a), Some(b)) = (left.number(), right.number()) {
                return Ok((a + b).into());
            }
            match (left.into_text(), right.text()) {
                (Ok(mut text), Some(more)) => {
                    text.push(more);
                    Ok(text.into())
                }
                (Ok(text), None) => cannot(&text.into(), &right, "added"),
                (Err(left), _) => cannot(&left, &right, "added"),
            }
        }
    }
}

fn subtract(left: Value, right: Value) -> Result<Value> {
    match (&left, &right) {
        (Value::Array(items), Value::Array(gone)) => {
            let items = items.as_slice().iter();
            let kept = items.filter(|item| !gone.as_slice().contains(item));
            Ok(kept.cloned().collect::<Vec<_>>().into())
        }
        _ => match (left.number(), right.number()) {
            (Some(a), Some(b)) => Ok((a - b).into()),
            _ => cannot(&left, &right, "subtracted"),
        },
    }
}

fn multiply(left: Value, right: Value) -> Result<Value> {
    if let (Some(a), Some(b)) = (left.number(), right.number()) {
        return Ok((a * b).into());
    }
    let (text, count) = match (left.text(), right.text()) {
        (Some(text), None) => (text, right.number()),
        (None, Some(text)) => (text, left.number()),
        _ => ("", None),
    };
    if let Some(count) = count {
        if !(count >= 0.0) {
            return Ok(Value::Null);
        }
        if text.len() as f64 * count.floor() > MOST as f64 {
            return fail("Repeat string result too long");
        }
        return Ok(text.repeat(count as usize).into());
    }
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => Ok(Value::Object(merge(left, &right))),
        (left, right) => cannot(&left, &right, "multiplied"),
    }
}
/// The names of both, where objects with the same name are merged too.
fn merge(mut left: std::rc::Rc<Object>, right: &Object) -> std::rc::Rc<Object> {
    let object = std::rc::Rc::make_mut(&mut left);
    for (name, value) in right.iter() {
        let place = object.entry(name);
        *place = match (std::mem::take(place), value) {
            (Value::Object(left), Value::Object(right)) => Value::Object(merge(left, right)),
            _ => value.clone(),
        };
    }
    left
}

fn divide(left: Value, right: Value) -> Result<Value> {
    if let (Some(a), Some(b)) = (left.number(), right.number()) {
        if b == 0.0 {
            return cannot(&left, &right, "divided because the divisor is zero");
        }
        return Ok((a / b).into());
    }
    match (left.text(), right.text()) {
        (Some(text), Some(by)) => Ok(split(text, by)),
        _ => cannot(&left, &right, "divided"),
    }
}
pub fn split(text: &str, by: &str) -> Value {
    if text.is_empty() {
        return Vec::new().into();
    }
    if by.is_empty() {
        let characters = text.chars().map(|c| Value::from(&*c.encode_utf8(&mut [0; 4])));
        return characters.collect::<Vec<_>>().into();
    }
    text.split(by).map(Value::from).collect::<Vec<_>>().into()
}

fn remainder(left: Value, right: Value) -> Result<Value> {
    let (Some(a), Some(b)) = (left.number(), right.number()) else {
        return cannot(&left, &right, "divided (remainder)");
    };
    if a.is_nan() || b.is_nan() {
        return Ok(f64::NAN.into());
    }
    // Both are whole numbers of 64 bits, whose least one is not used.
    let whole = |number: f64| (number as i64).max(-i64::MAX);
    if whole(b) == 0 {
        return cannot(&left, &right, "divided (remainder) because the divisor is zero");
    }
    Ok(((whole(a) % whole(b).abs()) as f64).into())
}

pub fn negate(value: &Value) -> Result<Value> {
    match value.number() {
        Some(number) => Ok((-number).into()),
        None => fail(format!("{} cannot be negated", told(value))),
    }
}

/// The bounds of a slice of LENGTH elements, or nothing if they are no numbers.
fn bounds(from: &Value, to: &Value, length: usize) -> Option<(usize, usize)> {
    let place = |bound: &Value, other: f64, round: fn(f64) -> f64| {
        let bound = match bound {
            Value::Null => other,
            bound => bound.number()?,
        };
        let bound = if bound < 0.0 { bound + length as f64 } else { bound };
        let bound = if bound.is_nan() { other } else { bound };
        Some(round(bound).clamp(0.0, length as f64) as usize)
    };
    let from = place(from, 0.0, f64::floor)?;
    let to = place(to, length as f64, f64::ceil)?;
    Some((from, to.max(from)))
}
const NO_BOUNDS: &str = "Array/string slice indices must be integers";

pub fn slice(of: &Value, from: &Value, to: &Value) -> Result<Value> {
    let cut = match of {
        Value::Null => return Ok(Value::Null),
        Value::Array(array) => bounds(from, to, array.as_slice().len())
            .map(|(from, to)| Value::Array(array.slice(from, to))),
        _ => match of.text() {
            Some(text) => bounds(from, to, utf8::count(text.as_bytes())).map(|(from, to)| {
                let from = utf8::place(text, from);
                let to = from + utf8::place(&text[from..], to - utf8::count(text[..from].as_bytes()));
                Value::from(&text[from..to])
            }),
            None => return no_index(of, &Value::Object(Object::default().into())),
        },
    };
    match cut {
        Some(cut) => Ok(cut),
        None => fail(NO_BOUNDS),
    }
}
/// The bounds that a path has for a slice.
pub fn slice_key(from: Value, to: Value) -> Value {
    let mut key = Object::with_capacity(2);
    key.insert("start".into(), from);
    key.insert("end".into(), to);
    key.into()
}

fn no_index<T>(of: &Value, key: &Value) -> Result<T> {
    let kind = of.kind().name();
    match key.text() {
        Some(name) if name.len() < 30 => {
            fail(format!("Cannot index {kind} with string \"{name}\""))
        }
        _ => fail(format!("Cannot index {kind} with {}", key.kind().name())),
    }
}

/// The place in an array of LENGTH elements, which can be behind its end or, for a negative
/// one, before its start.
fn at(number: f64, length: usize) -> f64 {
    let number = number.floor();
    if number < 0.0 {
        number + length as f64
    } else {
        number
    }
}

#[inline]
pub fn index(of: &Value, key: &Value) -> Result<Value> {
    match (of, key) {
        (Value::Object(object), key) => match key.text_bytes() {
            Some(name) => Ok(object.get(name).cloned().unwrap_or_default()),
            None => no_index(of, key),
        },
        (Value::Array(array), key) => match key {
            Value::Object(bounds) => slice_at(of, bounds),
            Value::Array(part) => Ok(places(array.as_slice(), part.as_slice())),
            _ => match key.number() {
                Some(number) if number.is_nan() => Ok(Value::Null),
                Some(number) => {
                    let at = at(number, array.as_slice().len());
                    let item = if at < 0.0 { None } else { array.as_slice().get(at as usize) };
                    Ok(item.cloned().unwrap_or_default())
                }
                None => no_index(of, key),
            },
        },
        (Value::Null, key) => match key.kind() {
            Kind::String | Kind::Number | Kind::Object => Ok(Value::Null),
            _ => no_index(of, key),
        },
        (_, Value::Object(bounds)) if of.text().is_some() => slice_at(of, bounds),
        _ => no_index(of, key),
    }
}
fn slice_at(of: &Value, key: &Object) -> Result<Value> {
    match (key.get(b"start"), key.get(b"end")) {
        (Some(from), Some(to)) => slice(of, from, to),
        _ => fail(NO_BOUNDS),
    }
}
/// Where the elements of PART are, one after another.
pub fn places(array: &[Value], part: &[Value]) -> Value {
    if part.is_empty() {
        return Vec::new().into();
    }
    let windows = array.windows(part.len()).enumerate();
    let found = windows.filter(|(_, window)| *window == part).map(|(at, _)| at.into());
    found.collect::<Vec<_>>().into()
}

/// What an update does with a value. Nothing is left of it if there is no other one.
type Change<'a> = &'a mut dyn FnMut(Value) -> Result<Option<Value>>;

/// Change the value at a path, and tell whether there still is one. What is missing on the way
/// to it is made, but only for a value.
pub fn update(root: &mut Value, path: &[Value], change: Change<'_>) -> Result<bool> {
    let Some((key, rest)) = path.split_first() else {
        let changed = change(std::mem::take(root))?;
        let there = changed.is_some();
        *root = changed.unwrap_or_default();
        return Ok(there);
    };
    if let Value::Object(bounds) = key {
        if matches!(root, Value::Null | Value::Array(_)) || root.text().is_some() {
            return update_slice(root, bounds, rest, change);
        }
    }
    if let Some(child) = present(root, key) {
        return update(child, rest, change);
    }
    fill(root, key, &mut |new| update(new, rest, change))
}

/// The value in an array or an object, if it is there.
pub fn present<'a>(of: &'a mut Value, key: &Value) -> Option<&'a mut Value> {
    match (of, key.kind()) {
        (Value::Object(object), Kind::String) => {
            std::rc::Rc::make_mut(object).get_mut(key.text()?.as_bytes())
        }
        (Value::Array(array), Kind::Number) => {
            let at = at(key.number()?, array.as_slice().len());
            if at < 0.0 {
                return None;
            }
            array.unshared().get_mut(at as usize)
        }
        _ => None,
    }
}
/// Put what MAKE makes of null in a place that has nothing, and tell whether it made a value.
pub fn fill(
    of: &mut Value,
    key: &Value,
    make: &mut dyn FnMut(&mut Value) -> Result<bool>,
) -> Result<bool> {
    let mut new = index(of, key)?;
    let made = make(&mut new)?;
    if made {
        *child(of, key)? = new;
    }
    Ok(made)
}

/// The value in an array or an object, which is made if it is missing.
pub fn child<'a>(of: &'a mut Value, key: &Value) -> Result<&'a mut Value> {
    let fits = match (&*of, key.kind()) {
        (Value::Null, Kind::String | Kind::Number) => true,
        (Value::Object(_), Kind::String) | (Value::Array(_), Kind::Number) => true,
        (Value::Array(_), Kind::Array) => {
            return fail("Cannot update field at array index of array");
        }
        _ => false,
    };
    if !fits {
        return no_index(of, key);
    }
    if let Value::Null = of {
        *of = match key.kind() {
            Kind::String => Object::default().into(),
            _ => Vec::new().into(),
        };
    }
    match of {
        Value::Object(object) => {
            let name = key.clone().into_text().unwrap_or("".into());
            Ok(std::rc::Rc::make_mut(object).entry(&name))
        }
        Value::Array(array) => {
            let length = array.as_slice().len();
            let at = at(key.number().unwrap_or(0.0), length);
            if at < 0.0 {
                return fail("Out of bounds negative array index");
            }
            if at > MOST as f64 {
                return fail("Array index too large");
            }
            let at = at as usize;
            if at >= length {
                array.to_mut().resize(at + 1, Value::Null);
            }
            Ok(&mut array.unshared()[at])
        }
        _ => no_index(of, key),
    }
}

fn update_slice(
    root: &mut Value,
    key: &Object,
    rest: &[Value],
    change: Change<'_>,
) -> Result<bool> {
    let mut part = slice_at(root, key)?;
    // Whoever asked takes away what is no longer there, all at once at the end.
    if !update(&mut part, rest, change)? {
        return Ok(false);
    }
    if root.text().is_some() {
        return fail("Cannot update string slices");
    }
    let Value::Array(new) = part else {
        return fail("A slice of an array can only be assigned another array");
    };
    let new = new.into_vec();
    if let Value::Null = root {
        *root = Vec::new().into();
    }
    if let Value::Array(array) = root {
        let length = array.as_slice().len();
        let (from, to) = (key.get(b"start"), key.get(b"end"));
        let null = Value::Null;
        let bounds = bounds(from.unwrap_or(&null), to.unwrap_or(&null), length);
        let (from, to) = bounds.unwrap_or((0, 0));
        array.to_mut().splice(from..to, new);
    }
    Ok(true)
}

/// The value at a path. Below a value that is null, all are.
pub fn get(root: &Value, path: &[Value]) -> Result<Value> {
    let mut value = root.clone();
    for (at, key) in path.iter().enumerate() {
        if let (Value::Null, true) = (&value, at > 0) {
            return Ok(Value::Null);
        }
        value = index(&value, key)?;
    }
    Ok(value)
}

pub fn path_of(value: &Value) -> Result<&[Value]> {
    match value.array() {
        Some(path) => Ok(path),
        None => fail("Path must be specified as an array"),
    }
}

/// Take the values at some paths away, all at once.
pub fn delete(root: Value, paths: &Value) -> Result<Value> {
    let Some(paths) = paths.array() else {
        return fail("Paths must be specified as an array");
    };
    let mut lists = Vec::with_capacity(paths.len());
    for path in paths {
        let Some(path) = path.array() else {
            let kind = path.kind().name();
            return fail(format!("Path must be specified as array, not {kind}"));
        };
        lists.push(path);
    }
    if lists.iter().any(|path| path.is_empty()) {
        return Ok(Value::Null);
    }
    let ordered = lists.is_sorted_by(|a, b| order_paths(a, b).is_le());
    if !ordered {
        lists.sort_by(|a, b| order_paths(a, b));
    }
    let mut root = root;
    delete_in(&mut root, &lists)?;
    Ok(root)
}
fn order_paths(a: &[Value], b: &[Value]) -> Ordering {
    let pairs = a.iter().zip(b).map(|(a, b)| a.order(b));
    let unequal = pairs.into_iter().find(|order| order.is_ne());
    unequal.unwrap_or_else(|| a.len().cmp(&b.len()))
}

/// The paths are in order, and none of them is empty.
fn delete_in(of: &mut Value, paths: &[&[Value]]) -> Result<()> {
    if let Value::Null = of {
        return Ok(());
    }
    // First those that go on further down, which leave all others in their places.
    let mut last: Vec<&Value> = Vec::new();
    for group in paths.chunk_by(|a, b| a[0].order(&b[0]).is_eq()) {
        let key = &group[0][0];
        if group[0].len() == 1 {
            last.push(key);
            continue;
        }
        let below: Vec<&[Value]> = group.iter().map(|path| &path[1..]).collect();
        let mut part = index(of, key)?;
        if let Value::Null = part {
            continue;
        }
        if let Value::Object(_) = key {
            delete_in(&mut part, &below)?;
            update(of, std::slice::from_ref(key), &mut |_| Ok(Some(std::mem::take(&mut part))))?;
        } else {
            drop(part);
            delete_in(child(of, key)?, &below)?;
        }
    }
    if last.is_empty() {
        return Ok(());
    }
    let kind = of.kind().name();
    match of {
        Value::Object(object) => {
            for key in &last {
                if key.text().is_none() {
                    let key = key.kind().name();
                    return fail(format!("Cannot delete {key} field of object"));
                }
            }
            let object = std::rc::Rc::make_mut(object);
            // They are in the order of their bytes.
            object.retain(|name| {
                let found = last.binary_search_by(|key| key.text_bytes().cmp(&Some(name)));
                found.is_err()
            });
        }
        Value::Array(array) => {
            let length = array.as_slice().len();
            let mut gone = vec![false; length];
            for key in &last {
                if let Value::Object(part) = key {
                    let (Some(from), Some(to)) = (part.get(b"start"), part.get(b"end")) else {
                        return fail(NO_BOUNDS);
                    };
                    let Some((from, to)) = bounds(from, to, length) else {
                        return fail(NO_BOUNDS);
                    };
                    gone[from..to].fill(true);
                } else if let Some(number) = key.number() {
                    let at = at(number, length);
                    if at >= 0.0 && at < length as f64 {
                        gone[at as usize] = true;
                    }
                } else {
                    let key = key.kind().name();
                    return fail(format!("Cannot delete {key} element of array"));
                }
            }
            let mut gone = gone.into_iter();
            array.to_mut().retain(|_| !gone.next().unwrap_or(false));
        }
        _ => return fail(format!("Cannot delete fields from {kind}")),
    }
    Ok(())
}

/// Whether A has all that B has.
pub fn contains(a: &Value, b: &Value) -> Result<bool> {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            for (name, value) in b.iter() {
                match a.get(name.as_bytes()) {
                    Some(own) if part_of(own, value)? => {}
                    _ => return Ok(false),
                }
            }
            Ok(true)
        }
        (Value::Array(a), Value::Array(b)) => {
            for value in b.as_slice() {
                let mut found = false;
                for own in a.as_slice() {
                    if part_of(own, value)? {
                        found = true;
                        break;
                    }
                }
                if !found {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ if a.kind() == b.kind() => match (a.text(), b.text()) {
            (Some(a), Some(b)) => Ok(a.contains(b)),
            _ => Ok(a == b),
        },
        _ => fail(format!(
            "{} and {} cannot have their containment checked",
            told(a),
            told(b)
        )),
    }
}
/// Values of different kinds inside of others are only not the same.
fn part_of(a: &Value, b: &Value) -> Result<bool> {
    if a.kind() != b.kind() {
        return Ok(false);
    }
    contains(a, b)
}

/// The text of a value, where a string is its own.
pub fn text_of(value: Value) -> Text {
    value.into_text().unwrap_or_else(|other| {
        let mut out = Vec::new();
        Style::default().write(&mut out, &other);
        out[..].into()
    })
}
