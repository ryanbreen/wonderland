//! The functions of the language.
use crate::dates;
use crate::formats;
use crate::input::tell;
use crate::machine::{descend, no_members, Env, Machine, Out, Trail, Way};
use crate::math;
use crate::number;
use crate::object::Object;
use crate::operate::{self, contains, fail, index, told, Result, Stop};
use crate::read;
use crate::regex::{with_all, Wanted};
use crate::tree::{Kind as TreeKind, Node, Tree};
use crate::utf8;
use crate::value::{Kind, Value};
use std::cmp::Ordering;
use std::io::Write as _;

/// A function that makes one value from others.
pub type Native = fn(&Machine, Value, &mut [Value; 4]) -> Result<Value>;

/// A function whose arguments are more than values, or that has any number of outputs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Special {
    Empty,
    Path,
    Range,
    Limit,
    First,
    IsEmpty,
    Repeat,
    Recurse,
    Inputs,
    Environment,
    GetPath,
    Delete,
    Substitute,
    ToStream,
    FromStream,
    SortBy,
    GroupBy,
    UniqueBy,
    MinBy,
    MaxBy,
}

/// An expression that gives null.
pub fn null() -> Tree {
    thread_local! {
        static NULL: Tree =
            Box::leak(Box::new(Node { kind: TreeKind::Literal(Value::Null), need: Some(0) }));
    }
    NULL.with(|tree| *tree)
}

pub fn special(name: &str, count: usize) -> Option<Special> {
    Some(match (name, count) {
        ("empty", 0) => Special::Empty,
        ("path", 1) => Special::Path,
        ("range", 1..=3) => Special::Range,
        ("limit", 2) => Special::Limit,
        ("first", 1) => Special::First,
        ("isempty", 1) => Special::IsEmpty,
        ("repeat", 1) => Special::Repeat,
        ("recurse", 1) => Special::Recurse,
        ("inputs", 0) => Special::Inputs,
        ("env", 0) => Special::Environment,
        ("getpath", 1) => Special::GetPath,
        ("del", 1) => Special::Delete,
        ("sub" | "gsub", 2 | 3) => Special::Substitute,
        ("tostream", 0) => Special::ToStream,
        ("fromstream", 1) => Special::FromStream,
        ("sort_by", 1) => Special::SortBy,
        ("group_by", 1) => Special::GroupBy,
        ("unique_by", 1) => Special::UniqueBy,
        ("min_by", 1) => Special::MinBy,
        ("max_by", 1) => Special::MaxBy,
        _ => return None,
    })
}

/// The functions that are written in the language, by their names and counts of arguments.
const LIBRARY: &[(&str, usize, &str)] = &[
    ("map", 1, "def map(f): [.[] | f];"),
    ("select", 1, "def select(f): if f then . else empty end;"),
    ("recurse", 0, "def recurse: ..;"),
    ("recurse", 2, "def recurse(f; c): def r: ., (f | if c then r else empty end); r;"),
    ("map_values", 1, "def map_values(f): .[] |= f;"),
    ("with_entries", 1, "def with_entries(f): to_entries | [.[] | f] | from_entries;"),
    ("values", 0, "def values: select(. != null);"),
    ("nulls", 0, "def nulls: select(. == null);"),
    ("booleans", 0, "def booleans: select(type == \"boolean\");"),
    ("numbers", 0, "def numbers: select(type == \"number\");"),
    ("strings", 0, "def strings: select(type == \"string\");"),
    ("arrays", 0, "def arrays: select(type == \"array\");"),
    ("objects", 0, "def objects: select(type == \"object\");"),
    ("iterables", 0, "def iterables: select(type | . == \"array\" or . == \"object\");"),
    ("scalars", 0, "def scalars: select(type | . != \"array\" and . != \"object\");"),
    ("finites", 0, "def finites: select(isfinite);"),
    ("normals", 0, "def normals: select(type == \"number\" and isnormal);"),
    ("isfinite", 0, "def isfinite: type == \"number\" and (isinfinite | not);"),
    ("in", 1, "def in(xs): . as $key | xs | has($key);"),
    ("inside", 1, "def inside(xs): . as $part | xs | contains($part);"),
    ("while", 2, "def while(c; f): def w: if c then ., (f | w) else empty end; w;"),
    ("until", 2, "def until(c; f): def u: if c then . else f | u end; u;"),
    ("last", 1, "def last(f): reduce f as $x (null; $x);"),
    ("first", 0, "def first: .[0];"),
    ("last", 0, "def last: .[-1];"),
    ("nth", 1, "def nth($n): .[$n];"),
    (
        "nth",
        2,
        "def nth($n; f): if $n < 0 then error(\"nth doesn't support negative indices\")
            else first(foreach f as $x ($n + 1; . - 1; if . <= 0 then $x else empty end)) end;",
    ),
    ("any", 0, "def any: any(.[]; .);"),
    ("any", 1, "def any(f): any(.[]; f);"),
    ("any", 2, "def any(g; c): isempty(g | c | if . then . else empty end) | not;"),
    ("all", 0, "def all: all(.[]; .);"),
    ("all", 1, "def all(f): all(.[]; f);"),
    ("all", 2, "def all(g; c): isempty(g | c | if . then empty else . end);"),
    ("paths", 0, "def paths: path(..) | if . == [] then empty else . end;"),
    ("paths", 1, "def paths(f): path(.. | if f then . else empty end) | select(. != []);"),
    (
        "pick",
        1,
        "def pick(f): . as $all | reduce path(f) as $p (null; setpath($p; $all | getpath($p)));",
    ),
    (
        "walk",
        1,
        "def walk(f): def w: if type == \"object\" then .[] |= w
            elif type == \"array\" then [.[] | w] else . end | f; w;",
    ),
    (
        "combinations",
        0,
        "def combinations: if length == 0 then [] else
            .[0][] as $first | (.[1:] | combinations) as $rest | [$first] + $rest end;",
    ),
    ("combinations", 1, "def combinations(n): . as $set | [range(n) | $set] | combinations;"),
    ("INDEX", 1, "def INDEX(f): INDEX(.[]; f);"),
    (
        "INDEX",
        2,
        "def INDEX(rows; f): reduce rows as $row ({}; .[$row | f | tostring] = $row);",
    ),
    ("IN", 1, "def IN(s): any(s == .; .);"),
    ("IN", 2, "def IN(g; s): any(g == s; .);"),
    ("JOIN", 2, "def JOIN($by; f): [.[] | [., $by[f]]];"),
    ("JOIN", 3, "def JOIN($by; rows; f): rows | [., $by[f]];"),
    ("JOIN", 4, "def JOIN($by; rows; f; join): rows | [., $by[f]] | join;"),
    ("debug", 1, "def debug(f): (f | debug | empty), .;"),
    (
        "truncate_stream",
        1,
        "def truncate_stream(events): . as $depth | events
            | if .[0] | length > $depth then .[0] |= .[$depth:] else empty end;",
    ),
    ("todate", 0, "def todate: strftime(\"%Y-%m-%dT%H:%M:%SZ\");"),
    ("todateiso8601", 0, "def todateiso8601: strftime(\"%Y-%m-%dT%H:%M:%SZ\");"),
    ("fromdate", 0, "def fromdate: strptime(\"%Y-%m-%dT%H:%M:%SZ\") | mktime;"),
    ("fromdateiso8601", 0, "def fromdateiso8601: strptime(\"%Y-%m-%dT%H:%M:%SZ\") | mktime;"),
];
pub fn library(name: &str, count: usize) -> Option<&'static str> {
    let found = LIBRARY.iter().find(|entry| entry.0 == name && entry.1 == count);
    found.map(|entry| entry.2)
}

