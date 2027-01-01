//! Expressions of Vim9 script, which are read once and made into something that runs: Vim's
//! reference manual, vim9.txt, vim9-expressions, and eval.txt.
use super::{
    builtins,
    code::{Def, Expr, Free, Order, Place},
    compile::{Compiler, Found},
    scopes::Entry,
    text::{blanks, is_blank, is_word, starts_word, word_length},
    types::{Fit, Signature, Type},
};
use crate::{
    expression::{is_name, quoted, read_quoted},
    value::{blob, float_length, parsed, Special, Value},
    Result,
};
use std::rc::Rc;

/// How deep an expression goes.
const DEPTH: usize = 200;
/// How many operators, items, and calls can follow each other in one.
const TALL: usize = 1000;

/// An expression, and what is known about its value.
#[derive(Debug)]
pub(super) struct Typed {
    pub code: Expr,
    /// This is never `Type::Truth`. The next one says it.
    pub kind: Type,
    pub truth: bool,
}
impl Typed {
    pub fn new(code: Expr, kind: Type) -> Self {
        let truth = match kind {
            Type::Truth => true,
            Type::Number => matches!(code, Expr::Value(Value::Number(0 | 1))),
            _ => false,
        };
        let kind = kind.plain();
        Self { code, kind, truth }
    }
    /// The type for a variable that gets this value.
    pub fn whole(&self) -> Type {
        match self.truth {
            true => Type::Truth,
            false => self.kind.clone(),
        }
    }
    fn number(n: i64) -> Self {
        Self::new(Expr::Value(Value::Number(n)), Type::Number)
    }
    pub fn boxed(self) -> Box<Expr> {
        Box::new(self.code)
    }
}
fn pair(a: Typed, b: Typed) -> Box<(Expr, Expr)> {
    Box::new((a.code, b.code))
}
/// The errors that say what a value of a type is not.
pub(super) fn no_number(kind: &Type) -> &'static str {
    match kind {
        Type::Text => "E1030: Using a String as a Number: \"\"",
        Type::List(_) => "E745: Using a List as a Number",
        Type::Dict(_) => "E728: Using a Dictionary as a Number",
        Type::Function(_) => "E703: Using a Funcref as a Number",
        Type::Float => "E805: Using a Float as a Number",
        Type::Blob => "E974: Using a Blob as a Number",
        Type::Bool => "E1138: Using a Bool as a Number",
        Type::Null => "E611: Using a Special as a Number",
        Type::Job => "E910: Using a Job as a Number",
        Type::Channel => "E913: Using a Channel as a Number",
        Type::Object(_) => "E1320: Using an Object as a Number",
        Type::Class(_) => "E1319: Using a Class as a Number",
        Type::Alias(_) => "E1400: Using type alias as a Number",
        _ => "E1031: Cannot use void value",
    }
}

/// The signs of comparisons. The longer ones come first.
const ORDERS: &[(&[u8], Order)] = &[
    (b"==", Order::Equal),
    (b"!=", Order::Differs),
    (b">=", Order::MoreEqual),
    (b"<=", Order::LessEqual),
    (b"=~", Order::Matches),
    (b"!~", Order::MatchesNot),
    (b">", Order::More),
    (b"<", Order::Less),
    (b"isnot", Order::IsNot),
    (b"is", Order::Is),
];

