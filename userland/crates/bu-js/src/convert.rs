//! Conversions and operators (sections 7.1, 7.2, and 13.15).
use crate::{
    bigint::{BigInt, MOST_BITS},
    builtins::{sym, P},
    heap::*,
    kinds::*,
    names, number,
    string::{trim, JsStr},
    value::*,
    vm::Vm,
};
use std::{cmp::Ordering, rc::Rc};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hint {
    Default,
    Number,
    String,
}
/// A number of either kind.
#[derive(Clone)]
pub enum Numeric {
    Num(f64),
    Big(Rc<BigInt>),
}

/// The low 32 bits of a number, as an integer with a sign.
#[inline(always)]
pub fn to_int32(n: f64) -> i32 {
    let i = n as i32;
    if f64::from(i) == n {
        return i;
    }
    wrap(n) as i32
}
#[cold]
fn wrap(n: f64) -> u64 {
    if !n.is_finite() {
        return 0;
    }
    if n.abs() < 9e18 {
        return n as i64 as u64;
    }
    let bits = n.to_bits();
    let power = ((bits >> 52) & 0x7FF) as i32 - 1075;
    let part = bits & ((1 << 52) - 1) | 1 << 52;
    let low = if power >= 64 { 0 } else { part << power };
    if n < 0.0 {
        low.wrapping_neg()
    } else {
        low
    }
}
/// Cut a number to an integer, where NaN is 0.
pub fn to_integer(n: f64) -> f64 {
    if n.is_nan() {
        0.0
    } else {
        n.trunc() + 0.0
    }
}
pub const MOST_SAFE: f64 = 9007199254740991.0;

/// The number of an element, if a number can be one.
#[inline(always)]
pub fn as_index(n: f64) -> Option<u32> {
    let i = n as u32;
    (f64::from(i) == n && i != u32::MAX).then_some(i)
}

impl Vm {
    #[inline]
    pub fn truthy(&self, v: Value) -> bool {
        match v {
            Value::Bool(b) => b,
            Value::Num(n) => n != 0.0 && !n.is_nan(),
            Value::Str(s) => self.heap.len(s) > 0,
            Value::Undefined | Value::Null | Value::Empty => false,
            Value::Big(b) => !self.heap.big_value(b).is_zero(),
            Value::Obj(o) => self.heap.o(o).flags & LIKE_UNDEFINED == 0,
            _ => true,
        }
    }
    pub(crate) fn type_of(&self, v: Value) -> StrId {
        match v {
            Value::Undefined | Value::Empty => names::undefined,
            Value::Null => names::object,
            Value::Bool(_) => names::boolean,
            Value::Num(_) => names::number,
            Value::Str(_) => names::string,
            Value::Sym(_) => names::symbol,
            Value::Big(_) => names::bigint,
            Value::Obj(o) if self.heap.o(o).flags & LIKE_UNDEFINED != 0 => names::undefined,
            _ if self.is_callable(v) => names::function,
            _ => names::object,
        }
    }
    pub fn is_callable(&self, v: Value) -> bool {
        let Value::Obj(o) = v else { return false };
        match &self.heap.o(o).kind {
            Kind::Func { .. }
            | Kind::Method(_)
            | Kind::Native(_)
            | Kind::Closure(_)
            | Kind::Host(_)
            | Kind::Bound(_) => true,
            Kind::Proxy(p) => p.callable,
            _ => false,
        }
    }
    pub(crate) fn is_constructor(&self, v: Value) -> bool {
        let Value::Obj(o) = v else { return false };
        let o = self.heap.o(o);
        match &o.kind {
            Kind::Proxy(p) => p.constructor,
            _ => o.flags & CONSTRUCTOR != 0,
        }
    }

    // Conversions.