/// All others, whose arguments are values.
const NATIVE: &[(&str, usize, Native)] = &[
    ("not", 0, |_, value, _| Ok((!value.is_true()).into())),
    ("length", 0, |_, value, _| length(&value)),
    ("utf8bytelength", 0, |_, value, _| match value.text() {
        Some(text) => Ok(text.len().into()),
        None => fail(format!("{} only strings have UTF-8 byte length", told(&value))),
    }),
    ("keys", 0, |_, value, _| keys(&value, true)),
    ("keys_unsorted", 0, |_, value, _| keys(&value, false)),
    ("has", 1, |_, value, with| has(&value, &with[0])),
    ("contains", 1, |_, value, with| Ok(contains(&value, &with[0])?.into())),
    ("add", 0, |_, value, _| add(value)),
    ("type", 0, |_, value, _| Ok(value.kind().name().into())),
    ("tostring", 0, |_, value, _| Ok(operate::text_of(value).into())),
    ("tojson", 0, |_, value, _| written(value, "json")),
    ("tonumber", 0, |_, value, _| to_number(value)),
    ("fromjson", 0, |_, value, _| match value.text() {
        Some(text) => parsed(text),
        None => fail(format!("{} only strings can be parsed", told(&value))),
    }),
    ("format", 1, |_, value, with| match with[0].text() {
        Some(format) => written(value, format),
        None => fail(format!("{} is not a valid format", told(&with[0]))),
    }),
    ("error", 0, |_, value, _| Err(Stop::Error(value))),
    ("error", 1, |_, _, with| Err(Stop::Error(std::mem::take(&mut with[0])))),
    ("halt", 0, |_, _, _| Err(Stop::Exit(0))),
    ("halt_error", 0, |_, value, _| halt(&value, &5.0.into())),
    ("halt_error", 1, |_, value, with| halt(&value, &with[0])),
    ("to_entries", 0, |_, value, _| to_entries(&value)),
    ("from_entries", 0, |_, value, _| from_entries(&value)),
    ("reverse", 0, |_, value, _| reverse(value)),
    ("sort", 0, |_, value, _| sort(value)),
    ("unique", 0, |_, value, _| unique(value)),
    ("min", 0, |_, value, _| extreme(&value, Ordering::Less)),
    ("max", 0, |_, value, _| extreme(&value, Ordering::Greater)),
    ("flatten", 0, |_, value, _| flatten(&value, 1e9)),
    ("flatten", 1, |_, value, with| match with[0].number() {
        Some(depth) if depth < 0.0 => fail("flatten depth must not be negative"),
        Some(depth) => flatten(&value, depth),
        None => fail("flatten depth must not be negative"),
    }),
    ("join", 1, |_, value, with| join(&value, &with[0])),
    ("transpose", 0, |_, value, _| transpose(&value)),
    ("bsearch", 1, |_, value, with| search(&value, &with[0])),
    ("setpath", 2, |_, mut value, with| {
        let Some(path) = with[0].array() else {
            return fail("Path must be specified as an array");
        };
        let path = path.to_vec();
        operate::update(&mut value, &path, &mut |_| Ok(Some(std::mem::take(&mut with[1]))))?;
        Ok(value)
    }),
    ("delpaths", 1, |_, value, with| operate::delete(value, &with[0])),
    ("ascii_downcase", 0, |_, value, _| cased(value, |text| text.make_ascii_lowercase())),
    ("ascii_upcase", 0, |_, value, _| cased(value, |text| text.make_ascii_uppercase())),
    ("explode", 0, |_, value, _| match value.text() {
        Some(text) => {
            let codes = text.chars().map(|c| Value::from(f64::from(u32::from(c))));
            Ok(codes.collect::<Vec<_>>().into())
        }
        None => fail("explode input must be a string"),
    }),
    ("implode", 0, |_, value, _| implode(&value)),
    ("startswith", 1, |_, value, with| match (value.text(), with[0].text()) {
        (Some(text), Some(start)) => Ok(text.starts_with(start).into()),
        _ => fail("startswith() requires string inputs"),
    }),
    ("endswith", 1, |_, value, with| match (value.text(), with[0].text()) {
        (Some(text), Some(end)) => Ok(text.ends_with(end).into()),
        _ => fail("endswith() requires string inputs"),
    }),
    ("ltrimstr", 1, |_, value, with| {
        let rest = value.text().zip(with[0].text()).and_then(|(a, b)| a.strip_prefix(b));
        Ok(rest.map(Value::from).unwrap_or(value))
    }),
    ("rtrimstr", 1, |_, value, with| {
        let rest = value.text().zip(with[0].text()).and_then(|(a, b)| a.strip_suffix(b));
        Ok(rest.map(Value::from).unwrap_or(value))
    }),
    ("split", 1, |_, value, with| match (value.text(), with[0].text()) {
        (Some(text), Some(by)) => Ok(operate::split(text, by)),
        _ => fail("split input and separator must be strings"),
    }),
    ("indices", 1, |_, value, with| indices(&value, &with[0])),
    ("index", 1, |_, value, with| end_of(indices(&value, &with[0])?, false)),
    ("rindex", 1, |_, value, with| end_of(indices(&value, &with[0])?, true)),
    ("test", 1, |machine, value, with| machine.patterns.test(&value, &with[0], None)),
    ("test", 2, |machine, value, with| {
        machine.patterns.test(&value, &with[0], Some(&with[1]))
    }),
    ("split", 2, |machine, value, with| machine.patterns.split(&value, &with[0], &with[1])),
    ("strptime", 1, |_, value, with| dates::strptime(&value, &with[0])),
    ("strftime", 1, |_, value, with| dates::strftime(&value, &with[0], false)),
    ("strflocaltime", 1, |_, value, with| dates::strftime(&value, &with[0], true)),
    ("mktime", 0, |_, value, _| dates::mktime(&value)),
    ("gmtime", 0, |_, value, _| dates::split(&value, false)),
    ("localtime", 0, |_, value, _| dates::split(&value, true)),
    ("now", 0, |_, _, _| Ok(dates::now())),
    ("input", 0, |machine, _, _| match machine.inputs.borrow_mut().next()? {
        Some(value) => Ok(value),
        None => fail("break"),
    }),
    ("input_filename", 0, |machine, _, _| Ok(machine.inputs.borrow().file_name())),
    ("input_line_number", 0, |machine, _, _| {
        Ok(machine.inputs.borrow_mut().line_number().into())
    }),
    ("debug", 0, |machine, value, _| {
        let mut line = Vec::new();
        machine.notes.write(&mut line, &vec!["DEBUG:".into(), value.clone()].into());
        line.push(b'\n');
        let _ = bu_sys::messages().write_all(&line);
        Ok(value)
    }),
    ("stderr", 0, |_, value, _| {
        tell(&value, "");
        Ok(value)
    }),
    ("infinite", 0, |_, _, _| Ok(f64::INFINITY.into())),
    ("nan", 0, |_, _, _| Ok(f64::NAN.into())),
    ("isinfinite", 0, |_, value, _| Ok(value.number().is_some_and(f64::is_infinite).into())),
    ("isnan", 0, |_, value, _| Ok(value.number().is_some_and(f64::is_nan).into())),
    ("isnormal", 0, |_, value, _| Ok(value.number().is_some_and(f64::is_normal).into())),
    // What is not less than zero, in the order of all values, is its own absolute value.
    ("abs", 0, |_, value, _| match value.order(&0.0.into()) {
        Ordering::Less if !value.number().is_some_and(f64::is_nan) => operate::negate(&value),
        _ => Ok(value),
    }),
    ("get_search_list", 0, |machine, _, _| Ok(machine.search.clone())),
    ("get_prog_origin", 0, |machine, _, _| Ok(machine.origin.clone())),
    ("get_jq_origin", 0, |_, _, _| Ok(crate::modules::own_directory())),
    ("modulemeta", 0, |machine, value, _| match value.text() {
        Some(name) => crate::modules::about(machine, name),
        None => fail("modulemeta input module name must be a string"),
    }),
    ("builtins", 0, |_, _, _| Ok(names())),
];