impl Compiler<'_> {
    /// Whether only the values tell the types, because nothing is made for later.
    pub(super) fn loose(&self) -> bool {
        self.makings.is_empty()
    }
    /// The type of a value whose variable or function has one.
    pub(super) fn seen(&self, kind: Type) -> Type {
        match (self.loose() || self.skips) && !matches!(kind, Type::Void) {
            // What can be called keeps it, for the errors of its arguments.
            true => Type::Any,
            false => kind,
        }
    }

    pub(super) fn expression(&mut self) -> Result<Typed> {
        self.depth += 1;
        let before = std::mem::take(&mut self.tall);
        let deep = self.depth > DEPTH;
        let result = match deep {
            true => self.fail("E1169: Expression too recursive: "),
            false => self.either(),
        };
        self.depth -= 1;
        self.tall = before.max(self.tall + 1);
        result
    }
    /// The code of an expression becomes one step taller. What runs it, and what lets it go,
    /// needs room for each step.
    pub(super) fn grow(&mut self) -> Result<()> {
        self.tall += 1;
        match self.tall > TALL {
            true => self.fail("E1169: Expression too recursive: "),
            false => Ok(()),
        }
    }
    /// The sign that comes next, if it is this one: on this line, or on the next one.
    fn sign(&mut self, sign: &[u8]) -> Option<Place> {
        let at = self.ahead();
        self.text_at(at).starts_with(sign).then_some(at)
    }
    fn either(&mut self) -> Result<Typed> {
        let first = self.or()?;
        if let Some(at) = self.sign(b"??") {
            self.blanks_around(at, "??")?;
            self.at = at;
            self.go(2);
            self.operand()?;
            let other = self.expression()?;
            let kind = first.whole().common(&other.whole());
            return Ok(Typed::new(Expr::Falsy(pair(first, other)), kind));
        }
        let Some(at) = self.sign(b"?") else {
            return Ok(first);
        };
        self.blanks_around(at, "?")?;
        self.at = at;
        self.go(1);
        self.operand()?;
        let skips = self.skips;
        let known = match &first.code {
            Expr::Value(value) if !self.loose() => value.truth().ok(),
            _ => None,
        };
        let condition = match first.kind {
            Type::Void | Type::Bool => self.truth(first)?,
            _ => Expr::Truth(first.boxed()),
        };
        // What a constant leaves out can have names that are not there.
        self.skips |= known == Some(false);
        let yes = self.expression()?;
        let at = self.ahead();
        if !self.text_at(at).starts_with(b":") {
            return self.fail("E109: Missing ':' after '?'");
        }
        self.blanks_around(at, ":")?;
        self.at = at;
        self.go(1);
        self.operand()?;
        self.skips = skips || known == Some(true);
        let no = self.expression()?;
        self.skips = skips;
        if let Some(known) = known {
            return Ok(if known { yes } else { no });
        }
        let kind = yes.whole().common(&no.whole());
        let all = Box::new((condition, yes.code, no.code));
        Ok(Typed::new(Expr::Either(all), kind))
    }
    fn or(&mut self) -> Result<Typed> {
        let mut first = self.and()?;
        while let Some(at) = self.sign(b"||") {
            self.blanks_around(at, "||")?;
            self.at = at;
            self.go(2);
            let a = self.truth(first)?;
            self.operand()?;
            let other = self.and()?;
            let b = self.truth(other)?;
            first = match (known(&a), known(&b)) {
                (Some(a), Some(b)) => {
                    Typed::new(Expr::Value(Value::from_truth(a || b)), Type::Bool)
                }
                _ => Typed::new(Expr::Or(Box::new((a, b))), Type::Bool),
            };
        }
        Ok(first)
    }
    fn and(&mut self) -> Result<Typed> {
        let mut first = self.compared()?;
        while let Some(at) = self.sign(b"&&") {
            self.blanks_around(at, "&&")?;
            self.at = at;
            self.go(2);
            let a = self.truth(first)?;
            self.operand()?;
            let other = self.compared()?;
            let b = self.truth(other)?;
            first = match (known(&a), known(&b)) {
                (Some(a), Some(b)) => {
                    Typed::new(Expr::Value(Value::from_truth(a && b)), Type::Bool)
                }
                _ => Typed::new(Expr::And(Box::new((a, b))), Type::Bool),
            };
        }
        Ok(first)
    }
    /// A value that is a truth, or can be used as one.
    pub(super) fn truth(&mut self, value: Typed) -> Result<Expr> {
        if self.skips {
            return Ok(value.code);
        }
        if let Type::Void = value.kind {
            return self.fail("E1031: Cannot use void value");
        }
        if let Expr::Value(Value::Number(n @ (0 | 1))) = value.code {
            return Ok(Expr::Value(Value::from_truth(n == 1)));
        }
        if let (Expr::Value(Value::Number(_)), false) = (&value.code, self.loose()) {
            return self.fail(mismatch(&Type::Bool, &Type::Number, 0));
        }
        if self.loose() {
            return Ok(Expr::Truth(value.boxed()));
        }
        match &value.kind {
            Type::Bool => Ok(value.code),
            Type::Any | Type::Unknown | Type::Number => Ok(Expr::Truth(value.boxed())),
            kind => {
                let name = kind.name();
                self.fail(format!(
                    "E1012: Type mismatch; expected bool but got {name}"
                ))
            }
        }
    }
    fn compared(&mut self) -> Result<Typed> {
        let first = self.shifted()?;
        let at = self.ahead();
        let text = self.text_at(at);
        let known = ORDERS.iter().find(|(sign, order)| match order {
            Order::Is | Order::IsNot => starts_word(text, sign),
            _ => text.starts_with(sign),
        });
        let Some(&(sign, order)) = known else {
            return Ok(first);
        };
        if at.row != self.at.row && matches!(order, Order::More | Order::Less) {
            // A line of its own that shifts text.
            if !text.get(1).is_none_or(is_blank) {
                return Ok(first);
            }
        }
        let mut sign = String::from_utf8_lossy(sign).into_owned();
        let case = text.get(sign.len()).copied();
        if let Some(case @ (b'#' | b'?')) = case {
            sign.push(char::from(case));
        }
        self.blanks_around(at, &sign)?;
        self.at = at;
        self.go(sign.len());
        self.operand()?;
        let other = self.shifted()?;
        self.comparison(first, order, case == Some(b'?'), other)
    }
    fn comparison(&mut self, a: Typed, order: Order, folds: bool, b: Typed) -> Result<Typed> {
        use Type::*;
        let truth = |code| Ok(Typed::new(code, Bool));
        if self.skips {
            return truth(Expr::Value(Value::from_truth(false)));
        }
        let equal = matches!(
            order,
            Order::Equal | Order::Differs | Order::Is | Order::IsNot
        );
        if matches!((&a.kind, &b.kind), (Void, _) | (_, Void)) {
            return self.fail("E1031: Cannot use void value");
        }
        self.a_value(&a)?;
        self.a_value(&b)?;
        // An order with null, which has none.
        if let (false, false, Null, _) | (false, false, _, Null) =
            (equal, self.loose(), &a.kind, &b.kind)
        {
            if !matches!(order, Order::Matches | Order::MatchesNot) {
                return truth(Expr::Value(Value::from_truth(false)));
            }
        }
        // Any value can be compared with null.
        let null = |one: &Typed| matches!(one.code, Expr::Value(Value::Special(Special::Null)));
        if equal && !self.loose() && !null(&a) && !null(&b) {
            // A variable that has null is like nothing else.
            if matches!((&a.kind, &b.kind), (Null, _) | (_, Null))
                && !matches!((&a.kind, &b.kind), (Null, Null))
            {
                let differs = matches!(order, Order::Differs | Order::IsNot);
                return truth(Expr::Value(Value::from_truth(differs)));
            }
        }
        if equal && (null(&a) || null(&b)) {
            let (null_first, wanted) = (null(&a), matches!(order, Order::Equal | Order::Is));
            let same = matches!(order, Order::Is | Order::IsNot);
            if same && self.loose() {
                return truth(Expr::AnyCompare(order, folds, pair(a, b)));
            }
            if let (true, Null, Null) = (same, &a.kind, &b.kind) {
                let sign = order.sign();
                return self.fail(format!("E1037: Cannot use \"{sign}\" with special"));
            }
            let other = if null_first { b } else { a };
            if same && matches!(other.code, Expr::Value(_)) {
                // Measured: no other constant is null itself.
                return truth(Expr::Value(Value::from_truth(!wanted)));
            }
            return truth(Expr::IsNull(wanted, other.boxed()));
        }
        if matches!((&a.kind, &b.kind), (Object(_), Object(_))) && !equal {
            return self.fail("E1153: Invalid operation for object");
        }
        if self.loose() {
            return truth(Expr::AnyCompare(order, folds, pair(a, b)));
        }
        if matches!(order, Order::Matches | Order::MatchesNot) {
            return truth(Expr::TextCompare(order, folds, pair(a, b)));
        }
        if let Some(error) = cannot_compare(&a.kind, order, &b.kind) {
            return self.fail(error);
        }
        truth(match (&a.kind, &b.kind) {
            (Number, Number) => Expr::Compare(order, pair(a, b)),
            (Text, Text) => Expr::TextCompare(order, folds, pair(a, b)),
            _ => Expr::AnyCompare(order, folds, pair(a, b)),
        })
    }
    fn shifted(&mut self) -> Result<Typed> {
        let mut first = self.sum()?;
        loop {
            let at = self.ahead();
            let sign = match self.text_at(at) {
                [b'<', b'<', ..] => "<<",
                [b'>', b'>', ..] => ">>",
                _ => return Ok(first),
            };
            if at.row != self.at.row && self.text_at(at).get(2).is_some_and(|b| !is_blank(b)) {
                return Ok(first);
            }
            self.blanks_around(at, sign)?;
            self.at = at;
            self.go(2);
            self.operand()?;
            let other = self.sum()?;
            for one in [&first, &other] {
                if !self.loose() && !self.skips && !matches!(one.kind, Type::Number | Type::Any) {
                    if let Expr::Value(Value::Float(_)) = one.code {
                        return self.fail("E1282: Bitshift operands must be numbers");
                    }
                    let error = mismatch(&Type::Number, &one.kind, 0);
                    return self.fail(error);
                }
            }
            if let Expr::Value(Value::Number(n)) = &other.code {
                if *n < 0 {
                    return self.fail("E1283: Bitshift amount must be a positive number");
                }
            }
            let code = match self.loose() || !self.are_numbers(&first, &other) {
                true => Expr::AnyMath(sign.as_bytes()[0], pair(first, other)),
                false => Expr::Math(sign.as_bytes()[0], pair(first, other)),
            };
            first = Typed::new(code, Type::Number);
        }
    }
    fn are_numbers(&self, a: &Typed, b: &Typed) -> bool {
        matches!((&a.kind, &b.kind), (Type::Number, Type::Number))
    }
    fn sum(&mut self) -> Result<Typed> {
        let mut first = self.product()?;
        loop {
            let at = self.ahead();
            let text = self.text_at(at);
            let sign = match text {
                [b'.', b'.', b'=', ..] => return Ok(first),
                [b'.', b'.', ..] => "..",
                [b'+' | b'-', next, ..] if *next == text[0] && at.row != self.at.row => {
                    // A command that counts.
                    return Ok(first);
                }
                [b'+' | b'-', b'=', ..] => return Ok(first),
                [b'+', ..] => "+",
                [b'-', b'>', ..] => return Ok(first),
                [b'-', ..] => "-",
                _ => return Ok(first),
            };
            self.blanks_around(at, sign)?;
            self.at = at;
            self.go(sign.len());
            self.operand()?;
            let other = self.product()?;
            if sign == ".." {
                for one in [&first, &other] {
                    self.can_be_text(one)?;
                }
                let parts = match first.code {
                    Expr::Join(mut parts) => {
                        parts.push(other.code);
                        parts
                    }
                    code => vec![code, other.code],
                };
                first = Typed::new(Expr::Join(parts), Type::Text);
                // This grew wide, and not tall.
                self.tall -= 1;
                continue;
            }
            first = self.worked(first, sign.as_bytes()[0], other)?;
        }
    }
    /// Fail if a value of this type has no text.
    pub(super) fn can_be_text(&mut self, one: &Typed) -> Result<()> {
        use Type::*;
        if self.skips {
            return Ok(());
        }
        if self.loose() {
            return self.a_value(one);
        }
        let name = match &one.kind {
            Text | Number | Truth | Float | Bool | Null | Any | Unknown => return Ok(()),
            Void => return self.fail("E1031: Cannot use void value"),
            List(_) => "list",
            Dict(_) => "dict",
            Blob => "blob",
            Function(_) => "func",
            Job => "job",
            Channel => "channel",
            Object(_) => "object",
            Class(_) => return self.a_value(one),
            Alias(_) => "typealias",
        };
        self.fail(format!("E1105: Cannot convert {name} to string"))
    }
    /// The sum, the product, and the like of two values.
    fn worked(&mut self, a: Typed, sign: u8, b: Typed) -> Result<Typed> {
        use Type::*;
        let any = |a, b, kind| Ok(Typed::new(Expr::AnyMath(sign, pair(a, b)), kind));
        if matches!((&a.kind, &b.kind), (Void, _) | (_, Void)) && !self.skips {
            return self.fail("E1031: Cannot use void value");
        }
        self.a_value(&a)?;
        self.a_value(&b)?;
        if self.loose() || self.skips {
            return any(a, b, Any);
        }
        if let (Expr::Value(Value::Number(x)), Expr::Value(Value::Number(y))) = (&a.code, &b.code) {
            let known = match sign {
                b'+' => Some(x.wrapping_add(*y)),
                b'-' => Some(x.wrapping_sub(*y)),
                b'*' => Some(x.wrapping_mul(*y)),
                b'/' if *y != 0 => Some(x.wrapping_div(*y)),
                b'%' if *y != 0 => Some(x.wrapping_rem(*y)),
                _ => None,
            };
            if let Some(known) = known {
                return Ok(Typed::number(known));
            }
        }
        match (&a.kind, &b.kind) {
            (Number, Number) => Ok(Typed::new(Expr::Math(sign, pair(a, b)), Number)),
            (Number | Float, Number | Float) if sign != b'%' => any(a, b, Float),
            (List(x), List(y)) if sign == b'+' => {
                let kind = Type::list(x.common(y));
                any(a, b, kind)
            }
            (Blob, Blob) if sign == b'+' => any(a, b, Blob),
            (Any | Unknown, List(_) | Blob | Any | Unknown) | (List(_) | Blob, Any | Unknown)
                if sign == b'+' =>
            {
                any(a, b, Any)
            }
            (Any | Unknown, Number | Any | Unknown) | (Number, Any | Unknown) if sign == b'%' => {
                any(a, b, Number)
            }
            (Any | Unknown, Number | Float | Any | Unknown) | (Number | Float, Any | Unknown)
                if sign != b'%' =>
            {
                any(a, b, Any)
            }
            _ if sign == b'%' => self.fail("E1035: % requires number arguments"),
            _ if sign == b'+' => self.fail("E1051: Wrong argument type for +"),
            _ => {
                let sign = char::from(sign);
                self.fail(format!("E1036: {sign} requires number or float arguments"))
            }
        }
    }
    fn product(&mut self) -> Result<Typed> {
        let mut first = self.converted()?;
        loop {
            let at = self.ahead();
            let sign = match self.text_at(at) {
                [b'*' | b'/' | b'%', b'=', ..] => return Ok(first),
                [b'*', ..] => "*",
                [b'/', ..] => "/",
                [b'%', ..] => "%",
                _ => return Ok(first),
            };
            if at.row != self.at.row && self.text_at(at).get(1).is_some_and(|b| !is_blank(b)) {
                return Ok(first);
            }
            self.blanks_around(at, sign)?;
            self.at = at;
            self.go(1);
            self.operand()?;
            let other = self.converted()?;
            first = self.worked(first, sign.as_bytes()[0], other)?;
        }
    }
    /// A value with a type in front of it, which it has to have: <number>x.
    fn converted(&mut self) -> Result<Typed> {
        let is_type = matches!(self.rest(), [b'<', b, ..] if b.is_ascii_alphabetic());
        if !is_type {
            return self.single();
        }
        self.go(1);
        let kind = self.kind()?;
        if !self.reads(b">") {
            return self.fail_here("E1104: Missing >");
        }
        self.blanks();
        let value = self.single()?;
        let code = self.wanted(value, &kind, 0)?;
        Ok(Typed::new(code, self.seen(kind)))
    }
    fn single(&mut self) -> Result<Typed> {
        self.depth += 1;
        let result = match self.depth > DEPTH {
            true => self.fail("E1169: Expression too recursive: "),
            false => self.single_here(),
        };
        self.depth -= 1;
        result
    }
    fn single_here(&mut self) -> Result<Typed> {
        let sign = match self.rest() {
            [b'!', ..] => b'!',
            [b @ (b'-' | b'+'), ..] => *b,
            _ => {
                let value = self.primary()?;
                return self.parts(value);
            }
        };
        self.go(1);
        if sign != b'!' && self.rest().first().is_some_and(u8::is_ascii_digit) && !self.skips {
            // The sign belongs to the number, and what comes after it sees both.
            let mut value = self.primary()?;
            match &mut value.code {
                Expr::Value(Value::Number(n)) if sign == b'-' => {
                    value = Typed::number(n.wrapping_neg());
                }
                Expr::Value(Value::Float(x)) if sign == b'-' => *x = -*x,
                _ => {}
            }
            return self.parts(value);
        }
        if self.starts(&[sign]) && sign != b'!' {
            return self.fail_here("E15: Invalid expression: \"");
        }
        self.blanks();
        let value = self.single()?;
        if self.skips {
            return Ok(value);
        }
        self.a_value(&value)?;
        if sign == b'!' {
            let any = !self.loose() && !matches!(value.kind, Type::Bool);
            return Ok(match value.code {
                Expr::Value(value) => Typed::new(
                    Expr::Value(Value::from_truth(!value.is_something())),
                    Type::Bool,
                ),
                code if any || self.loose() => {
                    let something = Expr::Something(Box::new(code));
                    Typed::new(Expr::Not(Box::new(something)), Type::Bool)
                }
                code => Typed::new(Expr::Not(Box::new(code)), Type::Bool),
            });
        }
        match (&value.code, sign) {
            (Expr::Value(Value::Number(n)), b'-') => return Ok(Typed::number(n.wrapping_neg())),
            (Expr::Value(Value::Float(x)), b'-') => {
                return Ok(Typed::new(Expr::Value(Value::Float(-x)), Type::Float));
            }
            _ => {}
        }
        if !self.loose()
            && !matches!(
                value.kind,
                Type::Number | Type::Float | Type::Any | Type::Unknown
            )
        {
            if let Expr::Value(Value::Text(text)) = &value.code {
                let text = String::from_utf8_lossy(text).into_owned();
                return self.fail(format!("E1030: Using a String as a Number: \"{text}\""));
            }
            if let Expr::Value(_) = value.code {
                return self.fail(no_number(&value.kind));
            }
            return self.fail(mismatch(&Type::Number, &value.kind, 0));
        }
        let kind = value.kind.clone();
        let code = match sign {
            b'-' => Expr::Minus(value.boxed()),
            _ => Expr::Plus(value.boxed()),
        };
        Ok(Typed::new(code, kind))
    }

    /// Fail with the message for something that is no expression.
    pub(super) fn no_expression<T>(&mut self) -> Result<T> {
        let shown = self.shown(self.at);
        self.fail(format!("E15: Invalid expression: \"{shown}\""))
    }

    /// A name with its members and items, for what gets a value.
    pub(super) fn path(&mut self) -> Result<Typed> {
        let value = self.primary()?;
        self.parts(value)
    }
    fn primary(&mut self) -> Result<Typed> {
        let text = |text: Vec<u8>| Typed::new(Expr::Value(Value::Text(text)), Type::Text);
        match self.rest() {
            [] => self.no_expression(),
            [b'"' | b'\'', ..] => {
                let (made, rest) = match read_quoted(self.rest()) {
                    Ok((made, rest)) => (made, rest.len()),
                    Err(error) => {
                        let shown = self.rest().to_vec();
                        return Err(self.editor.blame(&shown, error));
                    }
                };
                self.go(self.rest().len() - rest);
                Ok(text(made))
            }
            [b'$', b'"' | b'\'', ..] => self.filled(),
            [b'0', b'z' | b'Z', ..] => {
                self.go(2);
                let mut bytes = Vec::new();
                let digit = |b: Option<&u8>| char::from(*b?).to_digit(16);
                while let Some(high) = digit(self.rest().first()) {
                    let Some(low) = digit(self.rest().get(1)) else {
                        return self.fail(
                            "E973: Blob literal should have an even number of hex characters",
                        );
                    };
                    bytes.push((high * 16 + low) as u8);
                    self.go(2);
                    if self.starts(b".") && digit(self.rest().get(1)).is_some() {
                        self.go(1);
                    }
                }
                Ok(Typed::new(Expr::Value(blob(bytes)), Type::Blob))
            }
            [b'0'..=b'9', ..] => self.numeral(),
            [b'[', ..] => self.list(),
            [b'{', ..] => self.dictionary(),
            [b'(', ..] => {
                if let Some(lambda) = self.lambda()? {
                    return Ok(lambda);
                }
                self.go(1);
                self.space();
                let value = self.expression()?;
                self.space();
                if !self.reads(b")") {
                    return self.fail("E110: Missing ')'");
                }
                Ok(value)
            }
            [b'&', ..] => self.option(),
            [b'$', rest @ ..] => {
                let count = 1 + word_length(rest);
                if count == 1 {
                    return self.fail("E1002: Syntax error at $");
                }
                let name = self.rest()[..count].to_vec();
                self.go(count);
                Ok(Typed::new(Expr::Older(name), self.seen(Type::Text)))
            }
            [b'@', register, ..] => {
                let register = *register;
                if !(register.is_ascii_alphanumeric() || b"\"-:.%#=*+~/_@".contains(&register)) {
                    let sign = char::from(register);
                    return self.fail(format!("E354: Invalid register name: '{sign}'"));
                }
                self.go(2);
                let code = Expr::Older(vec![b'@', register]);
                Ok(Typed::new(code, self.seen(Type::Text)))
            }
            [b, ..] if b.is_ascii_alphabetic() || *b == b'_' => self.named(),
            [b'<', ..] if crate::expression::own_script(self.rest()) => self.named(),
            _ => self.no_expression(),
        }
    }
    fn numeral(&mut self) -> Result<Typed> {
        // A ' between digits only makes them easier to read.
        let rest = self.rest();
        let digits = |s: &[u8]| {
            let mut at = 0;
            while at < s.len()
                && (is_word(&s[at])
                    || s[at] == b'\''
                        && at > 0
                        && s.get(at + 1).is_some_and(u8::is_ascii_hexdigit)
                        && s[at - 1].is_ascii_hexdigit())
            {
                at += 1;
            }
            at
        };
        if let Some(length) = float_length(rest) {
            let value = parsed(&rest[..length]);
            self.go(length);
            return Ok(Typed::new(Expr::Value(Value::Float(value)), Type::Float));
        }
        let length = digits(rest);
        let word: Vec<u8> = rest[..length]
            .iter()
            .copied()
            .filter(|b| *b != b'\'')
            .collect();
        let mut s = &word[..];
        // Without a letter, a 0 in front of a number changes nothing.
        let zeros = match &word[..] {
            [b'0', b'0'..=b'9', ..] => word.iter().take_while(|b| **b == b'0').count(),
            _ => 0,
        };
        if zeros > 0 && zeros < word.len() {
            s = &s[zeros..];
        } else if zeros > 0 {
            s = &s[zeros - 1..];
        }
        let number = crate::value::constant(&mut s);
        match number.filter(|_| s.is_empty()) {
            Some(number) => {
                self.go(length);
                Ok(Typed::number(number))
            }
            None => self.no_expression(),
        }
    }
    fn option(&mut self) -> Result<Typed> {
        let rest = &self.rest()[1..];
        let scope = usize::from(matches!(rest, [b'g' | b'l', b':', ..])) * 2;
        let count = rest[scope..].iter().take_while(|b| is_name(b)).count();
        if count == 0 {
            return self.fail_here("E112: Option name missing: ");
        }
        let name = rest[scope..scope + count].to_vec();
        let whole = self.rest()[..1 + scope + count].to_vec();
        let known = self.editor.read_option(&whole[1..1 + scope], &name);
        self.go(whole.len());
        let kind = match known {
            _ if self.skips => Type::Any,
            None => return Err(self.editor.blame(&name, crate::script::NO_OPTION)),
            Some(Value::Text(_)) => Type::Text,
            Some(_) if self.is_truth_option(&name) => Type::Bool,
            Some(_) => Type::Number,
        };
        Ok(Typed::new(Expr::Older(whole), self.seen(kind)))
    }
    pub(super) fn is_truth_option(&self, name: &[u8]) -> bool {
        std::str::from_utf8(name).is_ok_and(crate::settings::is_flag)
    }
    /// A text with expressions in braces.
    fn filled(&mut self) -> Result<Typed> {
        let start = self.at;
        let quote = self.rest()[1];
        self.go(2);
        let mut parts = Vec::new();
        let mut plain = Vec::new();
        loop {
            match self.rest() {
                [] => {
                    let shown = self.shown(start);
                    let kind = if quote == b'"' {
                        "E114: Missing double quote"
                    } else {
                        "E115: Missing single quote"
                    };
                    return self.fail(format!("{kind}: {}", &shown[1..]));
                }
                [b @ (b'{' | b'}'), next, ..] if b == next => {
                    plain.push(*b);
                    self.go(2);
                }
                [b'}', ..] => {
                    let shown = self.shown(Place {
                        col: start.col + 2,
                        ..start
                    });
                    return self.fail(format!(
                        "E1278: Stray '}}' without a matching '{{': {shown}"
                    ));
                }
                [b'{', ..] => {
                    let open = self.at;
                    self.go(1);
                    self.space();
                    let value = self.expression()?;
                    self.space();
                    if !self.reads(b"}") {
                        let shown = self.shown(open);
                        return self.fail(format!("E1279: Missing '}}': {shown}"));
                    }
                    if !plain.is_empty() {
                        parts.push(Expr::Value(Value::Text(std::mem::take(&mut plain))));
                    }
                    parts.push(Expr::Text(value.boxed()));
                }
                [b'\'', b'\'', ..] if quote == b'\'' => {
                    plain.push(b'\'');
                    self.go(2);
                }
                [b, ..] if *b == quote => {
                    self.go(1);
                    break;
                }
                [b'\\', ..] if quote == b'"' => {
                    let rest = self.rest();
                    let left = crate::expression::escaped(&rest[1..], &mut plain).map(<[u8]>::len);
                    let count = rest.len() - left.unwrap_or(0);
                    self.go(count);
                }
                [b, ..] => {
                    plain.push(*b);
                    self.go(1);
                }
            }
        }
        if !plain.is_empty() || parts.is_empty() {
            parts.push(Expr::Value(Value::Text(plain)));
        }
        Ok(Typed::new(Expr::Join(parts), Type::Text))
    }
    /// Go over a comma between items. False if something else is there.
    fn comma(&mut self) -> Result<bool> {
        if self.rest().first().is_some_and(is_blank) {
            let after = &self.rest()[blanks(self.rest())..];
            if after.starts_with(b",") {
                self.blanks();
                return self.fail_here("E1068: No white space allowed before ',': ");
            }
        }
        self.space();
        if !self.reads(b",") {
            return Ok(false);
        }
        if !matches!(self.rest().first(), Some(b']' | b'}')) {
            self.blank_after(",")?;
        }
        self.space();
        Ok(true)
    }
    /// Fail for a class or the name of a type where a value has to be.
    fn a_value(&mut self, one: &Typed) -> Result<()> {
        if self.skips {
            return Ok(());
        }
        self.no_alias(&one.kind)?;
        if let Expr::Value(Value::Class(Some(class))) = &one.code {
            let name = String::from_utf8_lossy(&class.name).into_owned();
            return self.fail(match class.is_enum() {
                true => format!("E1421: Enum \"{name}\" cannot be used as a value"),
                false => format!("E1405: Class \"{name}\" cannot be used as a value"),
            });
        }
        Ok(())
    }
    fn list(&mut self) -> Result<Typed> {
        self.go(1);
        let mut items = Vec::new();
        let mut item = Type::Unknown;
        self.space();
        while !self.starts(b"]") {
            if self.rest().is_empty() {
                return self.fail("E697: Missing end of List ']': ");
            }
            let value = self.expression()?;
            self.a_value(&value)?;
            item = item.common(&value.kind);
            items.push(value.code);
            if !self.comma()? {
                if self.rest().is_empty() {
                    return self.fail("E697: Missing end of List ']': ");
                }
                if !self.starts(b"]") {
                    return self.fail_here("E696: Missing comma in List: ");
                }
                break;
            }
        }
        self.go(1);
        Ok(Typed::new(Expr::List(items, None), Type::list(item)))
    }
    fn dictionary(&mut self) -> Result<Typed> {
        self.go(1);
        let mut items: Vec<(Expr, Expr)> = Vec::new();
        let mut item = Type::Unknown;
        const NO_END: &str = "E723: Missing end of Dictionary '}': ";
        self.space();
        while !self.starts(b"}") {
            if self.rest().is_empty() {
                return self.fail(NO_END);
            }
            let start = self.at;
            let key = match self.rest() {
                [b'[', ..] => {
                    self.go(1);
                    self.space();
                    let key = self.expression()?;
                    self.space();
                    if !self.reads(b"]") {
                        return self.fail("E1139: Missing matching bracket after dict key");
                    }
                    self.can_be_text(&key)?;
                    Expr::Text(key.boxed())
                }
                [b'\'' | b'"', ..] | [b'$', b'\'' | b'"', ..] => self.primary()?.code,
                rest => {
                    let count = rest
                        .iter()
                        .take_while(|b| is_word(b) || **b == b'-')
                        .count();
                    if count == 0 {
                        return self.fail_here("E1014: Invalid key: ");
                    }
                    let key = rest[..count].to_vec();
                    self.go(count);
                    Expr::Value(Value::Text(key))
                }
            };
            if self.rest().first().is_some_and(is_blank)
                && self.rest()[blanks(self.rest())..].starts_with(b":")
            {
                self.blanks();
                return self.fail_here("E1068: No white space allowed before ':': ");
            }
            if !self.reads(b":") {
                let shown = self.shown(start);
                return self.fail(format!("E720: Missing colon in Dictionary: {shown}"));
            }
            self.blank_after(":")?;
            self.space();
            if let Expr::Value(Value::Text(key)) = &key {
                let same = |(other, _): &(Expr, Expr)| matches!(other, Expr::Value(Value::Text(other)) if other == key);
                if items.iter().any(same) {
                    let key = quoted(key);
                    return Err(self
                        .editor
                        .blame(&key, "E721: Duplicate key in Dictionary:"));
                }
            }
            let value = self.expression()?;
            self.a_value(&value)?;
            item = item.common(&value.kind);
            items.push((key, value.code));
            if !self.comma()? {
                if self.rest().is_empty() {
                    return self.fail(NO_END);
                }
                if !self.starts(b"}") {
                    return self.fail_here("E722: Missing comma in Dictionary: ");
                }
                break;
            }
        }
        self.go(1);
        Ok(Typed::new(Expr::Dict(items, None), Type::dict(item)))
    }

    /// The constants that are words.
    fn constant(&mut self, word: &[u8]) -> Option<Typed> {
        let typed = |value, kind| Some(Typed::new(Expr::Value(value), kind));
        let null = || Value::Special(Special::Null);
        match word {
            b"true" => typed(Value::from_truth(true), Type::Bool),
            b"false" => typed(Value::from_truth(false), Type::Bool),
            b"null" => typed(null(), Type::Null),
            b"null_string" => typed(Value::Text(Vec::new()), Type::Text),
            b"null_list" => typed(Value::no_list(), Type::list(Type::Unknown)),
            b"null_dict" => typed(Value::no_dict(), Type::dict(Type::Unknown)),
            b"null_blob" => typed(Value::no_blob(), Type::Blob),
            b"null_function" | b"null_partial" => {
                typed(Value::Function(super::no_function()), Type::function())
            }
            b"null_job" => typed(Value::Job(None), Type::Job),
            b"null_channel" => typed(Value::Channel(None), Type::Channel),
            b"null_object" => typed(Value::Object(None), Type::Object(None)),
            b"null_class" => typed(Value::Class(None), Type::Class(None)),
            _ => None,
        }
    }
    /// How long the name is that starts here, with the letter of a scope and with the parts of
    /// one of autoload.
    pub(super) fn name_length(&self) -> usize {
        let rest = self.rest();
        let scoped = matches!(rest, [b'g' | b'b' | b'w' | b't' | b'v' | b's' | b'a' | b'l', b':', b, ..] if is_word(b) )
            || matches!(rest, [b'g' | b'b' | b'w' | b't' | b's' | b'v', b':', ..] if !rest.get(2).is_some_and(|b| is_word(b) || is_blank(b)) && rest.len() > 2);
        let start = if scoped || matches!(rest, [b'g' | b'b' | b'w' | b't' | b'v', b':']) {
            2
        } else {
            0
        };
        let start = if crate::expression::own_script(rest) {
            5
        } else {
            start
        };
        let part = |b: &&u8| is_word(b) || **b == b'#';
        let count = rest[start..].iter().take_while(part).count();
        let name = &rest[start..start + count];
        // A # that nothing follows is a comment.
        let count = count - name.iter().rev().take_while(|b| **b == b'#').count();
        start + count
    }
    fn named(&mut self) -> Result<Typed> {
        let count = self.name_length();
        let whole = self.at;
        let name = self.rest()[..count].to_vec();
        if name.is_empty() {
            return self.no_expression();
        }
        let called = self.rest().get(count) == Some(&b'(');
        if !called {
            if let Some(constant) = self.constant(&name) {
                self.go(count);
                return Ok(constant);
            }
        }
        if name == b"this" || name == b"super" {
            return self.of_object(&name);
        }
        self.go(count);
        if self.skips {
            if called {
                self.arguments(&name)?;
            }
            return Ok(Typed::new(Expr::Value(Value::Number(0)), Type::Any));
        }
        if name == b"_" && !called {
            return self.fail("E1181: Cannot use an underscore here");
        }
        if matches!(&name[..], [b's' | b'a' | b'l', b':', ..]) && self.scope.new {
            let shown = String::from_utf8_lossy(&name).into_owned();
            return match name[0] {
                b's' => self.fail(format!("E1268: Cannot use s: in Vim9 script: {shown}")),
                _ if !self.loose() => self.fail(format!("E1075: Namespace not supported: {shown}")),
                _ => self.fail(format!("E121: Undefined variable: {shown}")),
            };
        }
        if let Some(found) = self.found(&name)? {
            return self.of_found(found, &name, called, whole);
        }
        if name.starts_with(b"v:") || matches!(&name[..], [b'g' | b'b' | b'w' | b't', b':', ..]) {
            if called && name.starts_with(b"g:") {
                let given = self.arguments(&name[2..])?;
                return self.call_global(&name, given);
            }
            let kind = match &name[..] {
                [b'v', b':', own @ ..] => {
                    if self.editor.variable(&name).is_none() && !self.editor.is_own_variable(own) {
                        let own = own.to_vec();
                        let shown = String::from_utf8_lossy(&own).into_owned();
                        return self.fail(match self.loose() {
                            true => format!("E121: Undefined variable: v:{shown}"),
                            false => format!("E1001: Variable not found: {shown}"),
                        });
                    }
                    builtins::type_of_variable(own)
                }
                [_, _] => Type::dict(Type::Any),
                _ => Type::Any,
            };
            return Ok(Typed::new(Expr::Named(name), self.seen(kind)));
        }
        if called {
            return self.call_plain(&name);
        }
        if name.contains(&b'#') {
            return Ok(Typed::new(Expr::Named(name), Type::Any));
        }
        // A function without a call is a value too, if it is one of a script.
        if self.editor.functions.contains_key(&name) {
            let value = self.editor.callee(&[Value::Text(name)], false, self.out)?;
            let kind = self.seen(Type::of(&value));
            return Ok(Typed::new(Expr::Value(value), kind));
        }
        let shown = String::from_utf8_lossy(&name).into_owned();
        self.fail(match self.loose() {
            true => format!("E121: Undefined variable: {shown}"),
            false => format!("E1001: Variable not found: {shown}"),
        })
    }
    /// Whether a name that is called is a function of the editor, whatever variable has it too.
    fn is_builtin(&self, name: &[u8]) -> bool {
        name.first().is_some_and(u8::is_ascii_lowercase)
            && (crate::known::is_known(name) || super::late::has_function(name))
    }
    /// Something that a name stands for.
    fn of_found(&mut self, found: Found, name: &[u8], called: bool, whole: Place) -> Result<Typed> {
        let value = match found {
            Found::Variable(..) | Found::Entry(Entry::Var(_))
                if called && self.is_builtin(name) =>
            {
                return self.call_plain(name);
            }
            Found::Variable(code, kind) => {
                let kind = self.seen(kind);
                if called {
                    let given = self.arguments(name)?;
                    let small = name.first().is_some_and(u8::is_ascii_lowercase);
                    if small && !self.loose() && !matches!(kind, Type::Function(_)) {
                        // No variable for a function has such a name.
                        let shown = String::from_utf8_lossy(name).into_owned();
                        return self.fail(format!("E117: Unknown function: {shown}"));
                    }
                    return self.call_value(Typed::new(code, kind), given, name);
                }
                return Ok(Typed::new(code, kind));
            }
            Found::Entry(entry) => entry,
        };
        match value {
            Entry::Function(def) if called => {
                let given = self.arguments(name)?;
                self.call_def(&def, given)
            }
            Entry::Function(def) => {
                let kind = self.seen(def.kind());
                Ok(Typed::new(Expr::Function(def), kind))
            }
            Entry::Import(import) => self.of_import(&import, name, whole),
            Entry::Class(class, _) => self.of_class(&class, name),
            Entry::Alias(alias, _) => {
                if let Type::Object(Some(class)) = &alias.kind {
                    let class = class.clone();
                    return self.of_class(&class, name);
                }
                let value = Value::Alias(alias.clone());
                Ok(Typed::new(Expr::Value(value), Type::Alias(alias)))
            }
            Entry::Var(var) => {
                let kind = self.seen(var.kind.borrow().clone());
                let value = Typed::new(Expr::Shared(var.slot.clone()), kind);
                if called {
                    let given = self.arguments(name)?;
                    return self.call_value(value, given, name);
                }
                Ok(value)
            }
        }
    }

    /// The arguments of a call, from its parenthesis on.
    pub(super) fn arguments(&mut self, name: &[u8]) -> Result<Vec<Typed>> {
        let late = std::mem::replace(&mut self.late, false);
        let given = self.arguments_here(name);
        self.late = late;
        given
    }
    fn arguments_here(&mut self, name: &[u8]) -> Result<Vec<Typed>> {
        self.go(1);
        let mut given = Vec::new();
        self.space();
        while !self.starts(b")") {
            if self.rest().is_empty() {
                let shown = String::from_utf8_lossy(name).into_owned();
                let _ = shown;
                return self.fail("E110: Missing ')'");
            }
            given.push(self.expression()?);
            if !self.comma()? {
                if self.rest().is_empty() {
                    return self.fail("E110: Missing ')'");
                }
                if !self.starts(b")") {
                    let shown = String::from_utf8_lossy(name).into_owned();
                    let rest = self.shown(self.at);
                    return self.fail(
                        format!("E116: Invalid arguments for function {shown}: {rest}")
                            .trim_end_matches(": ")
                            .to_owned(),
                    );
                }
                break;
            }
        }
        self.go(1);
        Ok(given)
    }
    /// Check the arguments of a call against what the function takes, as far as that is known.
    pub(super) fn checked(
        &mut self,
        signature: &Signature,
        given: Vec<Typed>,
        name: &[u8],
        before: usize,
    ) -> Result<Vec<Expr>> {
        if !signature.known {
            return Ok(given.into_iter().map(|one| one.code).collect());
        }
        // At the level of a script, a function has the name that the script calls it by.
        let short = name.strip_prefix(b"<SNR>").filter(|_| self.loose());
        let short = short.and_then(|name| Some(&name[name.iter().position(|b| *b == b'_')? + 1..]));
        let name = short.unwrap_or(name);
        let count = given.len() + before;
        let shown = || String::from_utf8_lossy(name).into_owned();
        if count < signature.least {
            return self.fail(format!(
                "E119: Not enough arguments for function: {}",
                shown()
            ));
        }
        if count > signature.params.len() && !signature.rest {
            return self.fail(format!(
                "E118: Too many arguments for function: {}",
                shown()
            ));
        }
        let mut codes = Vec::with_capacity(given.len());
        for (at, value) in given.into_iter().enumerate() {
            let at = at + before;
            let none = match &value.code {
                Expr::Value(Value::Special(Special::None)) => true,
                Expr::Named(name) => name == b"v:none",
                _ => false,
            };
            codes.push(match signature.param(at) {
                // v:none stands for what the parameter usually has.
                Some(_) if none && at >= signature.least => value.code,
                Some(kind) => {
                    let kind = kind.clone();
                    self.wanted(value, &kind, at.min(200) as u8 + 1)?
                }
                None => value.code,
            });
        }
        Ok(codes)
    }
    pub(super) fn call_def(&mut self, def: &Rc<Def>, given: Vec<Typed>) -> Result<Typed> {
        let signature = def.signature();
        let given = self.checked(&signature, given, &def.name.clone(), 0)?;
        let kind = self.seen(signature.returns.clone());
        Ok(Typed::new(Expr::Call(def.clone(), given), kind))
    }
    /// Call what a value is.
    pub(super) fn call_value(
        &mut self,
        value: Typed,
        given: Vec<Typed>,
        name: &[u8],
    ) -> Result<Typed> {
        if self.skips {
            return Ok(value);
        }
        let returns = match &value.kind {
            Type::Function(signature) => {
                let signature = signature.clone();
                let given = self.checked(&signature, given, name, 0)?;
                let kind = match &signature.returns {
                    Type::Unknown => Type::Any,
                    kind => kind.clone(),
                };
                return Ok(Typed::new(Expr::CallValue(value.boxed(), given), kind));
            }

            Type::Any | Type::Unknown => Type::Any,
            _ => {
                let shown = String::from_utf8_lossy(name).into_owned();
                return self.fail(format!("E1085: Not a callable type: {shown}"));
            }
        };
        let given = given.into_iter().map(|one| one.code).collect();
        Ok(Typed::new(Expr::CallValue(value.boxed(), given), returns))
    }
    fn call_global(&mut self, name: &[u8], given: Vec<Typed>) -> Result<Typed> {
        let plain = name.strip_prefix(b"g:").unwrap_or(name);
        let known = self.editor.functions.get(plain).cloned();
        let own = known.as_ref().and_then(|function| super::def_of(function));
        if let Some(def) = own.filter(|_| !self.editor.has_variable(name)) {
            let signature = def.signature();
            let given = self.checked(&signature, given, plain, 0)?;
            let kind = self.seen(signature.returns.clone());
            return Ok(Typed::new(Expr::CallNamed(name.to_vec(), given), kind));
        }
        let given = given.into_iter().map(|one| one.code).collect();
        Ok(Typed::new(Expr::CallNamed(name.to_vec(), given), Type::Any))
    }
    /// A call of a function by its name: one of the editor, or one that all scripts see.
    fn call_plain(&mut self, name: &[u8]) -> Result<Typed> {
        let given = self.arguments(name)?;
        self.call_with(name, given)
    }
    pub(super) fn call_with(&mut self, name: &[u8], given: Vec<Typed>) -> Result<Typed> {
        if self.skips {
            return Ok(Typed::new(Expr::Value(Value::Number(0)), Type::Any));
        }
        if name.starts_with(b"s:") {
            // A function of a script of the older language.
            let given = given.into_iter().map(|one| one.code).collect();
            let whole = self.editor.function_name(name);
            return Ok(Typed::new(Expr::CallNamed(whole, given), Type::Any));
        }
        if name.first().is_some_and(u8::is_ascii_lowercase) && !name.contains(&b'#') {
            return self.call_builtin(name, given);
        }
        if self.editor.hides_function(name) {
            let shown = String::from_utf8_lossy(name).into_owned();
            return self.fail(format!("E117: Unknown function: {shown}"));
        }
        let own = self.editor.functions.contains_key(name);
        if !own && !name.contains(&b'#') && !crate::expression::own_script(name) && !self.loose() {
            // It may be there when this runs.
            let given = given.into_iter().map(|one| one.code).collect();
            return Ok(Typed::new(Expr::CallNamed(name.to_vec(), given), Type::Any));
        }
        self.call_global(name, given)
    }
    fn call_builtin(&mut self, name: &[u8], given: Vec<Typed>) -> Result<Typed> {
        if let (b"exists_compiled" | b"has", false) = (name, self.loose()) {
            let text = match &given[..] {
                [Typed {
                    code: Expr::Value(Value::Text(text)),
                    ..
                }] => Some(text.clone()),
                _ => None,
            };
            match text {
                Some(text) => return self.known_now(name, text),
                None if name == b"exists_compiled" => {
                    return self
                        .fail("E1232: Argument of exists_compiled() must be a literal string");
                }
                None => {}
            }
        }
        let Some((known, least, most)) = crate::known::counts(name) else {
            let shown = String::from_utf8_lossy(name).into_owned();
            let error = format!("E117: Unknown function: {shown}");
            if super::late::has_function(name) && !self.loose() {
                let code = Expr::Fail(crate::functions::WHOLE, error.into_bytes());
                return Ok(Typed::new(code, Type::Any));
            }
            return self.fail(error);
        };
        if given.len() < least || given.len() > most {
            let how = if given.len() < least {
                "E119: Not enough"
            } else {
                "E118: Too many"
            };
            return self.fail(format!("{how} arguments for function: {known}"));
        }
        if let [Typed {
            kind: Type::Void, ..
        }, ..] = &given[..]
        {
            return self.fail("E1031: Cannot use void value");
        }
        if !self.loose() {
            builtins::check(self, known, &given)?;
        }
        let kinds: Vec<Type> = given.iter().map(|one| one.kind.clone()).collect();
        let kind = match builtins::returns(known, &kinds) {
            Type::Number if builtins::is_truth(known) => Type::Truth,
            // What it gives to a script that takes it is a number.
            Type::Void if self.loose() && !self.saying => Type::Any,
            kind => kind,
        };
        let mut codes: Vec<Expr> = given.into_iter().map(|one| one.code).collect();
        let mut found = builtins::found(known);
        found.free = match (known, codes.first()) {
            ("map", Some(first)) if !self.is_declared(first) => Free::Alone,
            _ => Free::Never,
        };
        let kind = match kind {
            Type::List(_) if found.free == Free::Alone => Type::list(Type::Any),
            Type::Dict(_) if found.free == Free::Alone => Type::dict(Type::Any),
            kind => kind,
        };
        let kind = self.seen(kind);
        let code = match (known, codes.len()) {
            ("len", 1) => Expr::Length(Box::new(codes.remove(0))),
            _ => Expr::Builtin(known, found, codes),
        };
        Ok(Typed::new(code, kind))
    }
    /// What has() or exists_compiled() gives, which is known when the function is made.
    fn known_now(&mut self, name: &[u8], about: Vec<u8>) -> Result<Typed> {
        let name = match name {
            b"has" => name,
            _ => b"exists",
        };
        let value = self
            .editor
            .builtin(name, vec![Value::Text(about)], self.out)?;
        let there = value.is_something();
        Ok(Typed::number(i64::from(there)))
    }

    /// Fail for the name of a type where a value stays.
    pub(super) fn no_alias(&mut self, kind: &Type) -> Result<()> {
        let Type::Alias(alias) = kind else {
            return Ok(());
        };
        if !self.loose() {
            return self.fail("E1407: Cannot use a Typealias as a variable or value");
        }
        let name = String::from_utf8_lossy(&alias.name).into_owned();
        self.fail(format!(
            "E1403: Type alias \"{name}\" cannot be used as a value"
        ))
    }
    /// Make a value fit where a type is wanted. The number is that of an argument, or 0. That
    /// says nothing to a list of what its items are: only a variable does (`marked`).
    pub(super) fn wanted(&mut self, value: Typed, want: &Type, argument: u8) -> Result<Expr> {
        let Typed { code, kind, truth } = value;
        if self.skips {
            return Ok(code);
        }
        self.no_alias(&kind)?;
        if let (Expr::Value(Value::Number(n @ (0 | 1))), Type::Bool) = (&code, want) {
            return Ok(Expr::Value(Value::from_truth(*n == 1)));
        }
        if let (true, false, Type::Bool) = (truth, self.loose(), want) {
            return Ok(Expr::Something(Box::new(code)));
        }
        if let Type::Void = kind {
            return self.fail("E1031: Cannot use void value");
        }
        if want.is_open() {
            return Ok(code);
        }
        let later = |code| Ok(Expr::Check(Box::new(code), Rc::new(want.clone()), argument));
        if self.loose() {
            return later(code);
        }
        match want.takes(&kind) {
            Fit::Yes => Ok(match (code, want) {
                // Who gets it may not put other things in it.
                (code @ Expr::Value(_), Type::List(_) | Type::Dict(_)) => return later(code),
                (code, _) => code,
            }),
            Fit::Later => later(code),
            Fit::No if self.late => later(code),
            Fit::No => self.fail(mismatch(want, &kind, argument)),
        }
    }
}