    pub fn to_primitive(&mut self, v: Value, hint: Hint) -> Res {
        let Value::Obj(o) = v else { return Ok(v) };
        let f = self.get(o, Key::Sym(self.sym(sym::toPrimitive)))?;
        if !f.is_nullish() {
            let text = match hint {
                Hint::Default => names::default,
                Hint::Number => names::number,
                Hint::String => names::string,
            };
            let r = self.call(f, v, &[Value::Str(text)])?;
            if r.is_object() {
                return self.type_error("Symbol.toPrimitive gave an object");
            }
            return Ok(r);
        }
        self.ordinary_to_primitive(o, hint)
    }
    pub(crate) fn ordinary_to_primitive(&mut self, o: ObjId, hint: Hint) -> Res {
        let order = if hint == Hint::String {
            [names::toString, names::valueOf]
        } else {
            [names::valueOf, names::toString]
        };
        for name in order {
            let f = self.get(o, Key::Str(name))?;
            if self.is_callable(f) {
                let r = self.call(f, Value::Obj(o), &[])?;
                if !r.is_object() {
                    return Ok(r);
                }
            }
        }
        self.type_error("the object cannot be converted to a primitive value")
    }
    #[inline]
    pub fn to_number(&mut self, v: Value) -> Res<f64> {
        match v {
            Value::Num(n) => Ok(n),
            _ => self.to_number_slow(v),
        }
    }
    fn to_number_slow(&mut self, v: Value) -> Res<f64> {
        Ok(match v {
            Value::Num(n) => n,
            Value::Undefined | Value::Empty => f64::NAN,
            Value::Null => 0.0,
            Value::Bool(b) => f64::from(u8::from(b)),
            Value::Str(s) => number::parse(&self.heap.str(s)),
            Value::Sym(_) => return self.type_error("a symbol cannot be converted to a number"),
            Value::Big(_) => return self.type_error("a BigInt cannot be converted to a number"),
            _ => {
                let v = self.to_primitive(v, Hint::Number)?;
                return self.to_number_slow(v);
            }
        })
    }
    pub(crate) fn to_numeric(&mut self, v: Value) -> Res<Numeric> {
        let v = self.to_primitive(v, Hint::Number)?;
        if let Value::Big(b) = v {
            return Ok(Numeric::Big(self.heap.big_value(b)));
        }
        Ok(Numeric::Num(self.to_number(v)?))
    }
    /// Cut to an integer, which can be infinite.
    pub(crate) fn to_integer(&mut self, v: Value) -> Res<f64> {
        Ok(to_integer(self.to_number(v)?))
    }
    pub(crate) fn to_length(&mut self, v: Value) -> Res<f64> {
        Ok(self.to_integer(v)?.clamp(0.0, MOST_SAFE))
    }
    pub(crate) fn to_index(&mut self, v: Value) -> Res<usize> {
        let n = self.to_integer(v)?;
        if !(0.0..=MOST_SAFE).contains(&n) {
            return self.range_error("the index is out of range");
        }
        Ok(n as usize)
    }
    /// An index from the start, or from the end if it is negative.
    pub(crate) fn relative(&mut self, v: Value, len: f64, missing: f64) -> Res<f64> {
        if v.is_undefined() {
            return Ok(missing);
        }
        let n = self.to_integer(v)?;
        Ok(if n < 0.0 {
            (len + n).max(0.0)
        } else {
            n.min(len)
        })
    }
    pub(crate) fn to_int32(&mut self, v: Value) -> Res<i32> {
        Ok(to_int32(self.to_number(v)?))
    }
    pub(crate) fn number_text(&mut self, n: f64) -> StrId {
        if (0.0..10.0).contains(&n) && n.trunc() == n {
            return StrId(48 + n as u32);
        }
        self.heap.string(number::to_text(n))
    }
    pub fn to_string(&mut self, v: Value) -> Res<StrId> {
        Ok(match v {
            Value::Str(s) => s,
            Value::Num(n) => self.number_text(n),
            Value::Undefined | Value::Empty => names::undefined,
            Value::Null => names::null,
            Value::Bool(true) => names::r#true,
            Value::Bool(false) => names::r#false,
            Value::Big(b) => {
                let text = self.heap.big_value(b).to_text(10);
                self.heap.string(text)
            }
            Value::Sym(_) => return self.type_error("a symbol cannot be converted to a string"),
            _ => {
                let v = self.to_primitive(v, Hint::String)?;
                return self.to_string(v);
            }
        })
    }
    /// The text of a value.
    pub fn to_str(&mut self, v: Value) -> Res<JsStr> {
        let s = self.to_string(v)?;
        Ok(self.heap.str(s))
    }
    /// The text of a value, for the host. A surrogate that is alone is replaced.
    pub fn to_text(&mut self, v: Value) -> Res<String> {
        Ok(self.to_str(v)?.to_text())
    }
    pub(crate) fn to_key(&mut self, v: Value) -> Res<Key> {
        match v {
            Value::Str(s) => Ok(self.heap.key_of(s)),
            Value::Sym(s) => Ok(Key::Sym(s)),
            Value::Num(n) => match as_index(n) {
                Some(i) => Ok(Key::Idx(i)),
                None => {
                    let s = self.number_text(n);
                    Ok(self.heap.key_of(s))
                }
            },
            Value::Obj(_) => {
                let v = self.to_primitive(v, Hint::String)?;
                self.to_key(v)
            }
            _ => {
                let s = self.to_string(v)?;
                Ok(self.heap.key_of(s))
            }
        }
    }
    /// The value that a key is for a program.
    pub(crate) fn key_value(&mut self, k: Key) -> Value {
        match k {
            Key::Str(s) => Value::Str(s),
            Key::Sym(s) => Value::Sym(s),
            Key::Idx(n) => Value::Str(self.number_text(n.into())),
        }
    }
    pub(crate) fn key_from(&mut self, n: f64) -> Key {
        match as_index(n) {
            Some(i) => Key::Idx(i),
            None => {
                let s = self.number_text(n);
                self.heap.key_of(s)
            }
        }
    }
    /// How a message calls a property.
    pub(crate) fn key_text(&mut self, k: Key) -> String {
        match k {
            Key::Str(s) => self.heap.str(s).to_text(),
            Key::Idx(n) => n.to_string(),
            Key::Sym(s) => match self.heap.syms[s.at()].description {
                Some(d) if self.heap.syms[s.at()].private => self.heap.str(d).to_text(),
                Some(d) => format!("[{}]", self.heap.str(d).to_text()),
                None => "[symbol]".into(),
            },
        }
    }
    pub(crate) fn to_object(&mut self, v: Value) -> Res<ObjId> {
        Ok(match v {
            Value::Obj(o) => o,
            Value::Undefined | Value::Null | Value::Empty => {
                return self.type_error("undefined and null are no objects")
            }
            Value::Bool(b) => self.alloc(P::Boolean, Kind::Boolean(b)),
            Value::Num(n) => self.alloc(P::Number, Kind::Number(n)),
            Value::Str(s) => {
                self.heap.str(s);
                self.alloc(P::String, Kind::String(s))
            }
            Value::Sym(s) => self.alloc(P::Symbol, Kind::Symbol(s)),
            Value::Big(b) => self.alloc(P::BigInt, Kind::BigInt(b)),
            _ => return self.type_error("this is no value"),
        })
    }
    pub(crate) fn parse_bigint(&mut self, s: &JsStr) -> Option<BigInt> {
        let s = trim(s, true, true);
        let text = s.ascii()?;
        if text.is_empty() {
            return Some(BigInt::default());
        }
        let bytes = text.as_bytes();
        let (base, digits) = match bytes {
            [b'0', b'x' | b'X', rest @ ..] => (16, rest),
            [b'0', b'o' | b'O', rest @ ..] => (8, rest),
            [b'0', b'b' | b'B', rest @ ..] => (2, rest),
            [b'-' | b'+', rest @ ..] => (10, rest),
            _ => (10, bytes),
        };
        if digits.is_empty() || !digits.iter().all(|b| (*b as char).is_digit(base)) {
            return None;
        }
        let n = BigInt::parse(digits, base)?;
        Some(if bytes[0] == b'-' { n.negated() } else { n })
    }
    pub(crate) fn to_bigint(&mut self, v: Value) -> Res<Rc<BigInt>> {
        let v = self.to_primitive(v, Hint::Number)?;
        match v {
            Value::Big(b) => Ok(self.heap.big_value(b)),
            Value::Bool(b) => Ok(Rc::new(BigInt::from_i64(b.into()))),
            Value::Str(s) => {
                let s = self.heap.str(s);
                match self.parse_bigint(&s) {
                    Some(n) => Ok(Rc::new(n)),
                    None => self.throw(
                        crate::code::ErrorKind::Syntax,
                        "the string is no whole number for a BigInt",
                    ),
                }
            }
            Value::Num(_) => self.type_error("a number cannot be converted to a BigInt"),
            _ => self.type_error("this cannot be converted to a BigInt"),
        }
    }

