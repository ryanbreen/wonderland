//! Expressions. `expr` puts a value in a register, `value` in any, and `effect` in none.
//! They leave `next`, the first free register, where it was, except for the one that `value`
//! takes.
use super::*;
use crate::bigint::BigInt;

/// Where an assignment goes.
#[derive(Clone, Copy)]
pub(super) enum Dest {
    Name(Name, u32),
    /// A name whose place was looked up already.
    Resolved(Name, R),
    Member(R, Name, u32),
    Index(R, R, u32),
    Private(R, R, u32),
    /// `this`, and the function with the key after it.
    Super(R, R, u32),
}

/// Whether an expression may write to a variable while it runs. Those that are too deep to
/// tell may.
fn writes(e: &Expr, depth: u32) -> bool {
    let inner = |e: &Expr| depth > 5 || writes(e, depth + 1);
    let elem = |e: &Elem| match e {
        Elem::Hole => false,
        Elem::One(e) | Elem::Spread(e) => inner(e),
    };
    match &e.kind {
        Ex::Null | Ex::Bool(_) | Ex::Num(_) | Ex::Str(_) | Ex::Big(_) | Ex::RegExp(..) => false,
        Ex::Name(_) | Ex::This | Ex::NewTarget | Ex::ImportMeta | Ex::Function(_) => false,
        Ex::Member(e, ..) | Ex::Paren(e) | Ex::Chain(e) | Ex::Unary(_, e) | Ex::Await(e) => {
            inner(e)
        }
        Ex::Binary(_, a, b) | Ex::Logical(_, a, b) | Ex::Index(a, b, _) => inner(a) || inner(b),
        Ex::Call(f, args, _) | Ex::New(f, args) => inner(f) || args.iter().any(elem),
        Ex::Array(list) => list.iter().any(elem),
        Ex::Template(_, list) => list.iter().any(inner),
        _ => true,
    }
}
/// Whether an expression can run other code, for all that can be seen.
fn runs_code(e: &Expr) -> bool {
    !matches!(
        bare(e).kind,
        Ex::Null
            | Ex::Bool(_)
            | Ex::Num(_)
            | Ex::Str(_)
            | Ex::Big(_)
            | Ex::RegExp(..)
            | Ex::Name(_)
            | Ex::This
            | Ex::Function(_)
    )
}
/// Whether the register of the result is written only once everything else has happened.
fn writes_last(e: &Expr) -> bool {
    match &e.kind {
        Ex::Paren(e) => writes_last(e),
        Ex::Null | Ex::Bool(_) | Ex::Num(_) | Ex::Str(_) | Ex::Big(_) | Ex::RegExp(..) => true,
        Ex::Name(_) | Ex::Binary(..) | Ex::Call(..) | Ex::New(..) | Ex::Function(_) => true,
        Ex::Member(..) | Ex::Index(..) | Ex::Private(..) => true,
        Ex::Unary(..) => true,
        _ => false,
    }
}

/// A function or a class without a name, which takes that of its variable.
pub(super) fn is_anonymous(e: &Expr) -> bool {
    match &bare(e).kind {
        Ex::Function(f) => f.name.is_none(),
        Ex::Class(c) => c.name.is_none(),
        _ => false,
    }
}
fn small(e: &Expr) -> Option<i32> {
    match e.kind {
        Ex::Num(n) if f64::from(n as i32).to_bits() == n.to_bits() => Some(n as i32),
        _ => None,
    }
}
/// The operands of a row of `&&`, of `||`, or of `??`.
fn chain(op: LogOp, e: &Expr) -> Vec<&Expr> {
    let mut out = vec![];
    let mut at = e;
    while let Ex::Logical(o, a, b) = &at.kind {
        if *o != op {
            break;
        }
        out.push(&**b);
        at = a;
    }
    out.push(at);
    out.reverse();
    out
}