/// The code of a value for a variable of a type. Measured: a list or a dictionary can take
/// anything until it has been in a variable that says what its items are, and so can those in
/// it. A parameter, the variable of an object, a <type> in front of a value, and a function that
/// gives the list back tell it nothing.
pub(super) fn marked(code: Expr, kind: &Type) -> Expr {
    match (code, kind) {
        (code, Type::List(item) | Type::Dict(item)) if matches!(**item, Type::Unknown) => code,
        (Expr::List(items, _), Type::List(item)) => {
            let items = items.into_iter().map(|one| marked(one, item));
            Expr::List(items.collect(), Some(item.clone()))
        }
        (Expr::Dict(items, _), Type::Dict(item)) => {
            let items = items.into_iter().map(|(key, one)| (key, marked(one, item)));
            Expr::Dict(items.collect(), Some(item.clone()))
        }
        (code, Type::List(item) | Type::Dict(item)) if !item.is_open() => match code {
            Expr::Value(_) | Expr::Marked(..) | Expr::Fail(..) => code,
            _ => Expr::Marked(Box::new(code), Rc::new(kind.clone())),
        },
        (code, _) => code,
    }
}
/// Whether a condition that is known when the function is made holds.
fn known(code: &Expr) -> Option<bool> {
    match code {
        Expr::Value(Value::Special(Special::True)) => Some(true),
        Expr::Value(Value::Special(Special::False)) => Some(false),
        _ => None,
    }
}