/// Those that make an array of what is an output each.
const EACH: &[(&str, usize, Native)] = &[
    ("match", 1, |machine, value, with| {
        machine.patterns.matches(&value, &with[0], None, Wanted::Matches)
    }),
    ("match", 2, |machine, value, with| {
        machine.patterns.matches(&value, &with[0], Some(&with[1]), Wanted::Matches)
    }),
    ("capture", 1, |machine, value, with| {
        machine.patterns.matches(&value, &with[0], None, Wanted::Names)
    }),
    ("capture", 2, |machine, value, with| {
        machine.patterns.matches(&value, &with[0], Some(&with[1]), Wanted::Names)
    }),
    ("scan", 1, |machine, value, with| {
        machine.patterns.matches(&value, &with[0], Some(&"g".into()), Wanted::Scan)
    }),
    ("scan", 2, |machine, value, with| {
        let flags = with_all(&with[1])?;
        machine.patterns.matches(&value, &with[0], Some(&flags), Wanted::Scan)
    }),
    ("splits", 1, |machine, value, with| {
        machine.patterns.split(&value, &with[0], &Value::Null)
    }),
    ("splits", 2, |machine, value, with| machine.patterns.split(&value, &with[0], &with[1])),
];

fn find(list: &[(&str, usize, Native)], name: &str, count: usize) -> Option<Native> {
    list.iter().find(|entry| entry.0 == name && entry.1 == count).map(|entry| entry.2)
}
pub fn native(name: &str, count: usize) -> Option<Native> {
    find(NATIVE, name, count).or_else(|| find(math::FUNCTIONS, name, count))
}
pub fn each(name: &str, count: usize) -> Option<Native> {
    find(EACH, name, count)
}

