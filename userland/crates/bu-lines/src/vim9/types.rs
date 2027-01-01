//! The types of Vim9 script: Vim's reference manual, vim9.txt, vim9-types.
use super::classes::Class;
use crate::value::{Special, Value};
use std::{cell::Cell, rc::Rc};

/// How deep a type goes at most.
const DEPTH: usize = 50;
/// How many lists a look at one value goes through. One list can be in another many times, and
/// that in the next.
const LISTS: usize = 1 << 22;
thread_local! {
    static LOOKED: Cell<usize> = const { Cell::new(0) };
}
/// Whether a look at the items of a value can go into one more list.
fn may_look(depth: usize) -> bool {
    crate::value::count_step();
    LOOKED.with(|looked| {
        looked.set(if depth == 0 { 1 } else { looked.get() + 1 });
        looked.get() < LISTS
    })
}

#[derive(Clone, Debug, Default)]
pub(crate) enum Type {
    Any,
    /// That of an empty list's items, or of an argument that nothing is known about.
    #[default]
    Unknown,
    Void,
    /// The type of null, which fits where any of the values with a null is wanted.
    Null,
    Bool,
    Number,
    /// The type of a variable, or of what a function gives, that began as 0, 1, or an answer
    /// such as that of exists(). It is a number that can go where a bool is wanted.
    Truth,
    Float,
    Text,
    Blob,
    Job,
    Channel,
    List(Rc<Type>),
    Dict(Rc<Type>),
    Function(Rc<Signature>),
    Object(Option<Rc<Class>>),
    Class(Option<Rc<Class>>),
    /// A name that stands for another type, where a value is wanted.
    Alias(Rc<Alias>),
}
/// The name of a type that :type made.
#[derive(Clone, Debug)]
pub(crate) struct Alias {
    pub name: Vec<u8>,
    pub kind: Type,
}

/// What a function takes and gives back.
#[derive(Clone, Debug)]
pub(crate) struct Signature {
    pub params: Vec<Type>,
    /// How many arguments a call has at least.
    pub least: usize,
    /// Whether the last parameter is a list of all arguments that are left.
    pub rest: bool,
    /// Whether anything is known about the parameters.
    pub known: bool,
    pub returns: Type,
}
impl Signature {
    /// A function about which only this much is known.
    pub fn open(returns: Type) -> Self {
        Self {
            params: Vec::new(),
            least: 0,
            rest: false,
            known: false,
            returns,
        }
    }
    /// The type of an argument by its place.
    pub fn param(&self, at: usize) -> Option<&Type> {
        let last = self.params.len().checked_sub(1)?;
        match &self.params.get(at.min(last))? {
            Type::List(item) if self.rest && at >= last => Some(item),
            _ if at > last => None,
            kind => Some(kind),
        }
    }
    fn write(&self, out: &mut String, depth: usize) {
        out.push_str("func(");
        match self.params[..] {
            // One of the editor, whose arguments have no types here.
            [Type::Unknown] if !self.known => {
                out.push_str("[unknown]): ");
                return self.returns.write(out, depth + 1);
            }
            _ if !self.known => out.push_str("..."),
            _ => {}
        }
        for (at, param) in self.params.iter().enumerate() {
            if at > 0 {
                out.push_str(", ");
            }
            if self.rest && at + 1 == self.params.len() {
                out.push_str("...");
            } else if at >= self.least {
                out.push('?');
            }
            param.write(out, depth + 1);
        }
        out.push(')');
        if !matches!(self.returns, Type::Void) {
            out.push_str(": ");
            self.returns.write(out, depth + 1);
        }
    }
}

/// Whether a value of one type can go where another type is wanted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Fit {
    Yes,
    /// Only the value tells.
    Later,
    No,
}
impl Fit {
    fn and(self, other: Fit) -> Fit {
        match (self, other) {
            (Fit::No, _) | (_, Fit::No) => Fit::No,
            (Fit::Yes, other) => other,
            _ => Fit::Later,
        }
    }
}