/// The message for a value of the wrong type.
pub(super) fn mismatch(want: &Type, have: &Type, argument: u8) -> String {
    let (want, have) = (want.name(), have.name());
    match argument {
        0 => format!("E1012: Type mismatch; expected {want} but got {have}"),
        n => format!("E1013: Argument {n}: type mismatch, expected {want} but got {have}"),
    }
}

/// What is wrong with a comparison of values of two types.
pub(super) fn cannot_compare(a: &Type, order: Order, b: &Type) -> Option<String> {
    use Type::*;
    if a.is_open() || b.is_open() {
        return None;
    }
    let equal = matches!(
        order,
        Order::Equal | Order::Differs | Order::Is | Order::IsNot
    );
    let sign = order.sign();
    if let Order::Is | Order::IsNot = order {
        let pair = (a, b);
        if matches!(
            pair,
            (Number, Number) | (Float, Float) | (Bool, Bool) | (Null, Null)
        ) {
            return Some(format!("E1037: Cannot use \"{sign}\" with {}", a.name()));
        }
    }
    let both = match (a, b) {
        (Number | Float, Number | Float) | (Text, Text) => return None,
        (Dict(_), Dict(_)) | (Function(_), Function(_)) => return None,
        (Bool, Bool) | (Null, Null) | (List(_), List(_)) => true,
        (Blob, Blob) => true,
        (Job, Job) | (Channel, Channel) => !matches!(order, Order::Is | Order::IsNot),
        (Object(_), Object(_)) | (Class(_), Class(_)) => true,
        _ => false,
    };
    match both {
        true if equal => None,
        _ => Some(format!(
            "E1072: Cannot compare {} with {}",
            short(a),
            short(b)
        )),
    }
}
/// The name of a type without that of its items.
pub(super) fn short(kind: &Type) -> String {
    match kind {
        Type::List(_) => "list".into(),
        Type::Dict(_) => "dict".into(),
        Type::Function(_) => "func".into(),
        Type::Object(_) => "object".into(),
        Type::Class(_) => "class".into(),
        kind => kind.name(),
    }
}