/// The names of all functions, with their counts of arguments.
fn names() -> Value {
    let natives = NATIVE.iter().chain(EACH).chain(math::FUNCTIONS);
    let mut names: Vec<(&str, usize)> = natives.map(|entry| (entry.0, entry.1)).collect();
    names.extend(LIBRARY.iter().map(|entry| (entry.0, entry.1)));
    for name in [
        "empty", "path", "range", "limit", "first", "isempty", "repeat", "recurse", "inputs",
        "env", "getpath", "del", "sub", "gsub", "tostream", "fromstream", "sort_by", "group_by",
        "unique_by", "min_by", "max_by",
    ] {
        names.extend((0..4).filter(|count| special(name, *count).is_some()).map(|c| (name, c)));
    }
    let names = names.iter().map(|(name, count)| Value::from(format!("{name}/{count}")));
    names.collect::<Vec<_>>().into()
}

fn written(value: Value, format: &str) -> Result<Value> {
    let mut text = String::new();
    formats::add(&mut text, Some(format), value)?;
    Ok(text.into())
}

fn length(value: &Value) -> Result<Value> {
    Ok(match value {
        Value::Null => 0.0.into(),
        Value::Array(array) => array.as_slice().len().into(),
        Value::Object(object) => object.len().into(),
        _ => match (value.text(), value.number()) {
            (Some(text), _) => utf8::count(text.as_bytes()).into(),
            (_, Some(number)) => number.abs().into(),
            _ => return fail(format!("{} has no length", told(value))),
        },
    })
}

fn keys(value: &Value, sorted: bool) -> Result<Value> {
    match value {
        Value::Object(object) if sorted => {
            let names = object.sorted().into_iter().map(|entry| entry.0.clone().into());
            Ok(names.collect::<Vec<Value>>().into())
        }
        Value::Object(object) => {
            let names = object.iter().map(|entry| entry.0.clone().into());
            Ok(names.collect::<Vec<Value>>().into())
        }
        Value::Array(array) => {
            Ok((0..array.as_slice().len()).map(Value::from).collect::<Vec<_>>().into())
        }
        _ => fail(format!("{} has no keys", told(value))),
    }
}

fn has(value: &Value, key: &Value) -> Result<Value> {
    match (value, key.text_bytes(), key.number()) {
        (Value::Object(object), Some(name), _) => Ok(object.get(name).is_some().into()),
        (Value::Null, Some(_), _) | (Value::Null, _, Some(_)) => Ok(false.into()),
        (Value::Array(array), _, Some(at)) => {
            Ok((at >= 0.0 && at < array.as_slice().len() as f64).into())
        }
        _ => fail(format!(
            "Cannot check whether {} has a {} key",
            value.kind().name(),
            key.kind().name()
        )),
    }
}

/// The values in an array or an object.
fn members(value: &Value) -> Result<Vec<Value>> {
    match value {
        Value::Array(array) => Ok(array.as_slice().to_vec()),
        Value::Object(object) => Ok(object.iter().map(|entry| entry.1.clone()).collect()),
        other => no_members(other),
    }
}

