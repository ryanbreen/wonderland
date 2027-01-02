//! Values, and the numbers by which they name what the heap holds.

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
        pub struct $name(pub(crate) u32);
        impl $name {
            #[allow(dead_code)]
            pub(crate) const NONE: $name = $name(u32::MAX);
            #[inline(always)]
            pub(crate) fn at(self) -> usize {
                self.0 as usize
            }
        }
    )*};
}
ids!(
    /// A string of the heap.
    StrId,
    /// A symbol of the heap.
    SymId,
    /// A big integer of the heap.
    BigId,
    /// An object of the heap.
    ObjId,
    /// An environment: the variables of a scope that closures share.
    EnvId,
    /// A shape: the names and places of an object's properties.
    ShapeId
);

/// A value of the language. `Empty`, `Env`, and `Ref` never reach a program.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value {
    /// A hole of an array, or a variable before its declaration.
    Empty,
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(StrId),
    Sym(SymId),
    Big(BigId),
    Obj(ObjId),
    /// An environment that a register keeps.
    Env(EnvId),
    /// A variable of another module: its environment and place.
    Ref(EnvId, u32),
}

/// What a step gives: a value, or the value that was thrown. A thrown `Empty` ends the
/// script, and no `catch` sees it.
pub type Res<T = Value> = Result<T, Value>;

impl Value {
    #[inline]
    pub fn is_undefined(self) -> bool {
        matches!(self, Value::Undefined)
    }
    #[inline]
    pub fn is_nullish(self) -> bool {
        matches!(self, Value::Undefined | Value::Null)
    }
    #[inline]
    pub fn is_object(self) -> bool {
        matches!(self, Value::Obj(_))
    }
    #[inline]
    pub(crate) fn is_empty(self) -> bool {
        matches!(self, Value::Empty)
    }
    /// The object that this is.
    #[inline]
    pub fn obj(self) -> Option<ObjId> {
        match self {
            Value::Obj(o) => Some(o),
            _ => None,
        }
    }
    pub(crate) fn from_obj(o: Option<ObjId>) -> Value {
        o.map_or(Value::Undefined, Value::Obj)
    }
}
impl From<f64> for Value {
    fn from(n: f64) -> Self {
        Value::Num(n)
    }
}
impl From<u32> for Value {
    fn from(n: u32) -> Self {
        Value::Num(f64::from(n))
    }
}
impl From<i32> for Value {
    fn from(n: i32) -> Self {
        Value::Num(f64::from(n))
    }
}
impl From<usize> for Value {
    fn from(n: usize) -> Self {
        Value::Num(n as f64)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}
impl From<ObjId> for Value {
    fn from(o: ObjId) -> Self {
        Value::Obj(o)
    }
}
impl From<StrId> for Value {
    fn from(s: StrId) -> Self {
        Value::Str(s)
    }
}

/// The name of a property. An integer below 2^32 - 1 is always an `Idx`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Str(StrId),
    Sym(SymId),
    Idx(u32),
}
impl From<StrId> for Key {
    fn from(s: StrId) -> Self {
        Key::Str(s)
    }
}
impl From<SymId> for Key {
    fn from(s: SymId) -> Self {
        Key::Sym(s)
    }
}