impl Compiler<'_> {
    pub(super) fn value(&mut self, e: &Expr) -> Out<R> {
        let e = bare(e);
        match &e.kind {
            Ex::Name(name) if *name != names::undefined => {
                self.at(e.pos);
                Ok(self.load(*name, None))
            }
            Ex::This => {
                self.at(e.pos);
                Ok(self.this(None))
            }
            _ => {
                let d = self.temp();
                self.expr(e, d)?;
                Ok(d)
            }
        }
    }
    /// The same, for a value that has to outlive what `later` does.
    fn value_before(&mut self, e: &Expr, later: &[&Expr]) -> Out<R> {
        let mark = self.f.next;
        let r = self.value(e)?;
        let is_local = matches!(bare(e).kind, Ex::Name(_)) && u32::from(r) < mark;
        if is_local && later.iter().any(|e| writes(e, 0)) {
            let d = self.temp();
            self.move_to(d, r);
            return Ok(d);
        }
        Ok(r)
    }
    pub(super) fn this(&mut self, d: Option<R>) -> R {
        if let Place::Global = self.resolve(names::special_this) {
            let d = d.unwrap_or_else(|| self.temp());
            self.emit(Op::This(d));
            return d;
        }
        self.load(names::special_this, d)
    }
    /// Give a function or a class without a name this one.
    pub(super) fn named(&mut self, e: &Expr, d: R, name: StrId) -> Out {
        let e = bare(e);
        match &e.kind {
            Ex::Function(f) if f.name.is_none() => {
                self.at(e.pos);
                self.closure(f, Some(name), d)
            }
            Ex::Class(c) if c.name.is_none() => {
                self.at(e.pos);
                self.class(c, Some(name), d)
            }
            _ => self.expr(e, d),
        }
    }
    /// Evaluate for a variable, straight into its register if nothing can tell.
    pub(super) fn into_local(&mut self, e: &Expr, to: R, name: StrId, fresh: bool) -> Out {
        if fresh || writes_last(e) {
            return self.named(e, to, name);
        }
        let mark = self.f.next;
        let r = self.temp();
        self.named(e, r, name)?;
        self.move_to(to, r);
        self.f.next = mark;
        Ok(())
    }

    /// Run an expression for what it does.
    pub(super) fn effect(&mut self, e: &Expr) -> Out {
        let mark = self.f.next;
        let e = bare(e);
        match &e.kind {
            Ex::Assign(op, pat, value) => {
                self.assign(*op, pat, value, None, e.pos)?;
            }
            Ex::Update(_, adds, target) => self.update(target, true, *adds, None)?,
            Ex::Comma(list) => {
                for e in list {
                    self.effect(e)?;
                }
            }
            Ex::Logical(op @ (LogOp::And | LogOp::Or), ..) => {
                let list = chain(*op, e);
                let mut jumps = vec![];
                if let Some((last, first)) = list.split_last() {
                    for e in first {
                        jumps.extend(self.branch(e, *op == LogOp::Or)?);
                    }
                    self.effect(last)?;
                }
                self.land(jumps);
            }
            Ex::Cond(test, a, b) => {
                let no = self.branch(test, false)?;
                self.effect(a)?;
                let end = self.emit(Op::Jmp(0));
                self.land(no);
                self.effect(b)?;
                self.land([end]);
            }
            _ => {
                let d = self.temp();
                self.expr(e, d)?;
                self.dropped(e, d);
            }
        }
        self.f.next = mark;
        Ok(())
    }
    /// Tell the host about the value of a statement, if that can be a new promise.
    pub(super) fn dropped(&mut self, e: &Expr, d: R) {
        let calls = matches!(
            bare(e).kind,
            Ex::Call(..) | Ex::Tagged(..) | Ex::Chain(_) | Ex::Logical(..) | Ex::Cond(..)
        );
        if self.drops && calls {
            self.at(e.pos);
            self.emit(Op::Dropped(d));
        }
    }

    /// Jumps that are taken when the value is as true as `when`.
    pub(super) fn branch(&mut self, e: &Expr, when: bool) -> Out<Vec<usize>> {
        let mark = self.f.next;
        let e = bare(e);
        let jumps = match &e.kind {
            Ex::Bool(b) => {
                if *b == when {
                    vec![self.emit(Op::Jmp(0))]
                } else {
                    vec![]
                }
            }
            Ex::Unary(UnOp::Not, inner) => self.branch(inner, !when)?,
            Ex::Logical(op @ (LogOp::And | LogOp::Or), ..) => {
                // `&&` ends early with a false, and `||` with a true.
                let early = *op == LogOp::Or;
                let list = chain(*op, e);
                let mut jumps = vec![];
                let mut skips = vec![];
                if let Some((last, first)) = list.split_last() {
                    for e in first {
                        let out = self.branch(e, early)?;
                        if early == when {
                            &mut jumps
                        } else {
                            &mut skips
                        }
                        .extend(out);
                    }
                    jumps.extend(self.branch(last, when)?);
                }
                self.land(skips);
                jumps
            }
            Ex::Binary(
                op @ (BinOp::Lt
                | BinOp::Le
                | BinOp::Gt
                | BinOp::Ge
                | BinOp::StrictEq
                | BinOp::StrictNe),
                a,
                b,
            ) => {
                let x = self.value_before(a, &[b])?;
                let y = self.value(b)?;
                self.at(e.pos);
                let op = match (op, when) {
                    (BinOp::Lt, true) => Op::JLt(x, y, 0),
                    (BinOp::Lt, false) => Op::JNotLt(x, y, 0),
                    (BinOp::Le, true) => Op::JLe(x, y, 0),
                    (BinOp::Le, false) => Op::JNotLe(x, y, 0),
                    (BinOp::Gt, true) => Op::JGt(x, y, 0),
                    (BinOp::Gt, false) => Op::JNotGt(x, y, 0),
                    (BinOp::Ge, true) => Op::JGe(x, y, 0),
                    (BinOp::Ge, false) => Op::JNotGe(x, y, 0),
                    (BinOp::StrictEq, true) | (BinOp::StrictNe, false) => Op::JStrictEq(x, y, 0),
                    _ => Op::JStrictNe(x, y, 0),
                };
                vec![self.emit(op)]
            }
            _ => {
                let r = self.value(e)?;
                vec![self.emit(if when {
                    Op::JTrue(r, 0)
                } else {
                    Op::JFalse(r, 0)
                })]
            }
        };
        self.f.next = mark;
        Ok(jumps)
    }

    pub(super) fn expr(&mut self, e: &Expr, d: R) -> Out {
        let mark = self.f.next;
        self.at(e.pos);
        if self.heap.stack.is_full() {
            return fail("the program is nested too deeply", e.pos);
        }
        self.expr_inner(e, d)?;
        self.f.next = mark;
        Ok(())
    }
    fn expr_inner(&mut self, e: &Expr, d: R) -> Out {
        let pos = e.pos;
        match &e.kind {
            Ex::Null => {
                self.emit(Op::Null(d));
            }
            Ex::Bool(b) => {
                self.emit(Op::Bool(d, *b));
            }
            Ex::Num(n) => self.number(d, *n),
            Ex::Str(s) => self.string(d, *s),
            Ex::Big(s) => {
                let text = self.heap.str(*s);
                let n = BigInt::parse(text.to_text().as_bytes(), 10).unwrap_or_default();
                let v = self.heap.big(n);
                let k = self.constant(v);
                self.emit(Op::Const(d, k));
            }
            Ex::RegExp(source, flags) => {
                self.constant(Value::Str(*source));
                self.constant(Value::Str(*flags));
                self.f.regexps.push(Literal {
                    source: *source,
                    flags: *flags,
                    program: Default::default(),
                });
                let k = self.f.regexps.len() as u32 - 1;
                self.emit(Op::RegExp(d, k));
            }
            Ex::Template(texts, values) => self.template(texts, values, d)?,
            Ex::Tagged(tag, texts, values) => {
                let f = self.callee(tag)?;
                let at = self.temp();
                for (cooked, raw) in texts {
                    cooked.iter().chain([raw]).for_each(|s| {
                        self.constant(Value::Str(*s));
                    });
                }
                self.f.templates.push(Template {
                    texts: texts.clone(),
                    object: Cell::new(Value::Empty),
                });
                let k = self.f.templates.len() as u32 - 1;
                self.emit(Op::Template(at, k));
                for e in values {
                    let r = self.temp();
                    self.expr(e, r)?;
                }
                self.at(tag.pos);
                self.emit(Op::Call(d, f, values.len() as u16 + 1));
            }
            Ex::Name(name) => {
                if *name == names::undefined && matches!(self.resolve(*name), Place::Global) {
                    self.emit(Op::Undef(d));
                } else {
                    self.load(*name, Some(d));
                }
            }
            Ex::This => {
                self.this(Some(d));
            }
            Ex::NewTarget => {
                if let Place::Global = self.resolve(names::special_target) {
                    self.emit(Op::Undef(d));
                } else {
                    self.load(names::special_target, Some(d));
                }
            }
            Ex::ImportMeta => {
                self.emit(Op::ImportMeta(d));
            }
            Ex::Import(what, options) => {
                let r = self.temps(2);
                self.expr(what, r)?;
                match options {
                    Some(e) => self.expr(e, r + 1)?,
                    None => {
                        self.emit(Op::Undef(r + 1));
                    }
                }
                self.at(pos);
                self.emit(Op::Import(d, r));
            }
            Ex::Array(elems) => self.array(elems, d)?,
            Ex::Object(props) => self.object(props, d)?,
            Ex::Function(f) => self.closure(f, None, d)?,
            Ex::Class(c) => self.class(c, None, d)?,
            Ex::Unary(op, e) => self.unary(*op, e, d, pos)?,
            Ex::Update(first, adds, target) => self.update(target, *first, *adds, Some(d))?,
            Ex::Binary(..) => self.binary(e, d)?,
            Ex::Logical(op, ..) => {
                let list = chain(*op, e);
                let mut jumps = vec![];
                for (i, e) in list.iter().enumerate() {
                    self.expr(e, d)?;
                    if i + 1 < list.len() {
                        jumps.push(self.emit(match op {
                            LogOp::And => Op::JFalse(d, 0),
                            LogOp::Or => Op::JTrue(d, 0),
                            LogOp::Coalesce => Op::JNotNullish(d, 0),
                        }));
                    }
                }
                self.land(jumps);
            }
            Ex::Assign(op, pat, value) => {
                self.assign(*op, pat, value, Some(d), pos)?;
            }
            Ex::Cond(test, a, b) => {
                let no = self.branch(test, false)?;
                self.expr(a, d)?;
                let end = self.emit(Op::Jmp(0));
                self.land(no);
                self.expr(b, d)?;
                self.land([end]);
            }
            Ex::Call(callee, args, optional) => self.call(callee, args, *optional, d, pos)?,
            Ex::New(callee, args) => {
                let f = self.temps(2);
                self.expr(callee, f)?;
                let count = self.arguments(args)?;
                self.at(pos);
                self.emit(match count {
                    Some(count) => Op::New(d, f, count),
                    None => Op::NewAll(d, f),
                });
            }
            Ex::Member(object, name, optional) => {
                let o = self.value(object)?;
                self.optional(o, *optional);
                self.at(pos);
                let ic = self.ic(*name);
                self.emit(Op::GetProp(d, o, ic));
            }
            Ex::Index(object, key, optional) => {
                let o = self.value_before(object, &[key])?;
                self.optional(o, *optional);
                let k = self.value(key)?;
                self.at(pos);
                self.emit(Op::GetElem(d, o, k));
            }
            Ex::Private(object, name, optional) => {
                let o = self.value(object)?;
                self.optional(o, *optional);
                let k = self.load(*name, None);
                self.at(pos);
                self.emit(Op::GetPrivate(d, o, k));
            }
            Ex::PrivateIn(name, object) => {
                let o = self.value(object)?;
                let k = self.load(*name, None);
                self.at(pos);
                self.emit(Op::PrivateIn(d, k, o));
            }
            Ex::SuperMember(_) | Ex::SuperIndex(_) => {
                let (this, f) = self.super_place(e)?;
                self.at(pos);
                self.emit(Op::GetSuper(d, this, f));
            }
            Ex::SuperCall(args) => {
                let f = self.temps(2);
                self.load(names::special_function, Some(f));
                self.emit(Op::SuperParent(f));
                self.load(names::special_target, Some(f + 1));
                let count = self.arguments(args)?;
                self.at(pos);
                let r = self.temp();
                self.emit(Op::SuperCall(r, f, count.unwrap_or(0xFFFF)));
                match self.resolve(names::special_this) {
                    Place::Reg(to, ..) => {
                        self.emit(Op::Unbound(to));
                        self.move_to(to, r);
                    }
                    Place::Env(depth, slot, ..) => {
                        let old = self.temp();
                        self.emit(Op::GetEnv(old, depth, slot));
                        self.emit(Op::Unbound(old));
                        self.emit(Op::SetEnv(r, depth, slot));
                    }
                    _ => {
                        self.emit(Op::BindThis(r));
                    }
                }
                self.load(names::special_function, Some(f));
                self.emit(Op::Fields(f, r));
                self.move_to(d, r);
            }
            Ex::Chain(inner) => {
                self.f.chains.push(vec![]);
                self.expr(inner, d)?;
                let nothing = self.f.chains.pop().unwrap_or_default();
                let end = self.emit(Op::Jmp(0));
                self.land(nothing);
                self.emit(Op::Undef(d));
                self.land([end]);
            }
            Ex::Comma(list) => {
                if let Some((last, first)) = list.split_last() {
                    for e in first {
                        self.effect(e)?;
                    }
                    self.expr(last, d)?;
                }
            }
            Ex::Yield(value, false) => {
                let r = self.temps(2);
                match value {
                    Some(e) => self.expr(e, r)?,
                    None => {
                        self.emit(Op::Undef(r));
                    }
                }
                self.at(pos);
                if self.f.is_async {
                    self.emit(Op::Await(r, r));
                }
                self.emit(Op::Yield(r, r, r + 1));
                self.resume(r);
                self.move_to(d, r);
            }
            Ex::Yield(value, true) => {
                let it = self.temps(6);
                if let Some(e) = value {
                    self.expr(e, it + 3)?;
                }
                self.at(pos);
                self.emit(if self.f.is_async {
                    Op::GetAsyncIter(it, it + 3)
                } else {
                    Op::GetIter(it, it + 3)
                });
                self.emit(Op::Undef(it + 3));
                self.emit(Op::Int(it + 4, 0));
                let top = self.here();
                self.emit(Op::Delegate(it));
                if self.f.is_async {
                    self.emit(Op::Await(it + 3, it + 3));
                }
                self.emit(Op::DelegateResult(it));
                let done = self.emit(Op::JTrue(it + 5, 0));
                self.emit(Op::YieldRaw(it + 3, it + 3, it + 4));
                self.emit(Op::Jmp(top));
                self.land([done]);
                let next = self.emit(Op::JIs(it + 4, 0, 0));
                self.exit(Exit::Return, it + 3);
                self.land([next]);
                self.move_to(d, it + 3);
            }
            Ex::Await(e) => {
                let r = self.value(e)?;
                self.at(pos);
                self.emit(Op::Await(d, r));
            }
            Ex::Paren(e) => self.expr(e, d)?,
        }
        Ok(())
    }
    /// Go on after a `yield` as the one who called the generator wants.
    fn resume(&mut self, r: R) {
        let go = self.emit(Op::Resume(r, r + 1, 0));
        self.exit(Exit::Return, r);
        self.land([go]);
    }
    fn optional(&mut self, r: R, optional: bool) {
        if optional {
            let jump = self.emit(Op::JNullish(r, 0));
            if let Some(chain) = self.f.chains.last_mut() {
                chain.push(jump);
            }
        }
    }
    fn template(&mut self, texts: &[StrId], values: &[Expr], d: R) -> Out {
        let first = self.f.next as R;
        let mut count = 0;
        for (i, text) in texts.iter().enumerate() {
            if self.heap.len(*text) > 0 {
                let r = self.temp();
                self.string(r, *text);
                count += 1;
            }
            if let Some(e) = values.get(i) {
                let r = self.temp();
                self.expr(e, r)?;
                self.at(e.pos);
                self.emit(Op::ToStr(r, r));
                count += 1;
            }
        }
        match count {
            0 => self.string(d, names::empty),
            1 => self.move_to(d, first),
            _ => {
                self.emit(Op::Concat(d, first, count));
            }
        }
        Ok(())
    }
    fn array(&mut self, elems: &[Elem], d: R) -> Out {
        self.emit(Op::NewArray(d, elems.len() as u32));
        for elem in elems {
            let mark = self.f.next;
            match elem {
                Elem::Hole => {
                    self.emit(Op::PushHole(d));
                }
                Elem::One(e) => {
                    let r = self.value(e)?;
                    self.emit(Op::Push(d, r));
                }
                Elem::Spread(e) => {
                    let r = self.value(e)?;
                    self.at(e.pos);
                    self.emit(Op::PushAll(d, r));
                }
            }
            self.f.next = mark;
        }
        Ok(())
    }

    // Keys and functions of objects and classes.

    /// The register of a key. `prefix` is 1 for a getter, and 2 for a setter.
    pub(super) fn key(&mut self, key: &PropKey) -> Out<R> {
        let r = self.temp();
        match key {
            PropKey::Name(name) => self.string(r, *name),
            PropKey::Index(n) => self.number(r, f64::from(*n)),
            PropKey::Computed(e) => {
                self.expr(e, r)?;
                self.at(e.pos);
                self.emit(Op::ToKey(r, r));
            }
            PropKey::Private(name) => {
                self.load(*name, Some(r));
            }
        }
        Ok(r)
    }
    /// The name of a function under this key, if it is known now.
    pub(super) fn key_name(&mut self, key: &PropKey, part: u8) -> Option<StrId> {
        let name = match key {
            PropKey::Name(name) | PropKey::Private(name) => *name,
            PropKey::Index(n) => self.heap.intern(n.to_string().as_str()),
            PropKey::Computed(_) => return None,
        };
        let prefix = match part {
            1 => "get ",
            2 => "set ",
            _ => return Some(name),
        };
        let mut text = crate::string::Builder::new();
        text.text(prefix);
        text.push(&self.heap.str(name));
        Some(self.heap.intern(text.finish()))
    }
    /// A method, a getter, or a setter in a register. The key is known by its register.
    pub(super) fn member(&mut self, home: R, key: &PropKey, k: R, f: &Func, part: u8) -> Out<R> {
        let r = self.temp();
        let name = self.key_name(key, part);
        self.closure(f, Some(name.unwrap_or(names::empty)), r)?;
        self.emit(Op::SetHome(r, home));
        if name.is_none() {
            self.emit(Op::SetFnName(r, k, part.into()));
        }
        Ok(r)
    }
    fn object(&mut self, props: &[Prop], d: R) -> Out {
        self.emit(Op::NewObject(d));
        for prop in props {
            let mark = self.f.next;
            match prop {
                Prop::Value(key, e) => self.field(d, key, Some(e))?,
                Prop::Short(name, pos) => {
                    self.at(*pos);
                    let r = self.load(*name, None);
                    let ic = self.ic(*name);
                    self.emit(Op::DefField(d, r, ic));
                }
                Prop::ShortDefault(_, pos, _) => {
                    return fail("only a pattern has a default here", *pos)
                }
                Prop::Method(key, f) | Prop::Getter(key, f) | Prop::Setter(key, f) => {
                    let part = match prop {
                        Prop::Getter(..) => 1,
                        Prop::Setter(..) => 2,
                        _ => 0,
                    };
                    let k = self.key(key)?;
                    let r = self.member(d, key, k, f, part)?;
                    self.emit(Op::DefMember(d, k, r, part | 4));
                }
                Prop::Spread(e) => {
                    let r = self.value(e)?;
                    self.at(e.pos);
                    self.emit(Op::CopyProps(d, r, 0));
                }
                Prop::Proto(e) => {
                    let r = self.value(e)?;
                    self.emit(Op::SetProtoOf(d, r));
                }
            }
            self.f.next = mark;
        }
        Ok(())
    }
    /// Define a property with a value, in an object literal or as a field of a class.
    pub(super) fn field(&mut self, o: R, key: &PropKey, e: Option<&Expr>) -> Out {
        let k = match key {
            PropKey::Name(_) => None,
            _ => Some(self.key(key)?),
        };
        let name = self.key_name(key, 0);
        let r = match e {
            None => {
                let r = self.temp();
                self.emit(Op::Undef(r));
                r
            }
            Some(e) if is_anonymous(e) => {
                let r = self.temp();
                self.named(e, r, name.unwrap_or(names::empty))?;
                if let (None, Some(k)) = (name, k) {
                    // A class with a static `name` keeps that.
                    self.emit(Op::SetFnName(r, k, 0));
                }
                r
            }
            Some(e) => self.value(e)?,
        };
        match (key, k) {
            (PropKey::Name(name), _) => {
                let ic = self.ic(*name);
                self.emit(Op::DefField(o, r, ic));
            }
            (PropKey::Private(_), Some(k)) => {
                self.emit(Op::DefPrivate(o, k, r, 3));
            }
            (_, Some(k)) => {
                self.emit(Op::DefElem(o, k, r));
            }
            _ => {}
        }
        Ok(())
    }

    // Operators.

    fn unary(&mut self, op: UnOp, e: &Expr, d: R, pos: u32) -> Out {
        let inner = bare(e);
        match op {
            UnOp::Delete => return self.delete(inner, d, pos),
            UnOp::Void => {
                // This says that nobody waits for a promise.
                let drops = std::mem::replace(&mut self.drops, false);
                self.effect(e)?;
                self.drops = drops;
                self.emit(Op::Undef(d));
                return Ok(());
            }
            UnOp::Neg => {
                if let Ex::Num(n) = inner.kind {
                    self.number(d, -n);
                    return Ok(());
                }
            }
            UnOp::TypeOf => {
                if let Ex::Name(name) = inner.kind {
                    match self.resolve(name) {
                        Place::Global => {
                            let ic = self.ic(name);
                            self.emit(Op::TypeofGlobal(d, ic));
                            return Ok(());
                        }
                        Place::Dynamic => {
                            let k = self.name(name);
                            self.emit(Op::TypeofName(d, k));
                            return Ok(());
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        let r = self.value(e)?;
        self.at(pos);
        self.emit(match op {
            UnOp::Neg => Op::Neg(d, r),
            UnOp::Plus => Op::ToNumber(d, r),
            UnOp::Not => Op::Not(d, r),
            UnOp::BitNot => Op::BitNot(d, r),
            _ => Op::TypeOf(d, r),
        });
        Ok(())
    }
    fn delete(&mut self, e: &Expr, d: R, pos: u32) -> Out {
        match &e.kind {
            Ex::Member(object, name, optional) => {
                let o = self.value(object)?;
                self.optional(o, *optional);
                self.at(e.pos);
                let k = self.name(*name);
                self.emit(Op::DelProp(d, o, k));
            }
            Ex::Index(object, key, optional) => {
                let o = self.value_before(object, &[key])?;
                self.optional(o, *optional);
                let k = self.value(key)?;
                self.at(e.pos);
                self.emit(Op::DelElem(d, o, k));
            }
            Ex::SuperMember(_) | Ex::SuperIndex(_) => {
                if let Ex::SuperIndex(key) = &e.kind {
                    self.this(Some(d));
                    self.effect(key)?;
                }
                self.at(pos);
                self.this(Some(d));
                let k = self.constant_text("a property of super cannot be deleted");
                self.emit(Op::ThrowNew(ErrorKind::Reference, k));
            }
            Ex::Name(name) => match self.resolve(*name) {
                Place::Global | Place::Dynamic => {
                    let k = self.name(*name);
                    self.emit(Op::DeleteName(d, k));
                }
                _ => {
                    self.emit(Op::Bool(d, false));
                }
            },
            Ex::Chain(inner) => {
                self.f.chains.push(vec![]);
                self.delete(inner, d, pos)?;
                let nothing = self.f.chains.pop().unwrap_or_default();
                let end = self.emit(Op::Jmp(0));
                self.land(nothing);
                self.emit(Op::Bool(d, true));
                self.land([end]);
            }
            _ => {
                self.effect(e)?;
                self.emit(Op::Bool(d, true));
            }
        }
        Ok(())
    }
    pub(super) fn constant_text(&mut self, text: &str) -> u32 {
        let s = self.heap.string(text);
        self.constant(Value::Str(s))
    }
    fn binary(&mut self, e: &Expr, d: R) -> Out {
        let mark = self.f.next;
        let mut spine = vec![];
        let mut at = e;
        while let Ex::Binary(op, a, b) = &at.kind {
            spine.push((*op, &**b, at.pos));
            at = a;
        }
        let mut left = match spine.last() {
            Some((_, b, _)) => self.value_before(at, &[b])?,
            None => return Ok(()),
        };
        while let Some((op, b, pos)) = spine.pop() {
            let to = if spine.is_empty() { d } else { mark as R };
            let op = match (op, small(b)) {
                (BinOp::Add, Some(n)) => Op::AddInt(to, left, n),
                (BinOp::Sub, Some(n)) => Op::SubInt(to, left, n),
                _ => {
                    let right = self.value(b)?;
                    bin(op, to, left, right)
                }
            };
            self.at(pos);
            self.f.next = mark;
            if !spine.is_empty() {
                self.temp();
                left = to;
            }
            self.emit(op);
        }
        Ok(())
    }

    // Assignments.

    /// Find where an assignment goes, before its value is known.
    pub(super) fn reference(&mut self, pat: &Pat, later: &[&Expr]) -> Out<Dest> {
        match pat {
            Pat::Name(name, pos) => {
                self.at(*pos);
                // Strict code asks for a global variable before the value can make one.
                let asks = match self.resolve(*name) {
                    Place::Dynamic => true,
                    Place::Global => {
                        self.f.strict
                            && self.scopes.list[0].find(*name).is_none()
                            && later.iter().any(|e| runs_code(e))
                    }
                    _ => false,
                };
                if asks {
                    let r = self.temps(1);
                    let k = self.name(*name);
                    self.emit(Op::ResolveName(r, k));
                    return Ok(Dest::Resolved(*name, r));
                }
                Ok(Dest::Name(*name, *pos))
            }
            Pat::Expr(e) => {
                self.at(e.pos);
                match &e.kind {
                    Ex::Member(o, name, _) => {
                        Ok(Dest::Member(self.value_before(o, later)?, *name, e.pos))
                    }
                    Ex::Index(o, key, _) => {
                        let mut all = later.to_vec();
                        all.push(key);
                        let o = self.value_before(o, &all)?;
                        Ok(Dest::Index(o, self.value_before(key, later)?, e.pos))
                    }
                    Ex::Private(o, name, _) => {
                        let o = self.value_before(o, later)?;
                        Ok(Dest::Private(o, self.load(*name, None), e.pos))
                    }
                    Ex::SuperMember(_) | Ex::SuperIndex(_) => {
                        let (this, f) = self.super_place(e)?;
                        Ok(Dest::Super(this, f, e.pos))
                    }
                    _ => {
                        let r = self.temp();
                        self.expr(e, r)?;
                        let k = self.constant_text("a call cannot be assigned to");
                        self.emit(Op::ThrowNew(ErrorKind::Reference, k));
                        Ok(Dest::Name(names::undefined, e.pos))
                    }
                }
            }
            Pat::Array(_, _, pos) | Pat::Object(_, _, pos) => {
                fail("a pattern cannot stand here", *pos)
            }
        }
    }
    /// `this`, and the running method with the key in the register after it.
    fn super_place(&mut self, e: &Expr) -> Out<(R, R)> {
        let this = self.temp();
        self.this(Some(this));
        let f = self.temps(2);
        match &e.kind {
            Ex::SuperMember(name) => self.string(f + 1, *name),
            Ex::SuperIndex(key) => self.expr(key, f + 1)?,
            _ => {}
        }
        self.load(names::special_function, Some(f));
        self.emit(Op::SuperBase(f));
        Ok((this, f))
    }
    fn fetch(&mut self, dest: Dest, d: R) {
        match dest {
            Dest::Name(name, pos) => {
                self.at(pos);
                self.load(name, Some(d));
            }
            Dest::Resolved(name, r) => {
                let k = self.name(name);
                self.emit(Op::GetResolved(d, r, k));
            }
            Dest::Member(o, name, pos) => {
                self.at(pos);
                let ic = self.ic(name);
                self.emit(Op::GetProp(d, o, ic));
            }
            Dest::Index(o, k, pos) => {
                self.at(pos);
                self.emit(Op::GetElem(d, o, k));
            }
            Dest::Private(o, k, pos) => {
                self.at(pos);
                self.emit(Op::GetPrivate(d, o, k));
            }
            Dest::Super(this, f, pos) => {
                self.at(pos);
                self.emit(Op::GetSuper(d, this, f));
            }
        }
    }
    pub(super) fn store(&mut self, dest: Dest, r: R) {
        match dest {
            Dest::Name(name, pos) => {
                self.at(pos);
                self.write(name, r);
            }
            Dest::Resolved(name, at) => {
                let k = self.name(name);
                self.emit(Op::SetResolved(r, at, k));
            }
            Dest::Member(o, name, pos) => {
                self.at(pos);
                let ic = self.ic(name);
                self.emit(Op::SetProp(o, r, ic));
            }
            Dest::Index(o, k, pos) => {
                self.at(pos);
                self.emit(Op::SetElem(o, k, r));
            }
            Dest::Private(o, k, pos) => {
                self.at(pos);
                self.emit(Op::SetPrivate(o, k, r));
            }
            Dest::Super(this, f, pos) => {
                self.at(pos);
                self.emit(Op::SetSuper(r, this, f));
            }
        }
    }
    /// Assign to a variable that is no secret to the compiler.
    pub(super) fn write(&mut self, name: Name, r: R) {
        let place = self.resolve(name);
        self.write_to(place, name, r);
    }
    pub(super) fn write_to(&mut self, place: Place, name: Name, r: R) {
        let k = self.name(name);
        let (kind, checked) = match place {
            Place::Reg(_, kind, checked) | Place::Env(_, _, kind, checked) => (kind, checked),
            _ => (VarKind::Var, false),
        };
        match kind {
            VarKind::Const | VarKind::Import => {
                if checked {
                    let mark = self.f.next;
                    self.load(name, None);
                    self.f.next = mark;
                }
                self.emit(Op::ThrowConst(k));
                return;
            }
            VarKind::Own => {
                if self.f.strict {
                    self.emit(Op::ThrowConst(k));
                }
                return;
            }
            _ => {}
        }
        match place {
            Place::Reg(to, ..) => {
                if checked {
                    self.emit(Op::Live(to, k));
                }
                self.move_to(to, r);
            }
            Place::Env(depth, slot, ..) => {
                self.emit(if checked {
                    Op::SetEnvLive(r, depth, slot)
                } else {
                    Op::SetEnv(r, depth, slot)
                });
            }
            Place::Global => {
                let ic = self.ic(name);
                self.emit(Op::SetGlobal(r, ic));
            }
            Place::Dynamic => {
                let at = self.temp();
                self.emit(Op::ResolveName(at, k));
                self.emit(Op::SetResolved(r, at, k));
                self.f.next -= 1;
            }
        }
    }
    /// The register of a variable that can be written to without a question.
    fn plain_local(&self, pat: &Pat) -> Option<R> {
        let Pat::Name(name, _) = pat else { return None };
        match self.resolve(*name) {
            Place::Reg(r, kind, false)
                if !matches!(kind, VarKind::Const | VarKind::Own | VarKind::Import) =>
            {
                Some(r)
            }
            _ => None,
        }
    }
    fn assign(&mut self, op: AssignOp, pat: &Pat, value: &Expr, d: Option<R>, pos: u32) -> Out {
        let name = match pat {
            Pat::Name(name, _) => *name,
            _ => names::empty,
        };
        let local = self.plain_local(pat);
        match op {
            AssignOp::Plain => {
                if let Pat::Array(..) | Pat::Object(..) = pat {
                    let r = self.temp();
                    self.expr(value, r)?;
                    self.at(pos);
                    self.pattern(pat, r, false)?;
                    if let Some(d) = d {
                        self.move_to(d, r);
                    }
                    return Ok(());
                }
                if let Some(r) = local {
                    self.into_local(value, r, name, false)?;
                    if let Some(d) = d {
                        self.move_to(d, r);
                    }
                    return Ok(());
                }
                let dest = self.reference(pat, &[value])?;
                let r = if name != names::empty && is_anonymous(value) {
                    let r = self.temp();
                    self.named(value, r, name)?;
                    r
                } else {
                    self.value(value)?
                };
                self.store(dest, r);
                if let Some(d) = d {
                    self.move_to(d, r);
                }
            }
            AssignOp::Bin(op) => {
                if let Some(x) = local {
                    let left = if writes(value, 0) {
                        let r = self.temp();
                        self.move_to(r, x);
                        r
                    } else {
                        x
                    };
                    let op = match (op, small(value)) {
                        (BinOp::Add, Some(n)) => Op::AddInt(x, left, n),
                        (BinOp::Sub, Some(n)) => Op::SubInt(x, left, n),
                        _ => {
                            let r = self.value(value)?;
                            bin(op, x, left, r)
                        }
                    };
                    self.at(pos);
                    self.emit(op);
                    if let Some(d) = d {
                        self.move_to(d, x);
                    }
                    return Ok(());
                }
                let dest = self.reference_twice(pat, value)?;
                let r = self.temp();
                self.fetch(dest, r);
                let v = self.value(value)?;
                self.at(pos);
                self.emit(bin(op, r, r, v));
                self.store(dest, r);
                if let Some(d) = d {
                    self.move_to(d, r);
                }
            }
            AssignOp::Log(op) => {
                let dest = self.reference_twice(pat, value)?;
                let r = self.temp();
                self.fetch(dest, r);
                let skip = self.emit(match op {
                    LogOp::And => Op::JFalse(r, 0),
                    LogOp::Or => Op::JTrue(r, 0),
                    LogOp::Coalesce => Op::JNotNullish(r, 0),
                });
                self.named(value, r, name)?;
                self.store(dest, r);
                self.land([skip]);
                if let Some(d) = d {
                    self.move_to(d, r);
                }
            }
        }
        Ok(())
    }
    /// A place that is read and then written. Its key becomes a property key once.
    fn reference_twice(&mut self, pat: &Pat, value: &Expr) -> Out<Dest> {
        let dest = self.reference(pat, &[value])?;
        self.settle_key(dest)
    }
    fn settle_key(&mut self, dest: Dest) -> Out<Dest> {
        match dest {
            Dest::Index(o, k, pos) => {
                let to = self.temp();
                self.at(pos);
                self.emit(Op::CheckObject(o));
                self.emit(Op::ToKey(to, k));
                Ok(Dest::Index(o, to, pos))
            }
            Dest::Super(_, f, _) => {
                self.emit(Op::ToKey(f + 1, f + 1));
                Ok(dest)
            }
            _ => Ok(dest),
        }
    }
    fn update(&mut self, target: &Expr, first: bool, adds: bool, d: Option<R>) -> Out {
        let target = bare(target);
        let step = |d, s| if adds { Op::Inc(d, s) } else { Op::Dec(d, s) };
        let owned;
        let pat = match &target.kind {
            Ex::Name(name) => {
                owned = Pat::Name(*name, target.pos);
                Some(&owned)
            }
            _ => None,
        };
        if let Some(x) = pat.and_then(|p| self.plain_local(p)) {
            self.at(target.pos);
            match d {
                Some(d) if !first => {
                    // The old value is a number, even if the variable had none.
                    if d == x {
                        self.emit(Op::ToNumeric(d, x));
                        return Ok(());
                    }
                    self.emit(Op::ToNumeric(d, x));
                    self.emit(step(x, d));
                }
                _ => {
                    self.emit(step(x, x));
                    if let Some(d) = d {
                        self.move_to(d, x);
                    }
                }
            }
            return Ok(());
        }
        let dest = match pat {
            Some(pat) => self.reference(pat, &[])?,
            None => self.member_reference(target)?,
        };
        let dest = self.settle_key(dest)?;
        let old = self.temp();
        self.fetch(dest, old);
        let new = if first {
            self.emit(step(old, old));
            old
        } else {
            self.emit(Op::ToNumeric(old, old));
            let new = self.temp();
            self.emit(step(new, old));
            new
        };
        self.store(dest, new);
        if let Some(d) = d {
            self.move_to(d, old);
        }
        Ok(())
    }
    /// The same as `reference`, for an expression that is no pattern.
    fn member_reference(&mut self, e: &Expr) -> Out<Dest> {
        self.at(e.pos);
        match &e.kind {
            Ex::Member(o, name, _) => Ok(Dest::Member(self.value(o)?, *name, e.pos)),
            Ex::Index(o, key, _) => {
                let o = self.value_before(o, &[key])?;
                Ok(Dest::Index(o, self.value(key)?, e.pos))
            }
            Ex::Private(o, name, _) => {
                let o = self.value(o)?;
                Ok(Dest::Private(o, self.load(*name, None), e.pos))
            }
            Ex::SuperMember(_) | Ex::SuperIndex(_) => {
                let (this, f) = self.super_place(e)?;
                Ok(Dest::Super(this, f, e.pos))
            }
            _ => {
                let r = self.temp();
                self.expr(e, r)?;
                let k = self.constant_text("a call cannot be assigned to");
                self.emit(Op::ThrowNew(ErrorKind::Reference, k));
                Ok(Dest::Name(names::undefined, e.pos))
            }
        }
    }

    // Calls.

    /// The function and its `this`, in two registers at the top.
    fn callee(&mut self, e: &Expr) -> Out<R> {
        let f = self.temps(2);
        let mark = self.f.next;
        self.callee_to(bare(e), f)?;
        self.f.next = mark;
        Ok(f)
    }
    fn callee_to(&mut self, e: &Expr, f: R) -> Out {
        self.at(e.pos);
        match &e.kind {
            Ex::Member(object, name, optional) => {
                self.expr(object, f + 1)?;
                self.optional(f + 1, *optional);
                self.at(e.pos);
                let ic = self.ic(*name);
                self.emit(Op::GetProp(f, f + 1, ic));
            }
            Ex::Index(object, key, optional) => {
                self.expr(object, f + 1)?;
                self.optional(f + 1, *optional);
                let k = self.value(key)?;
                self.at(e.pos);
                self.emit(Op::GetElem(f, f + 1, k));
            }
            Ex::Private(object, name, optional) => {
                self.expr(object, f + 1)?;
                self.optional(f + 1, *optional);
                let k = self.load(*name, None);
                self.at(e.pos);
                self.emit(Op::GetPrivate(f, f + 1, k));
            }
            Ex::SuperMember(_) | Ex::SuperIndex(_) => {
                let (this, at) = self.super_place(e)?;
                self.at(e.pos);
                self.emit(Op::GetSuper(f, this, at));
                self.move_to(f + 1, this);
            }
            Ex::Name(name) if matches!(self.resolve(*name), Place::Dynamic) => {
                let k = self.name(*name);
                self.emit(Op::CallName(f, k));
            }
            Ex::Chain(inner) => {
                self.f.chains.push(vec![]);
                self.callee_to(inner, f)?;
                let nothing = self.f.chains.pop().unwrap_or_default();
                let end = self.emit(Op::Jmp(0));
                self.land(nothing);
                self.emit(Op::Undef(f));
                self.emit(Op::Undef(f + 1));
                self.land([end]);
            }
            _ => {
                self.expr(e, f)?;
                self.emit(Op::Undef(f + 1));
            }
        }
        Ok(())
    }
    /// Put the arguments in the registers from the next on, and say how many there are, or
    /// put them in one array.
    fn arguments(&mut self, args: &[Elem]) -> Out<Option<u16>> {
        if args.iter().all(|a| matches!(a, Elem::One(_))) && args.len() < 5000 {
            for arg in args {
                if let Elem::One(e) = arg {
                    let r = self.temp();
                    self.expr(e, r)?;
                }
            }
            return Ok(Some(args.len() as u16));
        }
        let r = self.temp();
        self.array(args, r)?;
        Ok(None)
    }
    fn call(&mut self, callee: &Expr, args: &[Elem], optional: bool, d: R, pos: u32) -> Out {
        let f = self.callee(callee)?;
        self.optional(f, optional);
        let count = self.arguments(args)?;
        self.at(pos);
        if matches!(bare(callee).kind, Ex::Name(names::eval)) && !optional {
            let info = self.eval_info();
            self.f.evals.push(info);
            let k = self.f.evals.len() as u32 - 1;
            self.emit(Op::CallEval(d, f, count.unwrap_or(0xFFFF), k));
            return Ok(());
        }
        self.emit(match count {
            Some(count) => Op::Call(d, f, count),
            None => Op::CallAll(d, f),
        });
        Ok(())
    }
    /// `return e`, where a call at the end takes the place of the running one.
    pub(super) fn tail(&mut self, e: &Expr) -> Out {
        let mark = self.f.next;
        let e = bare(e);
        match &e.kind {
            Ex::Cond(test, a, b) => {
                let no = self.branch(test, false)?;
                self.tail(a)?;
                self.land(no);
                self.tail(b)?;
            }
            Ex::Comma(list) => {
                if let Some((last, first)) = list.split_last() {
                    for e in first {
                        self.effect(e)?;
                    }
                    self.tail(last)?;
                }
            }
            Ex::Logical(op, ..) => {
                let list = chain(*op, e);
                let r = self.temp();
                let mut jumps = vec![];
                if let Some((last, first)) = list.split_last() {
                    for e in first {
                        self.expr(e, r)?;
                        jumps.push(self.emit(match op {
                            LogOp::And => Op::JFalse(r, 0),
                            LogOp::Or => Op::JTrue(r, 0),
                            LogOp::Coalesce => Op::JNotNullish(r, 0),
                        }));
                    }
                    self.tail(last)?;
                }
                self.land(jumps);
                self.give(r);
            }
            Ex::Call(callee, args, false) => {
                let f = self.callee(callee)?;
                let count = self.arguments(args)?;
                self.at(e.pos);
                if let Ex::Name(names::eval) = bare(callee).kind {
                    // The real one does not end the function that it runs in.
                    let is_eval = self.temp();
                    self.emit(Op::IsEval(is_eval, f));
                    let other = self.emit(Op::JFalse(is_eval, 0));
                    let info = self.eval_info();
                    self.f.evals.push(info);
                    let k = self.f.evals.len() as u32 - 1;
                    self.emit(Op::CallEval(f, f, count.unwrap_or(0xFFFF), k));
                    self.give(f);
                    self.land([other]);
                }
                match count {
                    Some(count) => self.emit(Op::TailCall(f, count)),
                    None => self.emit(Op::CallAll(f, f)),
                };
                self.give(f);
            }
            Ex::Tagged(..) => {
                let r = self.temp();
                self.expr(e, r)?;
                // The call is the last instruction, and its result goes to this register.
                if let Some(Op::Call(_, f, count)) = self.f.ops.last().copied() {
                    if let Some(op) = self.f.ops.last_mut() {
                        *op = Op::TailCall(f, count);
                    }
                    self.give(f);
                } else {
                    self.give(r);
                }
            }
            _ => {
                let r = self.value(e)?;
                self.give(r);
            }
        }
        self.f.next = mark;
        Ok(())
    }
    fn eval_info(&self) -> EvalInfo {
        let mut info = self.outer.clone();
        info.strict = self.f.strict || self.scopes.list[self.f.scope as usize].strict;
        let mut at = Some(self.f.scope);
        while let Some(i) = at {
            let scope = &self.scopes.list[i as usize];
            if scope.kind == ScopeKind::Class {
                info.privates.extend(scope.vars.iter().map(|v| v.name));
            }
            at = scope.parent;
        }
        info
    }
}

fn bin(op: BinOp, d: R, a: R, b: R) -> Op {
    match op {
        BinOp::Add => Op::Add(d, a, b),
        BinOp::Sub => Op::Sub(d, a, b),
        BinOp::Mul => Op::Mul(d, a, b),
        BinOp::Div => Op::Div(d, a, b),
        BinOp::Mod => Op::Mod(d, a, b),
        BinOp::Exp => Op::Exp(d, a, b),
        BinOp::And => Op::And(d, a, b),
        BinOp::Or => Op::Or(d, a, b),
        BinOp::Xor => Op::Xor(d, a, b),
        BinOp::Shl => Op::Shl(d, a, b),
        BinOp::Shr => Op::Shr(d, a, b),
        BinOp::UShr => Op::UShr(d, a, b),
        BinOp::Lt => Op::Lt(d, a, b),
        BinOp::Le => Op::Le(d, a, b),
        BinOp::Gt => Op::Gt(d, a, b),
        BinOp::Ge => Op::Ge(d, a, b),
        BinOp::Eq => Op::Eq(d, a, b),
        BinOp::Ne => Op::Ne(d, a, b),
        BinOp::StrictEq => Op::StrictEq(d, a, b),
        BinOp::StrictNe => Op::StrictNe(d, a, b),
        BinOp::In => Op::In(d, a, b),
        BinOp::InstanceOf => Op::InstanceOf(d, a, b),
    }
}