fn add(value: Value) -> Result<Value> {
    let mut sum = Value::Null;
    let items = match value {
        Value::Array(array) => array.into_vec(),
        other => members(&other)?,
    };
    // The first one can be the result, but only if nobody else has it.
    for item in items {
        sum = operate::add(sum, item)?;
    }
    Ok(sum)
}

fn parsed(text: &str) -> Result<Value> {
    // The words for numbers that are none are not JSON, but they are read all the same.
    match read::parse(text) {
        Ok(value) => Ok(value),
        Err(reason) => fail(reason),
    }
}
fn to_number(value: Value) -> Result<Value> {
    if value.number().is_some() {
        return Ok(value);
    }
    let Some(text) = value.text() else {
        return fail(format!("{} cannot be parsed as a number", told(&value)));
    };
    if let Some(number) = number::canonical(text.as_bytes()) {
        return Ok(number);
    }
    let number = parsed(text)?;
    if number.number().is_none() {
        return fail(format!("{} cannot be parsed as a number", told(&value)));
    }
    Ok(number)
}

fn halt(value: &Value, status: &Value) -> Result<Value> {
    let Some(status) = status.number() else {
        return fail(format!("{} halt_error/1: number required", told(value)));
    };
    if !matches!(value, Value::Null) {
        tell(value, "\n");
    }
    Err(Stop::Exit(status as i64 as u8))
}

fn to_entries(value: &Value) -> Result<Value> {
    let entry = |key: Value, value: &Value| {
        let mut entry = Object::with_capacity(2);
        entry.insert("key".into(), key);
        entry.insert("value".into(), value.clone());
        Value::from(entry)
    };
    match value {
        Value::Object(object) => {
            let entries = object.iter().map(|(name, value)| entry(name.clone().into(), value));
            Ok(entries.collect::<Vec<_>>().into())
        }
        Value::Array(array) => {
            let entries = array.as_slice().iter().enumerate();
            Ok(entries.map(|(at, value)| entry(at.into(), value)).collect::<Vec<_>>().into())
        }
        _ => fail(format!("{} has no keys", told(value))),
    }
}

fn from_entries(value: &Value) -> Result<Value> {
    let mut object = Object::default();
    for entry in members(value)? {
        let mut key = Value::Null;
        for name in ["key", "name", "Name", "Key"] {
            key = index(&entry, &name.into())?;
            if key.is_true() {
                break;
            }
            key = Value::Null;
        }
        let name = if has(&entry, &"value".into())?.is_true() { "value" } else { "Value" };
        let found = index(&entry, &name.into())?;
        match key.into_text() {
            Ok(name) => object.insert(name, found),
            Err(key) => return fail(format!("Cannot use {} as object key", told(&key))),
        }
    }
    Ok(object.into())
}

fn reverse(value: Value) -> Result<Value> {
    match value {
        Value::Null => Ok(Vec::new().into()),
        Value::Array(array) => {
            let mut items = array.into_vec();
            items.reverse();
            Ok(items.into())
        }
        value => match length(&value)?.number() {
            Some(0.0) => Ok(Vec::new().into()),
            // The first of its elements is asked for, and there is none.
            _ => index(&value, &0.0.into()),
        },
    }
}

fn array_of(value: Value) -> Result<Vec<Value>> {
    match value {
        Value::Array(array) => Ok(array.into_vec()),
        value => fail(format!("{} cannot be sorted, as it is not an array", told(&value))),
    }
}
fn sort(value: Value) -> Result<Value> {
    let mut items = array_of(value)?;
    items.sort_by(Value::order);
    Ok(items.into())
}
fn unique(value: Value) -> Result<Value> {
    let mut items = match value {
        Value::Array(array) => array.into_vec(),
        value => {
            let own = |item| Ok(vec![item].into());
            return not_both(&value, own, "sorted, as they are not both arrays");
        }
    };
    items.sort_by(Value::order);
    items.dedup_by(|b, a| !is_nan(a) && a.order(b).is_eq());
    Ok(items.into())
}
/// The message about a value that is no array, and the keys of its elements, each a list.
fn not_both<T>(
    value: &Value,
    mut key: impl FnMut(Value) -> Result<Value>,
    what: &str,
) -> Result<T> {
    let mut keys = Vec::new();
    for item in members(value)? {
        keys.push(key(item)?);
    }

    fail(format!("{} and {} cannot be {what}", told(value), told(&keys.into())))
}
fn is_nan(value: &Value) -> bool {
    matches!(value, Value::Number(number) if number.is_nan())
}

fn extreme(value: &Value, wanted: Ordering) -> Result<Value> {
    let Some(items) = value.array() else {
        let value = told(value);
        return fail(format!("{value} and {value} cannot be iterated over"));
    };
    let mut best = Value::Null;
    for (at, item) in items.iter().enumerate() {
        let order = item.order(&best);
        // The last one of the greatest, and the first one of the least.
        if at == 0 || order == wanted || order.is_eq() && wanted == Ordering::Greater {
            best = item.clone();
        }
    }
    Ok(best)
}