impl PartialEq for Type {
    fn eq(&self, other: &Self) -> bool {
        use Type::*;
        match (self, other) {
            (List(a), List(b)) | (Dict(a), Dict(b)) => a == b,
            (Function(a), Function(b)) => {
                (a.known, a.rest, a.least) == (b.known, b.rest, b.least)
                    && a.params == b.params
                    && a.returns == b.returns
            }
            (Object(a), Object(b)) | (Class(a), Class(b)) => match (a, b) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (a, b) => a.is_none() && b.is_none(),
            },
            (Number, Truth) | (Truth, Number) => true,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

impl Type {
    pub fn list(item: Type) -> Self {
        Type::List(Rc::new(item))
    }
    pub fn dict(item: Type) -> Self {
        Type::Dict(Rc::new(item))
    }
    /// A function about which nothing is known.
    pub fn function() -> Self {
        Type::Function(Rc::new(Signature::open(Type::Unknown)))
    }
    /// Whether a value of this type can hold others.
    pub fn can_hold(&self) -> bool {
        use Type::*;
        !matches!(
            self,
            Bool | Number | Truth | Float | Text | Blob | Job | Channel | Null | Void
        )
    }
    /// The same type where nothing asks for a bool.
    pub fn plain(self) -> Self {
        match self {
            Type::Truth => Type::Number,
            kind => kind,
        }
    }
    pub fn is_open(&self) -> bool {
        matches!(self, Type::Any | Type::Unknown)
    }
    pub fn name(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out
    }
    fn write(&self, out: &mut String, depth: usize) {
        if depth > DEPTH {
            return out.push_str("any");
        }
        let mut of = |start: &str, name: Option<&Rc<Class>>| {
            let name = name.map_or("Unknown".into(), |class| {
                String::from_utf8_lossy(&class.name).into_owned()
            });
            out.push_str(&format!("{start}<{name}>"));
        };
        match self {
            Type::Any => out.push_str("any"),
            Type::Unknown => out.push_str("unknown"),
            Type::Void => out.push_str("void"),
            Type::Null => out.push_str("special"),
            Type::Bool => out.push_str("bool"),
            Type::Number | Type::Truth => out.push_str("number"),
            Type::Float => out.push_str("float"),
            Type::Text => out.push_str("string"),
            Type::Blob => out.push_str("blob"),
            Type::Job => out.push_str("job"),
            Type::Channel => out.push_str("channel"),
            Type::List(item) | Type::Dict(item) => {
                out.push_str(if let Type::List(_) = self {
                    "list<"
                } else {
                    "dict<"
                });
                match **item {
                    Type::Unknown => out.push_str("any"),
                    _ => item.write(out, depth + 1),
                }
                out.push('>');
            }
            Type::Function(signature) => signature.write(out, depth),
            Type::Object(Some(class)) | Type::Class(Some(class)) if class.is_enum() => {
                of("enum", Some(class));
            }
            Type::Object(class) => of("object", class.as_ref()),
            Type::Class(class) => of("class", class.as_ref()),
            Type::Alias(alias) => {
                out.push_str("typealias<");
                alias.kind.write(out, depth + 1);
                out.push('>');
            }
        }
    }

    /// Whether a value of the type `have` can go where this one is wanted.
    pub fn takes(&self, have: &Type) -> Fit {
        self.takes_at(have, 0)
    }
    fn takes_at(&self, have: &Type, depth: usize) -> Fit {
        use Type::*;
        if depth > DEPTH {
            return Fit::Yes;
        }
        match (self, have) {
            (Any | Unknown, Void) if depth == 0 => Fit::No,
            (Any | Unknown, _) => Fit::Yes,
            (_, Any | Unknown) if depth > 0 && matches!(have, Unknown) => Fit::Yes,
            (_, Any | Unknown) => Fit::Later,
            (List(want), List(have)) | (Dict(want), Dict(have)) => want.takes_at(have, depth + 1),
            (Function(want), Function(have)) => {
                let mut fit = match (&want.returns, &have.returns) {
                    (Unknown | Any, _) | (_, Unknown | Any) => Fit::Yes,
                    (want, have) => want.takes_at(have, depth + 1),
                };
                if want.known && have.known {
                    let count = want.params.len();
                    if count < have.least || count > have.params.len() && !have.rest {
                        return Fit::No;
                    }
                    if want.rest != have.rest && want.rest {
                        return Fit::No;
                    }
                    for (want, have) in want.params.iter().zip(&have.params) {
                        // An argument goes the other way.
                        let one = match (want, have) {
                            (Any | Unknown, _) | (_, Any | Unknown) => Fit::Yes,
                            (want, have) => have.takes_at(want, depth + 1),
                        };
                        fit = fit.and(one);
                    }
                }
                fit
            }
            (List(_) | Dict(_) | Blob | Job | Channel | Function(_) | Text, Null) => Fit::Yes,
            (Object(_) | Class(_), Null) | (Object(_), Object(None)) => Fit::Yes,
            (Object(None), Object(_)) | (Class(None), Class(_)) => Fit::Yes,
            (Object(Some(want)), Object(Some(have))) => match have.is_a(want) {
                true => Fit::Yes,
                // One of the class or of one that extends it may be there.
                false if want.is_a(have) => Fit::Later,
                false => Fit::No,
            },
            (Bool, Truth) => Fit::Yes,
            (a, b) if a == b => Fit::Yes,
            _ => Fit::No,
        }
    }

    /// The type that holds values of both.
    pub fn common(&self, other: &Type) -> Type {
        self.common_at(other, 0)
    }
    fn common_at(&self, other: &Type, depth: usize) -> Type {
        use Type::*;
        match (self, other) {
            _ if depth > DEPTH => Any,
            (Unknown, other) => other.clone(),
            (own, Unknown) => own.clone(),
            (List(a), List(b)) => Type::list(a.common_at(b, depth + 1)),
            (Dict(a), Dict(b)) => Type::dict(a.common_at(b, depth + 1)),
            (Function(a), Function(b))
                if a.known && b.known && a.params.len() == b.params.len() =>
            {
                let params = a.params.iter().zip(&b.params);
                let params = params.map(|(a, b)| a.common_at(b, depth + 1));
                Function(Rc::new(Signature {
                    params: params.collect(),
                    least: a.least.max(b.least),
                    rest: a.rest && b.rest,
                    known: true,
                    returns: a.returns.common_at(&b.returns, depth + 1),
                }))
            }
            (Function(a), Function(b)) => Function(Rc::new(Signature::open(
                a.returns.common_at(&b.returns, depth + 1),
            ))),
            (Object(Some(a)), Object(Some(b))) => match a.common(b) {
                Some(class) => Object(Some(class)),
                None => Any,
            },
            // Measured: the first one says whether a number can be a bool.
            (a, b) if a == b => a.clone(),
            _ => Any,
        }
    }

    /// The type of a value: that which a list or a dictionary was declared with, or else that
    /// of its items.
    pub fn of(value: &Value) -> Type {
        Self::of_at(value, 0, false)
    }
    /// The same by the items where a list or a dictionary can have any.
    pub fn exactly(value: &Value) -> Type {
        Self::of_at(value, 0, true)
    }
    fn of_at(value: &Value, depth: usize, exact: bool) -> Type {
        if matches!(value, Value::List(_) | Value::Dict(_)) && !may_look(depth) {
            return Type::Any;
        }
        let all = |items: &mut dyn Iterator<Item = &Value>| {
            let mut kind = Type::Unknown;
            for item in items {
                kind = kind.common(&Self::of_at(item, depth + 1, exact));
                if let Type::Any = kind {
                    break;
                }
            }
            kind
        };
        match value {
            Value::Number(_) => Type::Number,
            Value::Float(_) => Type::Float,
            Value::Text(_) => Type::Text,
            Value::Blob(_) => Type::Blob,
            Value::Special(Special::True | Special::False) => Type::Bool,
            Value::Special(_) => Type::Null,
            Value::List(_) | Value::Dict(_) if depth > DEPTH => Type::Any,
            Value::List(list) => match list.item().filter(|item| !exact || !item.is_open()) {
                Some(item) => Type::List(item),
                None => Type::list(all(&mut list.items.borrow().iter())),
            },
            Value::Dict(dict) => match dict.item().filter(|item| !exact || !item.is_open()) {
                Some(item) => Type::Dict(item),
                None => Type::dict(all(&mut dict.items.borrow().values())),
            },
            Value::Function(callee) => super::type_of_callee(callee),
            Value::Object(object) => {
                Type::Object(object.as_ref().map(|object| object.class.clone()))
            }
            Value::Job(_) => Type::Job,
            Value::Channel(_) => Type::Channel,
            Value::Class(class) => Type::Class(class.clone()),
            Value::Alias(alias) => Type::Alias(alias.clone()),
        }
    }
    /// Whether a value can go where this type is wanted.
    pub fn admits(&self, value: &Value) -> bool {
        self.admits_at(value, 0)
    }
    fn admits_at(&self, value: &Value, depth: usize) -> bool {
        if matches!(value, Value::List(_) | Value::Dict(_)) && !may_look(depth) {
            return true;
        }
        let one = |item: &Type, value: &Value| item.admits_at(value, depth + 1);
        let free = |own: Option<Rc<Type>>| depth < DEPTH && own.is_none_or(|own| own.is_open());
        match (self, value) {
            (Type::Any | Type::Unknown, _)
            | (Type::Number | Type::Truth, Value::Number(_))
            | (Type::Text, Value::Text(_))
            | (Type::Float, Value::Float(_))
            | (Type::Bool, Value::Special(Special::True | Special::False)) => true,
            (Type::Number | Type::Text | Type::Float | Type::Bool, Value::List(_)) => false,
            (Type::List(item), Value::List(_)) if item.is_open() => true,
            (Type::Dict(item), Value::Dict(_)) if item.is_open() => true,
            (Type::List(item), Value::List(list)) if free(list.item()) => {
                list.items.borrow().iter().all(|value| one(item, value))
            }
            (Type::Dict(item), Value::Dict(dict)) if free(dict.item()) => {
                dict.items.borrow().values().all(|value| one(item, value))
            }
            (Type::Function(_), _) => self.takes(&Type::of(value)) != Fit::No,
            _ => self.takes(&Type::exactly(value)) == Fit::Yes,
        }
    }
    /// What a value of this type is when nothing gave it another one.
    pub fn first(&self) -> Value {
        match self {
            Type::Bool => Value::from_truth(false),
            Type::Float => Value::Float(0.0),
            Type::Text => Value::Text(Vec::new()),
            Type::Blob => crate::value::blob(Vec::new()),
            Type::List(item) => {
                let list = crate::value::List::new(Vec::new());
                list.declare(item);
                Value::List(list)
            }
            Type::Dict(item) => {
                let dict = crate::value::Dict::new(Default::default());
                dict.declare(item);
                Value::Dict(dict)
            }
            Type::Function(_) => Value::Function(super::no_function()),
            Type::Object(_) => Value::Object(None),
            Type::Class(_) => Value::Class(None),
            Type::Job => Value::Job(None),
            Type::Channel => Value::Channel(None),
            Type::Null => Value::Special(Special::Null),
            _ => Value::Number(0),
        }
    }
    /// Let a list or a dictionary know what its items are, and those in it too, if nothing told
    /// it before.
    pub fn mark(&self, value: &Value) {
        let holds = |item: &Type| matches!(item, Type::List(_) | Type::Dict(_));
        match (self, value) {
            (Type::List(item), Value::List(list)) if list.declare(item) && holds(item) => {
                list.items.borrow().iter().for_each(|one| item.mark(one));
            }
            (Type::Dict(item), Value::Dict(dict)) if dict.declare(item) && holds(item) => {
                dict.items.borrow().values().for_each(|one| item.mark(one));
            }
            _ => {}
        }
    }
}