    // Comparisons.

    pub(crate) fn strict_equal(&mut self, a: Value, b: Value) -> bool {
        match (a, b) {
            (Value::Num(a), Value::Num(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => self.heap.same_string(a, b),
            (Value::Obj(a), Value::Obj(b)) => a == b,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
            (Value::Sym(a), Value::Sym(b)) => a == b,
            (Value::Big(a), Value::Big(b)) => self.heap.big_value(a) == self.heap.big_value(b),
            _ => false,
        }
    }
    /// The same value, where NaN is itself. With `zero`, 0 and -0 are two values.
    pub(crate) fn same(&mut self, a: Value, b: Value, zero: bool) -> bool {
        match (a, b) {
            (Value::Num(a), Value::Num(b)) => {
                (a == b && (!zero || a.is_sign_negative() == b.is_sign_negative()))
                    || a.is_nan() && b.is_nan()
            }
            _ => self.strict_equal(a, b),
        }
    }
    pub(crate) fn loose_equal(&mut self, a: Value, b: Value) -> Res<bool> {
        let like = |vm: &Self, v: Value| match v {
            Value::Obj(o) => vm.heap.o(o).flags & LIKE_UNDEFINED != 0,
            _ => v.is_nullish(),
        };
        Ok(match (a, b) {
            (Value::Undefined | Value::Null, _) => like(self, b),
            (_, Value::Undefined | Value::Null) => like(self, a),
            (Value::Num(_), Value::Num(_))
            | (Value::Str(_), Value::Str(_))
            | (Value::Obj(_), Value::Obj(_))
            | (Value::Bool(_), Value::Bool(_))
            | (Value::Sym(_), Value::Sym(_))
            | (Value::Big(_), Value::Big(_)) => self.strict_equal(a, b),
            (Value::Num(x), Value::Str(_)) => x == self.to_number(b)?,
            (Value::Str(_), Value::Num(y)) => self.to_number(a)? == y,
            (Value::Big(x), Value::Str(s)) | (Value::Str(s), Value::Big(x)) => {
                let s = self.heap.str(s);
                let n = self.parse_bigint(&s);
                n.is_some_and(|n| n == *self.heap.big_value(x))
            }
            (Value::Bool(x), _) => return self.loose_equal(Value::from(i32::from(x)), b),
            (_, Value::Bool(y)) => return self.loose_equal(a, Value::from(i32::from(y))),
            (Value::Obj(_), _) => {
                let a = self.to_primitive(a, Hint::Default)?;
                return self.loose_equal(a, b);
            }
            (_, Value::Obj(_)) => {
                let b = self.to_primitive(b, Hint::Default)?;
                return self.loose_equal(a, b);
            }
            (Value::Big(x), Value::Num(n)) | (Value::Num(n), Value::Big(x)) => {
                !n.is_nan() && self.heap.big_value(x).compare_f64(n) == Ordering::Equal
            }
            _ => false,
        })
    }
    /// The order of two values, or None if one is NaN.
    pub(crate) fn compare(&mut self, a: Value, b: Value) -> Res<Option<Ordering>> {
        if let (Value::Num(a), Value::Num(b)) = (a, b) {
            return Ok(a.partial_cmp(&b));
        }
        if let (Value::Str(a), Value::Str(b)) = (a, b) {
            return Ok(Some(self.heap.compare_strings(a, b)));
        }
        let a = self.to_primitive(a, Hint::Number)?;
        let b = self.to_primitive(b, Hint::Number)?;
        if let (Value::Str(a), Value::Str(b)) = (a, b) {
            return Ok(Some(self.heap.compare_strings(a, b)));
        }
        if let (Value::Big(x), Value::Str(s)) = (a, b) {
            let s = self.heap.str(s);
            let n = self.parse_bigint(&s);
            return Ok(n.map(|n| self.heap.big_value(x).as_ref().cmp(&n)));
        }
        if let (Value::Str(s), Value::Big(y)) = (a, b) {
            let s = self.heap.str(s);
            let n = self.parse_bigint(&s);
            return Ok(n.map(|n| n.cmp(&self.heap.big_value(y))));
        }
        let (a, b) = (self.to_numeric(a)?, self.to_numeric(b)?);
        Ok(match (a, b) {
            (Numeric::Num(a), Numeric::Num(b)) => a.partial_cmp(&b),
            (Numeric::Big(a), Numeric::Big(b)) => Some(a.as_ref().cmp(&b)),
            (Numeric::Big(a), Numeric::Num(b)) => (!b.is_nan()).then(|| a.compare_f64(b)),
            (Numeric::Num(a), Numeric::Big(b)) => (!a.is_nan()).then(|| b.compare_f64(a).reverse()),
        })
    }

    // Arithmetic.

    pub(crate) fn concat(&mut self, a: StrId, b: StrId) -> Res {
        match self.heap.concat(a, b) {
            Some(s) => Ok(Value::Str(s)),
            None => self.range_error("the string is too long"),
        }
    }
    pub(crate) fn add(&mut self, a: Value, b: Value) -> Res {
        match (a, b) {
            (Value::Num(a), Value::Num(b)) => return Ok(Value::Num(a + b)),
            (Value::Str(a), Value::Str(b)) => return self.concat(a, b),
            (Value::Str(a), Value::Num(n)) => {
                let b = self.number_text(n);
                return self.concat(a, b);
            }
            _ => {}
        }
        let a = self.to_primitive(a, Hint::Default)?;
        let b = self.to_primitive(b, Hint::Default)?;
        if let (Value::Str(_), _) | (_, Value::Str(_)) = (a, b) {
            let a = self.to_string(a)?;
            let b = self.to_string(b)?;
            return self.concat(a, b);
        }
        self.arithmetic(Arith::Add, a, b)
    }
    pub(crate) fn arithmetic(&mut self, op: Arith, a: Value, b: Value) -> Res {
        let (a, b) = (self.to_numeric(a)?, self.to_numeric(b)?);
        match (a, b) {
            (Numeric::Num(a), Numeric::Num(b)) => Ok(Value::Num(op.numbers(a, b))),
            (Numeric::Big(a), Numeric::Big(b)) => self.big_arithmetic(op, &a, &b),
            _ => self.type_error("a BigInt and a number do not mix in one operation"),
        }
    }
    fn big_arithmetic(&mut self, op: Arith, a: &BigInt, b: &BigInt) -> Res {
        let n = match op {
            Arith::Add => a.add(b),
            Arith::Sub => a.sub(b),
            Arith::Mul => {
                if a.bits() + b.bits() > MOST_BITS {
                    return self.range_error("the BigInt is too large");
                }
                a.mul(b)
            }
            Arith::Div | Arith::Mod => {
                if b.is_zero() {
                    return self.range_error("a BigInt cannot be divided by zero");
                }
                let (q, r) = a.div_rem(b);
                if op == Arith::Div {
                    q
                } else {
                    r
                }
            }
            Arith::Exp => {
                if b.is_negative() {
                    return self.range_error("the exponent of a BigInt cannot be negative");
                }
                if a.bits() > 1 {
                    let size = b.to_f64() * (a.bits() - 1) as f64;
                    if size > MOST_BITS as f64 {
                        return self.range_error("the BigInt is too large");
                    }
                    a.pow(b.to_f64() as usize)
                } else {
                    // The powers of 0, 1, and -1.
                    let odd = b.to_u64() & 1 == 1;
                    if b.is_zero() || a.is_negative() && !odd {
                        BigInt::from_i64(1)
                    } else {
                        a.clone()
                    }
                }
            }
            Arith::And => a.bitwise(b, |x, y| x & y),
            Arith::Or => a.bitwise(b, |x, y| x | y),
            Arith::Xor => a.bitwise(b, |x, y| x ^ y),
            Arith::Shl | Arith::Shr => {
                let left = (op == Arith::Shl) != b.is_negative();
                let count = b.to_f64().abs();
                if left {
                    if !a.is_zero() && count + a.bits() as f64 > MOST_BITS as f64 {
                        return self.range_error("the BigInt is too large");
                    }
                    a.shl(if a.is_zero() { 0 } else { count as usize })
                } else if count > a.bits() as f64 {
                    BigInt::from_i64(if a.is_negative() { -1 } else { 0 })
                } else {
                    a.shr(count as usize)
                }
            }
            Arith::UShr => return self.type_error("a BigInt has no unsigned right shift"),
        };
        if n.bits() > MOST_BITS {
            return self.range_error("the BigInt is too large");
        }
        Ok(self.heap.big(n))
    }
    pub(crate) fn negate(&mut self, v: Value) -> Res {
        Ok(match self.to_numeric(v)? {
            Numeric::Num(n) => Value::Num(-n),
            Numeric::Big(n) => self.heap.big(n.negated()),
        })
    }
    pub(crate) fn bit_not(&mut self, v: Value) -> Res {
        Ok(match self.to_numeric(v)? {
            Numeric::Num(n) => Value::from(!to_int32(n)),
            Numeric::Big(n) => self.heap.big(n.not()),
        })
    }
    /// One more, or one less.
    pub(crate) fn step(&mut self, v: Value, by: i32) -> Res {
        Ok(match self.to_numeric(v)? {
            Numeric::Num(n) => Value::Num(n + f64::from(by)),
            Numeric::Big(n) => self.heap.big(n.add(&BigInt::from_i64(by.into()))),
        })
    }
    pub(crate) fn instance_of(&mut self, v: Value, f: Value) -> Res<bool> {
        let Value::Obj(o) = f else {
            return self.type_error("the right side of instanceof is no function");
        };
        let method = self.get(o, Key::Sym(self.sym(sym::hasInstance)))?;
        if !method.is_nullish() {
            let r = self.call(method, f, &[v])?;
            return Ok(self.truthy(r));
        }
        if !self.is_callable(f) {
            return self.type_error("the right side of instanceof is no function");
        }
        self.has_instance(f, v)
    }
    pub(crate) fn has_instance(&mut self, f: Value, v: Value) -> Res<bool> {
        let Value::Obj(f) = f else { return Ok(false) };
        if !self.is_callable(Value::Obj(f)) {
            return Ok(false);
        }
        if let Kind::Bound(b) = &self.heap.o(f).kind {
            let target = Value::Obj(b.target);
            return self.instance_of(v, target);
        }
        let Value::Obj(mut o) = v else {
            return Ok(false);
        };
        let Value::Obj(proto) = self.get(f, Key::Str(names::prototype))? else {
            return self.type_error("the prototype of the function is no object");
        };
        while let Some(up) = self.get_proto(o)? {
            if up == proto {
                return Ok(true);
            }
            o = up;
        }
        Ok(false)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arith {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    UShr,
}
impl Arith {
    pub fn numbers(self, a: f64, b: f64) -> f64 {
        let ints = |f: fn(i32, i32) -> i32| f64::from(f(to_int32(a), to_int32(b)));
        match self {
            Arith::Add => a + b,
            Arith::Sub => a - b,
            Arith::Mul => a * b,
            Arith::Div => a / b,
            Arith::Mod => remainder(a, b),
            Arith::Exp => power(a, b),
            Arith::And => ints(|a, b| a & b),
            Arith::Or => ints(|a, b| a | b),
            Arith::Xor => ints(|a, b| a ^ b),
            Arith::Shl => ints(|a, b| a.wrapping_shl(b as u32)),
            Arith::Shr => ints(|a, b| a.wrapping_shr(b as u32)),
            Arith::UShr => f64::from((to_int32(a) as u32).wrapping_shr(to_int32(b) as u32)),
        }
    }
}
#[inline]
pub fn remainder(a: f64, b: f64) -> f64 {
    // Whole numbers divide as integers, which is quicker and as exact.
    let (x, y) = (a as i64, b as i64);
    if x > 0 && y > 0 && x as f64 == a && y as f64 == b && x < i64::MAX && y < i64::MAX {
        return (x % y) as f64;
    }
    a % b
}
/// The power, where 1 to anything that is not finite is NaN, unlike in IEEE 754.
pub fn power(a: f64, b: f64) -> f64 {
    if b.is_nan() || a.abs() == 1.0 && b.is_infinite() {
        return f64::NAN;
    }
    a.powf(b)
}