fn flatten(value: &Value, depth: f64) -> Result<Value> {
    fn all(items: Vec<Value>, depth: f64, out: &mut Vec<Value>) {
        for item in items {
            match item {
                Value::Array(array) if depth != 0.0 => all(array.into_vec(), depth - 1.0, out),
                item => out.push(item),
            }
        }
    }
    let mut out = Vec::new();
    all(members(value)?, depth, &mut out);
    Ok(out.into())
}

fn join(value: &Value, by: &Value) -> Result<Value> {
    let mut sum = Value::Null;
    for (at, item) in members(value)?.into_iter().enumerate() {
        sum = match at {
            0 => "".into(),
            _ => operate::add(sum, by.clone())?,
        };
        let item = match item {
            Value::Null => "".into(),
            item if matches!(item.kind(), Kind::Boolean | Kind::Number) => {
                operate::text_of(item).into()
            }
            item => item,
        };
        sum = operate::add(sum, item)?;
    }
    Ok(if let Value::Null = sum { "".into() } else { sum })
}

fn transpose(value: &Value) -> Result<Value> {
    let rows = members(value)?;
    let mut most = f64::NAN;
    for row in &rows {
        // Even that of a number, which has no elements, however long it is.
        most = most.max(length(row)?.number().unwrap_or(0.0));
    }
    let mut columns = Vec::new();
    let columned = |at: usize| (at as f64) < most || at == 0 && most.is_nan() && !rows.is_empty();
    for at in (0..).take_while(|at| columned(*at)) {
        let column: Result<Vec<Value>> = rows.iter().map(|row| index(row, &at.into())).collect();
        columns.push(column?.into());
    }
    Ok(columns.into())
}

/// Where a value is in a sorted array, or minus one and where it would be.
fn search(value: &Value, wanted: &Value) -> Result<Value> {
    let Some(items) = value.array() else {
        return match length(value)?.number() {
            Some(0.0) if value.text().is_none() => Ok((-1.0).into()),
            _ => index(value, &0.0.into()),
        };
    };
    // The middle first, which decides which one of several equal elements it is.
    let (mut from, mut to) = (0, items.len());
    while from < to {
        let at = (from + to - 1) / 2;
        match items[at].order(wanted) {
            Ordering::Less => from = at + 1,
            Ordering::Equal => return Ok(at.into()),
            Ordering::Greater => to = at,
        }
    }
    Ok((-1.0 - from as f64).into())
}

fn cased(value: Value, change: fn(&mut str)) -> Result<Value> {
    match value.into_text() {
        Ok(text) => {
            let mut text = text.as_str().to_string();
            change(&mut text);
            Ok(text.into())
        }
        Err(_) => fail("explode input must be a string"),
    }
}

fn implode(value: &Value) -> Result<Value> {
    let Some(codes) = value.array() else {
        return fail("implode input must be an array");
    };
    let mut text = String::with_capacity(codes.len());
    for code in codes {
        let Some(code) = code.number() else {
            return fail(format!(
                "{} can't be imploded, unicode codepoint needs to be numeric",
                told(code)
            ));
        };
        let code = if (0.0..1_114_112.0).contains(&code) { code as u32 } else { u32::MAX };
        text.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
    }
    Ok(text.into())
}

fn indices(value: &Value, wanted: &Value) -> Result<Value> {
    if let (Some(text), Some(part)) = (value.text(), wanted.text()) {
        if part.is_empty() {
            return Ok(Vec::new().into());
        }
        let ascii = text.is_ascii();
        let mut all = Vec::new();
        let (mut from, mut at, mut count) = (0, 0, 0);
        while let Some(found) = text[from..].find(part) {
            let place = from + found;
            count += if ascii { place - at } else { utf8::count(&text.as_bytes()[at..place]) };
            at = place;
            all.push(count.into());
            from = place + text[place..].chars().next().map_or(1, char::len_utf8);
        }
        return Ok(all.into());
    }
    match (value, wanted) {
        (Value::Array(array), Value::Array(part)) => {
            Ok(operate::places(array.as_slice(), part.as_slice()))
        }
        (Value::Array(array), wanted) => {
            Ok(operate::places(array.as_slice(), std::slice::from_ref(wanted)))
        }
        _ => index(value, wanted),
    }
}
/// The first or the last one of an array, if it is one.
fn end_of(value: Value, last: bool) -> Result<Value> {
    match value {
        Value::Null => Ok(Value::Null),
        value => index(&value, &(if last { -1.0 } else { 0.0 }).into()),
    }
}

