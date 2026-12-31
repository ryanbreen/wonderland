//! Whether a function that looks at the items of a list can find the list itself.
//!
//! filter() takes items out one by one, and a function that it calls may look at what is left.
//! That moves all items behind the place each time. Where nobody can look, one move is enough.
use super::code::{Expr, State, What};
use crate::value::{List, Value};
use std::{cell::Cell, rc::Rc};

/// How deep a look at a value goes, and at how many values for each item.
const DEEP: usize = 4;
const MOST: usize = 64;

/// Whether nobody can look at a list while a function runs for each of its items. `own` is how
/// many holders of the list wait for that function to end.
pub(crate) fn is_alone(list: &Rc<List>, own: usize, how: &Value) -> bool {
    if Rc::strong_count(list) <= own {
        return true;
    }
    let Value::Function(callee) = how else {
        return false;
    };
    let closure = callee.function.as_ref().and_then(super::closure_of);
    let Some(closure) = closure.filter(|_| callee.given.is_empty()) else {
        return false;
    };
    let State::Made(code) = &*closure.def.state.borrow() else {
        return false;
    };
    let [step] = &code.steps[..] else {
        return false;
    };
    let What::Return(Some(expr)) = &step.what else {
        return false;
    };
    let items = list.items.borrow();
    let look = Look {
        list,
        left: Cell::new(items.len().saturating_mul(4).saturating_add(MOST)),
    };
    let around = |at: usize| {
        let slot = closure
            .outer
            .get(at)
            .and_then(|slot| slot.try_borrow().ok());
        slot.is_some_and(|value| look.misses(&value, 0))
    };
    code.usual.is_empty() && only_looks(expr, &around) && {
        items.iter().all(|item| look.misses(item, 0))
    }
}

/// The values that are left to look at, so that this takes no longer than the function does.
struct Look<'a> {
    list: &'a Rc<List>,
    left: Cell<usize>,
}
impl Look<'_> {
    /// Whether a value certainly does not have the list in it.
    fn misses(&self, value: &Value, depth: usize) -> bool {
        let Some(left) = self.left.get().checked_sub(1) else {
            return false;
        };
        self.left.set(left);
        let below = |value: &Value| depth < DEEP && self.misses(value, depth + 1);
        match value {
            Value::Number(_) | Value::Float(_) | Value::Text(_) => true,
            Value::Special(_) | Value::Blob(_) => true,
            Value::List(list) if Rc::ptr_eq(list, self.list) => false,
            Value::List(list) => list.items.borrow().iter().all(below),
            Value::Dict(dict) => dict.items.borrow().values().all(below),
            _ => false,
        }
    }
}

/// Whether an expression calls nothing that can have the list from somewhere else.
fn only_looks(expr: &Expr, around: &dyn Fn(usize) -> bool) -> bool {
    use Expr::*;
    let see = |expr: &Expr| only_looks(expr, around);
    let two = |pair: &(Expr, Expr)| see(&pair.0) && see(&pair.1);
    match expr {
        Value(_) | Local(_) => true,
        Outer(at) => around(*at),
        Math(_, pair) | Compare(_, pair) | AnyMath(_, pair) => two(pair),
        AnyCompare(_, _, pair) | TextCompare(_, _, pair) => two(pair),
        And(pair) | Or(pair) | Falsy(pair) | Item(pair) => two(pair),
        IsNull(_, of) | Not(of) | Minus(of) | Plus(of) | Member(of, _) => see(of),
        Length(of) | Check(of, ..) | Truth(of) | Text(of) | Something(of) => see(of),
        Either(parts) => see(&parts.0) && see(&parts.1) && see(&parts.2),
        Items(parts) => see(&parts.0) && parts.1.iter().chain(&parts.2).all(see),
        Join(all) | List(all, _) => all.iter().all(see),
        Builtin(name, _, given) => {
            let plain = matches!(
                *name,
                "abs"
                    | "char2nr"
                    | "empty"
                    | "get"
                    | "has_key"
                    | "index"
                    | "len"
                    | "match"
                    | "matchstr"
                    | "max"
                    | "min"
                    | "nr2char"
                    | "str2nr"
                    | "strcharpart"
                    | "strchars"
                    | "stridx"
                    | "string"
                    | "strlen"
                    | "strpart"
                    | "strridx"
                    | "tolower"
                    | "toupper"
                    | "trim"
                    | "type"
            );
            plain && given.iter().all(see)
        }
        _ => false,
    }
}