impl Machine {
    pub fn special<W: Way>(
        &self,
        special: Special,
        trees: &[Tree],
        env: &Env,
        value: Value,
        way: W,
        out: Out<'_, W>,
    ) -> Result<()> {
        let result = match special {
            Special::Empty => return Ok(()),
            Special::Path => {
                let root = Trail::new(&value);
                return self.run(trees[0], env, value, root, &mut |value, trail| {
                    let path = trail.path(&value)?.into();
                    let way = way.clone().computed(&path);
                    out(path, way)
                });
            }
            Special::Range => return self.range(trees, env, value, way, out),
            Special::Limit => {
                return self.run(trees[0], env, value.clone(), (), &mut |count, ()| {
                    let Some(count) = count.number() else {
                        // Every number is less than a string.
                        return self.run(trees[1], env, value.clone(), way.clone(), out);
                    };
                    if count > 0.0 {
                        return self.some(count, trees[1], env, value.clone(), way.clone(), out);
                    }
                    if count == 0.0 {
                        return Ok(());
                    }
                    self.run(trees[1], env, value.clone(), way.clone(), out)
                });
            }
            Special::First => return self.some(1.0, trees[0], env, value, way, out),
            Special::IsEmpty => self.first(trees[0], env, value)?.is_none().into(),
            Special::Repeat => loop {
                self.run(trees[0], env, value.clone(), way.clone(), out)?;
            },
            Special::Recurse => return self.recurse(trees[0], env, value, way, out),
            Special::Inputs => {
                loop {
                    // What comes next can ask for an input too.
                    let next = self.inputs.borrow_mut().next()?;
                    let Some(value) = next else { return Ok(()) };
                    let way = way.clone().computed(&value);
                    out(value, way)?;
                }
            }
            Special::Environment => self.environment.get_or_init(environment).clone(),
            Special::GetPath => {
                return self.run(trees[0], env, value.clone(), (), &mut |path, ()| {
                    let keys = operate::path_of(&path)?;
                    let result = operate::get(&value, keys)?;
                    let mut way = way.clone();
                    if W::KNOWN {
                        let mut at = value.clone();
                        for key in keys {
                            let next = match at {
                                Value::Null => Value::Null,
                                _ => index(&at, key)?,
                            };
                            way.enter(&at, key)?;
                            way = way.step(key, &next);
                            at = next;
                        }
                    }
                    out(result, way)
                });
            }
            Special::Delete => {
                let mut paths: Vec<Value> = Vec::new();
                let root = Trail::new(&value);
                self.run(trees[0], env, value.clone(), root, &mut |value, trail| {
                    paths.push(trail.path(&value)?.into());
                    Ok(())
                })?;
                operate::delete(value, &paths.into())?
            }
            Special::Substitute => return self.substitute(trees, env, value, way, out),
            Special::ToStream => {
                return events(&value, &mut Vec::new(), true, &mut |event| {
                    let way = way.clone().computed(&event);
                    out(event, way)
                });
            }
            Special::FromStream => return self.from_events(trees[0], env, value, way, out),
            Special::SortBy | Special::GroupBy | Special::UniqueBy => {
                let sorted = self.sorted(trees[0], env, value)?;
                let same = |a: &(Value, Value), b: &(Value, Value)| {
                    !is_nan(&a.0) && a.0.order(&b.0).is_eq()
                };
                match special {
                    Special::SortBy => {
                        sorted.into_iter().map(|entry| entry.1).collect::<Vec<_>>().into()
                    }
                    Special::UniqueBy => {
                        let mut sorted = sorted;
                        sorted.dedup_by(|b, a| same(a, b));
                        sorted.into_iter().map(|entry| entry.1).collect::<Vec<_>>().into()
                    }
                    _ => {
                        let groups = sorted.chunk_by(same).map(|group| {
                            group.iter().map(|entry| entry.1.clone()).collect::<Vec<_>>().into()
                        });
                        groups.collect::<Vec<Value>>().into()
                    }
                }
            }
            Special::MinBy | Special::MaxBy => {
                let mut best: Option<(Value, Value)> = None;
                for item in self.listed(trees[0], env, value, "iterated over")? {
                    let key = self.key(trees[0], env, &item)?;
                    let better = match &best {
                        None => true,
                        // nan comes before itself too.
                        Some((held, _)) if is_nan(&key) && is_nan(held) => special == Special::MinBy,
                        Some((least, _)) if special == Special::MinBy => key.order(least).is_lt(),
                        Some((most, _)) => key.order(most).is_ge(),
                    };
                    if better {
                        best = Some((key, item));
                    }
                }
                best.map(|entry| entry.1).unwrap_or_default()
            }
        };
        let way = way.computed(&result);
        out(result, way)
    }

    fn range<W: Way>(
        &self,
        trees: &[Tree],
        env: &Env,
        value: Value,
        way: W,
        out: Out<'_, W>,
    ) -> Result<()> {
        let number = |value: &Value| match value.number() {
            Some(number) => Ok(number),
            None => fail("Range bounds must be numeric"),
        };
        let mut count = |from: f64, to: f64, by: f64| {
            let mut at = from;
            while if by > 0.0 { at < to } else { by < 0.0 && at > to } {
                let value = Value::Number(at);
                let way = way.clone().computed(&value);
                out(value, way)?;
                at += by;
            }
            Ok(())
        };
        let (from, to, by) = match trees {
            [to] => (null(), *to, null()),
            [from, to] => (*from, *to, null()),
            _ => (trees[0], trees[1], trees[2]),
        };
        self.run(from, env, value.clone(), (), &mut |from, ()| {
            let from = if trees.len() == 1 { 0.0 } else { number(&from)? };
            self.run(to, env, value.clone(), (), &mut |to, ()| {
                let to = number(&to)?;
                self.run(by, env, value.clone(), (), &mut |by, ()| {
                    let by = if trees.len() < 3 { 1.0 } else { number(&by)? };
                    count(from, to, by)
                })
            })
        })
    }

    /// The first outputs, at least one.
    fn some<W: Way>(
        &self,
        count: f64,
        tree: Tree,
        env: &Env,
        value: Value,
        way: W,
        out: Out<'_, W>,
    ) -> Result<()> {
        let label = self.label();
        let mut left = count;
        let result = self.run(tree, env, value, way, &mut |value, way| {
            left -= 1.0;
            out(value, way)?;
            if left > 0.0 {
                return Ok(());
            }
            Err(Stop::Break(label))
        });
        match result {
            Err(Stop::Break(this)) if this == label => Ok(()),
            result => result,
        }
    }

    fn recurse<W: Way>(
        &self,
        tree: Tree,
        env: &Env,
        value: Value,
        way: W,
        out: Out<'_, W>,
    ) -> Result<()> {
        // The members of a value are what this is mostly asked for.
        if let TreeKind::Try(Node { kind: TreeKind::Iterate(of), .. }, None) = &tree.kind {
            if matches!(of.kind, TreeKind::Identity) {
                return descend(value, way, out);
            }
        }
        self.check()?;
        let (mut value, mut way) = (value, way);
        while tree.need == Some(0) {
            out(value.clone(), way.clone())?;
            (value, way) = self.one(tree, env, value, way)?;
        }
        out(value.clone(), way.clone())?;
        self.run(tree, env, value, way, &mut |value, way| self.recurse(tree, env, value, way, out))
    }

    fn substitute<W: Way>(
        &self,
        trees: &[Tree],
        env: &Env,
        value: Value,
        way: W,
        out: Out<'_, W>,
    ) -> Result<()> {
        let (by, flags) = (trees[1], trees[2]);
        self.run(trees[0], env, value.clone(), (), &mut |pattern, ()| {
            self.run(flags, env, value.clone(), (), &mut |flags, ()| {
                let results = self.patterns.substitute(&value, &pattern, &flags, |names, give| {
                    self.run(by, env, names, (), &mut |new, ()| give(new))
                })?;
                for result in results {
                    let way = way.clone().computed(&result);
                    out(result, way)?;
                }
                Ok(())
            })
        })
    }

    /// Put together what `tostream` took apart.
    fn from_events<W: Way>(
        &self,
        tree: Tree,
        env: &Env,
        value: Value,
        way: W,
        out: Out<'_, W>,
    ) -> Result<()> {
        let mut whole = Value::Null;
        self.run(tree, env, value, (), &mut |event, ()| {
            let path = index(&event, &0.0.into())?;
            let Some(path) = path.array() else {
                return fail("Path must be specified as an array");
            };
            let leaf = has(&event, &1.0.into())?.is_true();
            let depth = path.len();
            if leaf {
                let mut value = index(&event, &1.0.into())?;
                let set = &mut |_| Ok(Some(std::mem::take(&mut value)));
                operate::update(&mut whole, path, set)?;
            }
            if depth == 0 && leaf || depth == 1 && !leaf {
                let whole = std::mem::take(&mut whole);
                let way = way.clone().computed(&whole);
                return out(whole, way);
            }
            Ok(())
        })
    }

    /// What an element is sorted by: one value, or an array of all of them.
    fn key(&self, tree: Tree, env: &Env, item: &Value) -> Result<Value> {
        match tree.need {
            Some(0) => self.plain(tree, env, item),
            _ => self.collect(tree, env, item.clone()),
        }
    }
    fn sorted(&self, tree: Tree, env: &Env, value: Value) -> Result<Vec<(Value, Value)>> {
        let mut entries = Vec::new();
        for item in self.listed(tree, env, value, "sorted, as they are not both arrays")? {
            entries.push((self.key(tree, env, &item)?, item));
        }
        entries.sort_by(|a, b| a.0.order(&b.0));
        Ok(entries)
    }
    /// The elements of an array.
    fn listed(&self, tree: Tree, env: &Env, value: Value, what: &str) -> Result<Vec<Value>> {
        match value {
            Value::Array(array) => Ok(array.into_vec()),
            other => not_both(&other, |item| self.collect(tree, env, item), what),
        }
    }
}

fn environment() -> Value {
    let mut all = Object::default();
    for (name, value) in std::env::vars_os() {
        let text = |text: std::ffi::OsString| text.as_encoded_bytes().into();
        all.insert(text(name), crate::value::Text::into(text(value)));
    }
    all.into()
}

/// The events of `--stream` for a value.
fn events(
    value: &Value,
    path: &mut Vec<Value>,
    top: bool,
    out: &mut dyn FnMut(Value) -> Result<()>,
) -> Result<()> {
    let mut last = None;
    match value {
        Value::Array(array) => {
            for (at, item) in array.as_slice().iter().enumerate() {
                path.push(at.into());
                events(item, path, false, out)?;
                last = path.pop();
            }
        }
        Value::Object(object) => {
            for (name, item) in object.iter() {
                path.push(name.clone().into());
                events(item, path, false, out)?;
                last = path.pop();
            }
        }
        _ => {}
    }
    let _ = top;
    let Some(last) = last else {
        return out(vec![path.clone().into(), value.clone()].into());
    };
    path.push(last);
    let end = vec![path.clone().into()].into();
    path.pop();
    out(end)
}
