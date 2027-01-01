//! Running a program. Each expression hands its outputs one after another to what comes next,
//! which can end it. One that is known to have one output is calculated directly.
use crate::formats;
use crate::input::Inputs;
use crate::object::Object;
use crate::operate::{self, binary, compare, fail, index, negate, told, Result, Stop};
use crate::print::Style;
use crate::regex::Patterns;
use crate::syntax::{Change, Operator};
use crate::tree::{Function, Kind, Node, Shape, Shapes, Tree};
use crate::value::{Array, Text, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// What is bound around an expression, the last one first.
#[derive(Clone, Default)]
pub struct Env(Option<Rc<Link>>);
struct Link {
    slot: Slot,
    up: Env,
}
enum Slot {
    Value(Value),
    /// An argument, with what is bound around it.
    Closure(Tree, Env),
    Label(u64),
}
impl Env {
    fn push(&self, slot: Slot) -> Self {
        Self(Some(Rc::new(Link { slot, up: self.clone() })))
    }
    #[inline]
    fn up(&self, count: usize) -> &Self {
        let mut env = self;
        for _ in 0..count {
            match &env.0 {
                Some(link) => env = &link.up,
                None => break,
            }
        }
        env
    }
    #[inline]
    fn slot(&self, up: usize) -> Option<&Slot> {
        self.up(up).0.as_ref().map(|link| &link.slot)
    }
    #[inline]
    fn value(&self, up: usize) -> &Value {
        match self.slot(up) {
            Some(Slot::Value(value)) => value,
            _ => &Value::Null,
        }
    }
}

/// Where a value comes from. Only what looks for paths wants to know.
pub trait Way: Clone {
    const KNOWN: bool;
    /// The value is a new one.
    fn computed(self, value: &Value) -> Self;
    /// The value is what a variable has, or a string that is its own text.
    fn copied(self, value: &Value) -> Self;
    fn step(self, key: &Value, to: &Value) -> Self;
    /// Whether what has a name or a number in a value has a path.
    fn enter(&self, of: &Value, key: &Value) -> Result<()>;
    /// Whether the members of a value have paths.
    fn iterate(&self, of: &Value) -> Result<()>;
}
impl Way for () {
    const KNOWN: bool = false;
    #[inline]
    fn computed(self, _: &Value) -> Self {}
    #[inline]
    fn copied(self, _: &Value) -> Self {}
    #[inline]
    fn step(self, _: &Value, _: &Value) -> Self {}
    #[inline]
    fn enter(&self, _: &Value, _: &Value) -> Result<()> {
        Ok(())
    }
    #[inline]
    fn iterate(&self, _: &Value) -> Result<()> {
        Ok(())
    }
}
/// The path to the last value that had one, and whether that is still the value.
#[derive(Clone)]
pub struct Trail {
    last: Option<Rc<Step>>,
    at: Value,
    lost: bool,
}
struct Step {
    key: Value,
    before: Option<Rc<Step>>,
}
impl Trail {
    pub fn new(root: &Value) -> Self {
        Self { last: None, at: root.clone(), lost: false }
    }
    pub fn path(&self, value: &Value) -> Result<Vec<Value>> {
        if self.lost {
            let value = operate::shown(value, 29);
            return fail(format!("Invalid path expression with result {value}"));
        }
        let mut path = Vec::new();
        let mut last = &self.last;
        while let Some(step) = last {
            path.push(step.key.clone());
            last = &step.before;
        }
        path.reverse();
        Ok(path)
    }
}
impl Way for Trail {
    const KNOWN: bool = true;
    fn computed(mut self, value: &Value) -> Self {
        self.lost = !value.is(&self.at);
        self
    }
    fn copied(self, value: &Value) -> Self {
        let same = value.text().is_some() && self.at == *value;
        let mut way = self.computed(value);
        way.lost &= !same;
        way
    }
    fn step(mut self, key: &Value, to: &Value) -> Self {
        self.last = Some(Rc::new(Step { key: key.clone(), before: self.last.take() }));
        self.at = to.clone();
        self
    }
    fn enter(&self, of: &Value, key: &Value) -> Result<()> {
        if self.lost {
            let (key, of) = (operate::shown(key, 14), operate::shown(of, 29));
            return fail(format!(
                "Invalid path expression near attempt to access element {key} of {of}"
            ));
        }
        Ok(())
    }
    fn iterate(&self, of: &Value) -> Result<()> {
        if self.lost {
            let of = operate::shown(of, 29);
            return fail(format!("Invalid path expression near attempt to iterate through {of}"));
        }
        Ok(())
    }
}

pub type Out<'o, W> = &'o mut dyn FnMut(Value, W) -> Result<()>;

pub struct Machine {
    pub inputs: RefCell<Inputs>,
    pub patterns: Patterns,
    pub environment: std::cell::OnceCell<Value>,
    /// Where the modules are looked for, and the directory of the program.
    pub search: Value,
    pub origin: Value,
    /// How what debug says is written.
    pub notes: Style,
    labels: Cell<u64>,
    /// The end of the stack.
    limit: usize,
}

/// Where the stack is.
#[inline]
fn here() -> usize {
    let local = 0u8;
    std::hint::black_box(std::ptr::from_ref(&local)).addr()
}

/// A simple path, whose steps are known before anything changes.
enum Leg {
    Key(Value),
    All,
}

impl Machine {
    /// STACK is how much of it there is from here on.
    pub fn new(inputs: Inputs, search: Value, origin: Value, notes: Style, stack: usize) -> Self {
        Self {
            inputs: RefCell::new(inputs),
            patterns: Patterns::default(),
            environment: std::cell::OnceCell::new(),
            search,
            origin,
            notes,
            labels: Cell::new(0),
            limit: here().saturating_sub(stack),
        }
    }

    fn close(&self, tree: Tree, env: &Env) -> Slot {
        if let Kind::Parameter(up) = tree.kind {
            if let Some(Slot::Closure(tree, env)) = env.slot(up) {
                return Slot::Closure(tree, env.clone());
            }
        }
        Slot::Closure(tree, env.clone())
    }
    /// What is bound in a function that is called.
    #[inline]
    fn enter(
        &self,
        function: &'static Function,
        up: usize,
        with: &[Tree],
        env: &Env,
        value: &Value,
    ) -> Result<Env> {
        self.check()?;
        let mut inner = env.up(up).clone();
        let own = |bits: &Cell<u64>| bits.get().checked_shr(function.first as u32).unwrap_or(0);
        let (bound, values) = (own(&function.bound), own(&function.values));
        // A value is calculated for each combination of those before it. So it can only be
        // calculated here if they all are.
        let mut here = true;
        for (at, tree) in with.iter().enumerate() {
            let is = |bits: u64| at < 64 && bits >> at & 1 == 1;
            here &= !is(bound) || is(values) && tree.need == Some(0);
            // A value holds nothing of what is bound around the call.
            let slot = match here && is(bound) {
                true => Slot::Value(self.plain(tree, env, value)?),
                false => self.close(tree, env),
            };
            inner = inner.push(slot);
        }
        Ok(inner)
    }
    /// Whether there is enough of the stack left to go on.
    #[inline]
    pub fn check(&self) -> Result<()> {
        if here() < self.limit {
            return fail("the program calls functions too deeply");
        }
        Ok(())
    }

    /// The value of an expression that is a part of another value.
    #[inline]
    #[allow(clippy::self_only_used_in_recursion)]
    fn look<'x>(&self, tree: Tree, env: &'x Env, value: &'x Value) -> Option<&'x Value> {
        match &tree.kind {
            Kind::Identity => Some(value),
            Kind::Literal(value) => Some(value),
            Kind::Variable(up) => Some(env.value(*up)),
            Kind::Index(of, Node { kind: Kind::Literal(key), .. }) => {
                match (self.look(of, env, value)?, key.text_bytes()) {
                    (Value::Object(object), Some(name)) => {
                        Some(object.get(name).unwrap_or(&Value::Null))
                    }
                    (Value::Null, Some(_)) => Some(&Value::Null),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    /// The only output of an expression for a value that is still needed.
    #[inline]
    pub fn plain(&self, tree: Tree, env: &Env, value: &Value) -> Result<Value> {
        match self.look(tree, env, value) {
            Some(value) => Ok(value.clone()),
            None => Ok(self.one(tree, env, value.clone(), ())?.0),
        }
    }
    #[inline]
    fn is_true(&self, tree: Tree, env: &Env, value: &Value) -> Result<bool> {
        match self.look(tree, env, value) {
            Some(value) => Ok(value.is_true()),
            None => match &tree.kind {
                Kind::Binary(operator, a, b) if !is_arithmetic(*operator) => {
                    self.compare(*operator, a, b, env, value)
                }
                Kind::And(a, b) => {
                    Ok(self.is_true(a, env, value)? && self.is_true(b, env, value)?)
                }
                Kind::Or(a, b) => Ok(self.is_true(a, env, value)? || self.is_true(b, env, value)?),
                _ => Ok(self.one(tree, env, value.clone(), ())?.0.is_true()),
            },
        }
    }
    fn compare(&self, by: Operator, a: Tree, b: Tree, env: &Env, value: &Value) -> Result<bool> {
        match (self.look(a, env, value), self.look(b, env, value)) {
            (Some(a), Some(b)) => Ok(compare(by, a, b)),
            (None, Some(b)) => Ok(compare(by, &self.plain(a, env, value)?, b)),
            (a_value, _) => {
                let right = self.plain(b, env, value)?;
                match a_value {
                    Some(left) => Ok(compare(by, left, &right)),
                    None => Ok(compare(by, &self.plain(a, env, value)?, &right)),
                }
            }
        }
    }

    /// The output of an expression that has only one.
    pub fn one<W: Way>(
        &self,
        tree: Tree,
        env: &Env,
        mut value: Value,
        mut way: W,
    ) -> Result<(Value, W)> {
        let mut tree = tree;
        let mut env = env;
        let mut held;
        let result = loop {
            match &tree.kind {
                Kind::Identity => return Ok((value, way)),
                Kind::Literal(value) => break value.clone(),
                Kind::Variable(up) => {
                    let value = env.value(*up).clone();
                    let way = way.copied(&value);
                    return Ok((value, way));
                }
                Kind::Index(of, key) => {
                    if !W::KNOWN {
                        if let Some(value) = self.look(tree, env, &value) {
                            return Ok((value.clone(), way));
                        }
                    }
                    let key = self.plain(key, env, &value)?;
                    let (of, before) = self.one(of, env, value, way)?;
                    before.enter(&of, &key)?;
                    let result = index(&of, &key)?;
                    let way = before.step(&key, &result);
                    return Ok((result, way));
                }
                Kind::Slice(of, from, to) => {
                    let bound = |tree: &Option<Tree>| match tree {
                        Some(tree) => self.plain(tree, env, &value),
                        None => Ok(Value::Null),
                    };
                    let (from, to) = (bound(from)?, bound(to)?);
                    let (of, way) = self.one(of, env, value, way)?;
                    return slice(&of, from, to, way);
                }
                Kind::Pipe(a, b) => {
                    (value, way) = self.one(a, env, value, way)?;
                    tree = b;
                }
                Kind::If(condition, then, other) => {
                    let is = self.is_true(condition, env, &value)?;
                    tree = if is { then } else { other };
                }
                Kind::Call(function, up, arguments) => {
                    let inner = self.enter(function, *up, arguments, env, &value)?;
                    held = inner;
                    env = &held;
                    let Some(body) = function.body.get() else { break Value::Null };
                    tree = body;
                }
                Kind::Parameter(up) => {
                    let (body, inner) = match env.slot(*up) {
                        Some(Slot::Closure(body, inner)) => (*body, inner),
                        _ => break env.value(*up).clone(),
                    };
                    tree = body;
                    let inner = inner.clone();
                    held = inner;
                    env = &held;
                }
                Kind::As(source, Shapes::One(Shape::Variable), body) => {
                    let bound = self.plain(source, env, &value)?;
                    held = env.push(Slot::Value(bound));
                    env = &held;
                    tree = body;
                }
                Kind::Array(items) => break self.collect(items, env, value)?,
                Kind::Object(members) => break self.object(members, env, value)?,
                Kind::Binary(operator, a, b) => {
                    if !is_arithmetic(*operator) {
                        break self.compare(*operator, a, b, env, &value)?.into();
                    }
                    let right = self.plain(b, env, &value)?;
                    let left = self.one(a, env, value, ())?.0;
                    break binary(*operator, left, right)?;
                }
                Kind::And(..) | Kind::Or(..) => break self.is_true(tree, env, &value)?.into(),
                Kind::Alternative(a, b) => {
                    let (first, its) = self.one(a, env, value.clone(), way.clone())?;
                    if first.is_true() {
                        return Ok((first, its));
                    }
                    tree = b;
                }
                Kind::Negate(of) => break negate(&self.one(of, env, value, ())?.0)?,
                Kind::Try(body, handler) => {
                    match self.one(body, env, value.clone(), way.clone()) {
                        Err(Stop::Error(error)) if !W::KNOWN || !escapes(body, &error) => {
                            let Some(handler) = handler else { break Value::Null };
                            way = way.computed(&error);
                            value = error;
                            tree = handler;
                        }
                        result => return result,
                    }
                }
                Kind::Update(change, path, by) => {
                    break self.update(*change, path, by, env, value)?;
                }
                Kind::Reduce(source, shapes, first, update) => {
                    let first = self.one(first, env, value.clone(), way)?;
                    return self.reduce(source, shapes, first, update, env, value);
                }
                Kind::Text(format, pieces) => {
                    let mut text = String::new();
                    let add = |text: &mut String, tree| {
                        formats::add(text, format.as_deref(), self.plain(tree, env, &value)?)
                    };
                    // The last one is calculated first.
                    let mut later = Vec::new();
                    let trees = pieces.iter().filter_map(|piece| piece.as_ref().err());
                    for tree in trees.skip(1).collect::<Vec<_>>().into_iter().rev() {
                        let mut text = String::new();
                        add(&mut text, tree)?;
                        later.push(text);
                    }
                    let mut first = true;
                    for piece in pieces {
                        match piece {
                            Ok(plain) => text.push_str(plain),
                            Err(tree) if std::mem::take(&mut first) => {
                                // What stands before it is there already.
                                add(&mut text, tree)?;
                            }
                            Err(_) => text.push_str(&later.pop().unwrap_or_default()),
                        }
                    }
                    break text.into();
                }
                Kind::Format(name) => {
                    let mut text = String::new();
                    formats::add(&mut text, Some(name), value)?;
                    break text.into();
                }
                Kind::Native(native, arguments) => {
                    let mut values: [Value; 4] = Default::default();
                    for (at, tree) in arguments.iter().enumerate().rev() {
                        values[at] = self.plain(tree, env, &value)?;
                    }
                    let own = matches!(value.text(), Some(_));
                    let result = native(self, value, &mut values)?;
                    way = if own { way.copied(&result) } else { way.computed(&result) };
                    return Ok((result, way));
                }
                _ => {
                    // Whatever has one output only sometimes.
                    let mut last = None;
                    let mut keep = |value, way| {
                        last = Some((value, way));
                        Ok(())
                    };
                    match &tree.kind {
                        Kind::Special(special, arguments) => {
                            self.special(*special, arguments, env, value, way, &mut keep)?;
                        }
                        _ => self.rest(tree, env, value, way, &mut keep)?,
                    }
                    return match last {
                        Some(last) => Ok(last),
                        None => fail("an expression gave no output"),
                    };
                }
            }
        };
        way = way.computed(&result);
        Ok((result, way))
    }

    /// All outputs of an expression.
    pub fn collect(&self, tree: Tree, env: &Env, value: Value) -> Result<Value> {
        let mut items = Vec::new();
        self.run(tree, env, value, (), &mut |value, ()| {
            items.push(value);
            Ok(())
        })?;
        Ok(items.into())
    }

    fn object(&self, members: &[(Tree, Tree)], env: &Env, value: Value) -> Result<Value> {
        let mut object = Object::with_capacity(members.len());
        for (key, tree) in members {
            let name = name_of(self.plain(key, env, &value)?)?;
            object.insert(name, self.plain(tree, env, &value)?);
        }
        Ok(object.into())
    }

    /// Give all outputs of an expression to OUT, one after another.
    pub fn run<W: Way>(
        &self,
        tree: Tree,
        env: &Env,
        mut value: Value,
        mut way: W,
        out: Out<'_, W>,
    ) -> Result<()> {
        let mut tree = tree;
        let mut env = env;
        let mut held;
        loop {
            if tree.need == Some(0) {
                let (value, way) = self.one(tree, env, value, way)?;
                return out(value, way);
            }
            match &tree.kind {
                Kind::Pipe(a, b) if a.need == Some(0) => {
                    (value, way) = self.one(a, env, value, way)?;
                    tree = b;
                }
                Kind::Pipe(a, b) => {
                    return self.run(a, env, value, way, &mut |value, way| {
                        self.run(b, env, value, way, out)
                    });
                }
                Kind::Comma(a, b) => {
                    self.run(a, env, value.clone(), way.clone(), out)?;
                    tree = b;
                }
                Kind::If(condition, then, other) if condition.need == Some(0) => {
                    let is = self.is_true(condition, env, &value)?;
                    tree = if is { then } else { other };
                }
                Kind::If(condition, then, other) => {
                    return self.run(condition, env, value.clone(), (), &mut |is, ()| {
                        let tree = if is.is_true() { then } else { other };
                        self.run(tree, env, value.clone(), way.clone(), out)
                    });
                }
                Kind::Call(function, up, arguments) => {
                    let inner = self.enter(function, *up, arguments, env, &value)?;
                    held = inner;
                    env = &held;
                    let Some(body) = function.body.get() else { return Ok(()) };
                    tree = body;
                }
                Kind::Parameter(up) => {
                    let (body, inner) = match env.slot(*up) {
                        Some(Slot::Closure(body, inner)) => (*body, inner),
                        _ => {
                            let result = env.value(*up).clone();
                            let way = way.computed(&result);
                            return out(result, way);
                        }
                    };
                    tree = body;
                    let inner = inner.clone();
                    held = inner;
                    env = &held;
                }
                Kind::As(source, Shapes::One(Shape::Variable), body) if source.need == Some(0) => {
                    let bound = self.plain(source, env, &value)?;
                    held = env.push(Slot::Value(bound));
                    env = &held;
                    tree = body;
                }
                Kind::Iterate(of) if matches!(of.kind, Kind::Identity) => {
                    return iterate(value, way, out);
                }
                Kind::Alternative(a, b) => {
                    let mut any = false;
                    self.run(a, env, value.clone(), way.clone(), &mut |value, way| {
                        if !value.is_true() {
                            return Ok(());
                        }
                        any = true;
                        out(value, way)
                    })?;
                    if any {
                        return Ok(());
                    }
                    tree = b;
                }
                Kind::Try(body, handler) => {
                    let mut below = false;
                    let result = self.run(body, env, value, way.clone(), &mut |value, way| {
                        let result = out(value, way);
                        below = result.is_err();
                        result
                    });
                    match (result, handler) {
                        (Err(Stop::Error(error)), Some(handler)) if !below => {
                            way = way.computed(&error);
                            value = error;
                            tree = handler;
                        }
                        (Err(Stop::Error(error)), None)
                            if !below && !(W::KNOWN && escapes(body, &error)) =>
                        {
                            return Ok(());
                        }
                        (result, _) => return result,
                    }
                }
                Kind::Special(special, arguments) => {
                    return self.special(*special, arguments, env, value, way, out);
                }
                _ => return self.rest(tree, env, value, way, out),
            }
        }
    }

    /// The expressions that never go on in the place of another one.
    #[inline(never)]
    fn rest<W: Way>(
        &self,
        tree: Tree,
        env: &Env,
        value: Value,
        way: W,
        out: Out<'_, W>,
    ) -> Result<()> {
        match &tree.kind {
            Kind::Iterate(of) => {
                self.run(of, env, value, way, &mut |value, way| iterate(value, way, out))
            }
            Kind::Index(of, key) => {
                self.run(key, env, value.clone(), (), &mut |key, ()| {
                    self.run(of, env, value.clone(), way.clone(), &mut |of, way| {
                        way.enter(&of, &key)?;
                        let result = index(&of, &key)?;
                        let way = way.step(&key, &result);
                        out(result, way)
                    })
                })
            }
            Kind::Slice(of, from, to) => {
                let null = crate::builtins::null();
                self.run(from.unwrap_or(null), env, value.clone(), (), &mut |from, ()| {
                    self.run(to.unwrap_or(null), env, value.clone(), (), &mut |to, ()| {
                        self.run(of, env, value.clone(), way.clone(), &mut |of, way| {
                            let (result, way) = slice(&of, from.clone(), to.clone(), way)?;
                            out(result, way)
                        })
                    })
                })
            }
            Kind::Descend => descend(value, way, out),
            Kind::Object(members) => {
                self.objects(members, env, &value, Object::default(), &mut |object| {
                    let object = object.into();
                    let way = way.clone().computed(&object);
                    out(object, way)
                })
            }
            Kind::Text(format, pieces) => {
                let mut done = vec![String::new(); pieces.len()];
                self.texts(pieces, format.as_deref(), env, &value, &mut done, &mut |text| {
                    let text = text.into();
                    let way = way.clone().computed(&text);
                    out(text, way)
                })
            }
            Kind::Negate(of) => self.run(of, env, value, (), &mut |value, ()| {
                let value = negate(&value)?;
                let way = way.clone().computed(&value);
                out(value, way)
            }),
            Kind::And(a, b) | Kind::Or(a, b) => {
                let ends = matches!(tree.kind, Kind::Or(..));
                self.run(a, env, value.clone(), (), &mut |left, ()| {
                    if left.is_true() == ends {
                        return out(ends.into(), way.clone().computed(&ends.into()));
                    }
                    self.run(b, env, value.clone(), (), &mut |right, ()| {
                        let is = right.is_true().into();
                        let way = way.clone().computed(&is);
                        out(is, way)
                    })
                })
            }
            Kind::Binary(operator, a, b) => {
                self.run(b, env, value.clone(), (), &mut |right, ()| {
                    self.run(a, env, value.clone(), (), &mut |left, ()| {
                        let result = binary(*operator, left, right.clone())?;
                        let way = way.clone().computed(&result);
                        out(result, way)
                    })
                })
            }
            Kind::Update(change, path, by) => {
                self.run(by, env, value.clone(), (), &mut |by, ()| {
                    let result = self.change(*change, path, by, env, value.clone())?;
                    let way = way.clone().computed(&result);
                    out(result, way)
                })
            }
            Kind::Reduce(source, shapes, first, update) => {
                self.run(first, env, value.clone(), way, &mut |first, way| {
                    let first = (first, way);
                    let (result, way) =
                        self.reduce(source, shapes, first, update, env, value.clone())?;
                    out(result, way)
                })
            }
            Kind::Foreach(source, shapes, first, update, extract) => {
                self.run(first, env, value.clone(), way, &mut |first, way| {
                    let mut state = (first, way);
                    self.run(source, env, value.clone(), (), &mut |item, ()| {
                        self.bind(shapes, &item, env, &mut |env| {
                            let way = state.1.clone();
                            let old = std::mem::replace(&mut state, (Value::Null, way.clone()));
                            self.run(update, env, old.0, way, &mut |value, way| {
                                state = (value.clone(), way.clone());
                                match extract {
                                    Some(extract) => self.run(extract, env, value, way, out),
                                    None => out(value, way),
                                }
                            })
                        })
                    })
                })
            }
            Kind::As(source, shapes, body) => {
                self.run(source, env, value.clone(), (), &mut |item, ()| {
                    self.bind(shapes, &item, env, &mut |env| {
                        self.run(body, env, value.clone(), way.clone(), out)
                    })
                })
            }
            Kind::Label(body) => {
                let label = self.labels.get();
                self.labels.set(label + 1);
                let env = env.push(Slot::Label(label));
                match self.run(body, &env, value, way, out) {
                    Err(Stop::Break(this)) if this == label => Ok(()),
                    result => result,
                }
            }
            Kind::Break(up) => match env.slot(*up) {
                Some(Slot::Label(label)) => Err(Stop::Break(*label)),
                _ => Ok(()),
            },
            Kind::Native(native, arguments) => {
                let mut values: [Value; 4] = Default::default();
                self.arguments(arguments, env, &value, &mut values, &mut |values| {
                    let mut own = values.clone();
                    let result = native(self, value.clone(), &mut own)?;
                    let way = way.clone().computed(&result);
                    out(result, way)
                })
            }
            _ => {
                let (value, way) = self.one(tree, env, value, way)?;
                out(value, way)
            }
        }
    }

    /// A number for a label that no other one has.
    pub fn label(&self) -> u64 {
        let label = self.labels.get();
        self.labels.set(label + 1);
        label
    }

    /// Each combination of the values of arguments. The last one changes last.
    pub fn arguments(
        &self,
        trees: &[Tree],
        env: &Env,
        value: &Value,
        values: &mut [Value; 4],
        done: &mut dyn FnMut(&mut [Value; 4]) -> Result<()>,
    ) -> Result<()> {
        let Some((last, before)) = trees.split_last() else { return done(values) };
        self.run(last, env, value.clone(), (), &mut |argument, ()| {
            values[before.len()] = argument;
            self.arguments(before, env, value, values, done)
        })
    }

    fn objects(
        &self,
        members: &[(Tree, Tree)],
        env: &Env,
        value: &Value,
        object: Object,
        done: &mut dyn FnMut(Object) -> Result<()>,
    ) -> Result<()> {
        let Some(((key, tree), rest)) = members.split_first() else { return done(object) };
        self.run(key, env, value.clone(), (), &mut |name, ()| {
            let name = name_of(name)?;
            // The value of a name alone is the one that this output of it has.
            if let Kind::Index(Node { kind: Kind::Identity, .. }, same) = &tree.kind {
                if std::ptr::eq(*same, *key) {
                    let mut object = object.clone();
                    object.insert(name.clone(), index(value, &name.into())?);
                    return self.objects(rest, env, value, object, done);
                }
            }
            self.run(tree, env, value.clone(), (), &mut |member, ()| {
                let mut object = object.clone();
                object.insert(name.clone(), member);
                self.objects(rest, env, value, object, done)
            })
        })
    }

    fn texts(
        &self,
        pieces: &[std::result::Result<String, Tree>],
        format: Option<&str>,
        env: &Env,
        value: &Value,
        texts: &mut Vec<String>,
        done: &mut dyn FnMut(String) -> Result<()>,
    ) -> Result<()> {
        let Some((last, before)) = pieces.split_last() else { return done(texts.concat()) };
        match last {
            Ok(text) => {
                texts[before.len()].clone_from(text);
                self.texts(before, format, env, value, texts, done)
            }
            Err(tree) => self.run(tree, env, value.clone(), (), &mut |piece, ()| {
                let mut text = String::new();
                formats::add(&mut text, format, piece)?;
                texts[before.len()] = text;
                self.texts(before, format, env, value, texts, done)
            }),
        }
    }

    fn reduce<W: Way>(
        &self,
        source: Tree,
        shapes: &Shapes,
        first: (Value, W),
        update: Tree,
        env: &Env,
        value: Value,
    ) -> Result<(Value, W)> {
        let mut state = first;
        self.run(source, env, value, (), &mut |item, ()| {
            self.bind(shapes, &item, env, &mut |env| {
                let old = std::mem::take(&mut state.0);
                let way = state.1.clone();
                if update.need == Some(0) {
                    state = self.one(update, env, old, way)?;
                    return Ok(());
                }
                state.1 = way.clone().computed(&Value::Null);
                self.run(update, env, old, way, &mut |value, way| {
                    state = (value, way);
                    Ok(())
                })
            })
        })?;
        Ok(state)
    }

    /// Bind the variables of patterns to the parts of a value, in all ways that there are.
    fn bind(
        &self,
        shapes: &Shapes,
        value: &Value,
        env: &Env,
        done: &mut dyn FnMut(&Env) -> Result<()>,
    ) -> Result<()> {
        let (shapes, count) = match shapes {
            Shapes::One(Shape::Variable) => return done(&env.push(Slot::Value(value.clone()))),
            Shapes::One(shape) => return self.shape(shape, value, env.clone(), done),
            Shapes::Many(shapes, count) => (shapes, *count),
        };
        for (at, (shape, places)) in shapes.iter().enumerate() {
            let result = self.shape(shape, value, env.clone(), &mut |bound| {
                let mut inner = env.clone();
                for place in &places[..count] {
                    let value = place.map_or(Value::Null, |up| bound.value(up).clone());
                    inner = inner.push(Slot::Value(value));
                }
                done(&inner)
            });
            match result {
                Err(Stop::Error(_)) if at + 1 < shapes.len() => {}
                result => return result,
            }
        }
        Ok(())
    }
    fn shape(
        &self,
        shape: &Shape,
        value: &Value,
        env: Env,
        done: &mut dyn FnMut(&Env) -> Result<()>,
    ) -> Result<()> {
        match shape {
            Shape::Variable => done(&env.push(Slot::Value(value.clone()))),
            Shape::Array(items) => self.shape_items(items, 0, value, env, done),
            Shape::Object(members) => self.shape_members(members, value, env, done),
        }
    }
    fn shape_items(
        &self,
        items: &[Shape],
        at: usize,
        value: &Value,
        env: Env,
        done: &mut dyn FnMut(&Env) -> Result<()>,
    ) -> Result<()> {
        let Some((first, rest)) = items.split_first() else { return done(&env) };
        let item = index(value, &at.into())?;
        self.shape(first, &item, env, &mut |env| {
            self.shape_items(rest, at + 1, value, env.clone(), done)
        })
    }
    fn shape_members(
        &self,
        members: &[(Tree, bool, Option<Shape>)],
        value: &Value,
        env: Env,
        done: &mut dyn FnMut(&Env) -> Result<()>,
    ) -> Result<()> {
        let Some(((key, variable, shape), rest)) = members.split_first() else {
            return done(&env);
        };
        self.run(key, &env, value.clone(), (), &mut |key, ()| {
            if key.text().is_none() {
                return fail(format!("Cannot index {} with {}", value.kind().name(), key.kind().name()));
            }
            let member = index(value, &key)?;
            let env = match variable {
                true => env.push(Slot::Value(member.clone())),
                false => env.clone(),
            };
            match shape {
                Some(shape) => self.shape(shape, &member, env, &mut |env| {
                    self.shape_members(rest, value, env.clone(), done)
                }),
                None => self.shape_members(rest, value, env, done),
            }
        })
    }

    fn update(&self, change: Change, path: Tree, by: Tree, env: &Env, value: Value) -> Result<Value> {
        if change != Change::Through {
            let by = self.plain(by, env, &value)?;
            return self.change(change, path, by, env, value);
        }
        self.modify(path, env, value, &mut |old| {
            if by.need == Some(0) {
                return Ok(Some(self.one(by, env, old, ())?.0));
            }
            self.first(by, env, old)
        })
    }
    /// The first output of an expression, if there is one.
    pub fn first(&self, tree: Tree, env: &Env, value: Value) -> Result<Option<Value>> {
        let label = self.label();
        let mut first = None;
        let result = self.run(tree, env, value, (), &mut |value, ()| {
            first = Some(value);
            Err(Stop::Break(label))
        });
        match result {
            Err(Stop::Break(this)) if this == label => Ok(first),
            Err(stop) => Err(stop),
            Ok(()) => Ok(first),
        }
    }
    fn change(&self, change: Change, path: Tree, by: Value, env: &Env, value: Value) -> Result<Value> {
        self.modify(path, env, value, &mut |old| match change {
            Change::Calculate(operator) => binary(operator, old, by.clone()).map(Some),
            Change::Default if old.is_true() => Ok(Some(old)),
            _ => Ok(Some(by.clone())),
        })
    }

    /// Change the value at each path that an expression has in ROOT.
    pub fn modify(
        &self,
        path: Tree,
        env: &Env,
        mut root: Value,
        change: &mut dyn FnMut(Value) -> Result<Option<Value>>,
    ) -> Result<Value> {
        let mut legs = Vec::new();
        if self.legs(path, env, &root, &mut legs)? {
            walk(&mut root, &legs, change)?;
            return Ok(root);
        }
        drop(legs);
        let mut paths = Vec::new();
        self.run(path, env, root.clone(), Trail::new(&root), &mut |value, way| {
            paths.push(way.path(&value)?);
            Ok(())
        })?;
        let mut gone = Vec::new();
        for path in paths {
            if !operate::update(&mut root, &path, change)? {
                gone.push(path.into());
            }
        }
        if gone.is_empty() {
            return Ok(root);
        }
        operate::delete(root, &gone.into())
    }
    /// The steps of a path that needs no look at what is on it.
    fn legs(&self, path: Tree, env: &Env, root: &Value, legs: &mut Vec<Leg>) -> Result<bool> {
        match &path.kind {
            Kind::Identity => Ok(true),
            Kind::Index(of, key) if key.need == Some(0) => {
                if !self.legs(of, env, root, legs)? {
                    return Ok(false);
                }
                let key = self.plain(key, env, root)?;
                legs.push(Leg::Key(key));
                Ok(true)
            }
            Kind::Iterate(of) => {
                let simple = self.legs(of, env, root, legs)?;
                legs.push(Leg::All);
                Ok(simple)
            }
            _ => Ok(false),
        }
    }
}

/// The question mark after a name or brackets says nothing about a value that has no path.
fn escapes(body: Tree, error: &Value) -> bool {
    matches!(body.kind, Kind::Index(..) | Kind::Slice(..) | Kind::Iterate(_))
        && error.text().is_some_and(|text| text.starts_with("Invalid path expression near"))
}

fn is_arithmetic(operator: Operator) -> bool {
    use Operator::{Add, Divide, Multiply, Remainder, Subtract};
    matches!(operator, Add | Subtract | Multiply | Divide | Remainder)
}

fn name_of(value: Value) -> Result<Text> {
    match value.into_text() {
        Ok(name) => Ok(name),
        Err(value) => fail(format!("Cannot use {} as object key", told(&value))),
    }
}

fn slice<W: Way>(of: &Value, from: Value, to: Value, way: W) -> Result<(Value, W)> {
    if W::KNOWN {
        let key = operate::slice_key(from, to);
        way.enter(of, &key)?;
        let result = index(of, &key)?;
        let way = way.step(&key, &result);
        return Ok((result, way));
    }
    Ok((operate::slice(of, &from, &to)?, way))
}

/// Give all members of a value to OUT.
#[inline]
fn iterate<W: Way>(value: Value, way: W, out: Out<'_, W>) -> Result<()> {
    if W::KNOWN {
        way.iterate(&value)?;
        return iterate_known(&value, &way, out);
    }
    match value {
        Value::Array(array) => match array.take() {
            Ok(items) => {
                for item in items {
                    out(item, way.clone())?;
                }
            }
            Err(array) => {
                for item in array.as_slice() {
                    out(item.clone(), way.clone())?;
                }
            }
        },
        Value::Object(object) => match Rc::try_unwrap(object) {
            Ok(object) => {
                for (_, value) in object.into_entries() {
                    out(value, way.clone())?;
                }
            }
            Err(object) => {
                for (_, value) in object.iter() {
                    out(value.clone(), way.clone())?;
                }
            }
        },
        other => return no_members(&other),
    }
    Ok(())
}
pub fn no_members<T>(value: &Value) -> Result<T> {
    fail(format!("Cannot iterate over {}", told(value)))
}
fn iterate_known<W: Way>(value: &Value, way: &W, out: Out<'_, W>) -> Result<()> {
    match value {
        Value::Array(array) => {
            for (at, item) in array.as_slice().iter().enumerate() {
                out(item.clone(), way.clone().step(&at.into(), item))?;
            }
            Ok(())
        }
        Value::Object(object) => {
            for (name, item) in object.iter() {
                out(item.clone(), way.clone().step(&name.clone().into(), item))?;
            }
            Ok(())
        }
        other => no_members(other),
    }
}

/// A value and all values in it.
pub fn descend<W: Way>(value: Value, way: W, out: Out<'_, W>) -> Result<()> {
    out(value.clone(), way.clone())?;
    if !matches!(value, Value::Array(_) | Value::Object(_)) {
        return Ok(());
    }
    iterate(value, way, &mut |value, way| descend(value, way, out))
}

/// Change the values at the end of some steps. Without a step, tell whether there still is a
/// value, and otherwise, whether there was a place for one.
fn walk(
    value: &mut Value,
    legs: &[Leg],
    change: &mut dyn FnMut(Value) -> Result<Option<Value>>,
) -> Result<bool> {
    let Some((leg, rest)) = legs.split_first() else {
        return operate::update(value, &[], change);
    };
    let key = match leg {
        Leg::All => return walk_all(value, rest, change),
        Leg::Key(key) => key,
    };
    if matches!(key, Value::Object(_)) {
        let mut inner = |mut old: Value| Ok(walk(&mut old, rest, change)?.then_some(old));
        if operate::update(value, std::slice::from_ref(key), &mut inner)? {
            return Ok(true);
        }
        if matches!(value, Value::Null) {
            return Ok(false);
        }
        if rest.is_empty() {
            let path = vec![vec![key.clone()].into()].into();
            *value = operate::delete(std::mem::take(value), &path)?;
        }
        return Ok(true);
    }
    let Some(child) = operate::present(value, key) else {
        return operate::fill(value, key, &mut |new| walk(new, rest, change));
    };
    if !walk(child, rest, change)? && rest.is_empty() {
        *value = operate::delete(std::mem::take(value), &vec![vec![key.clone()].into()].into())?;
    }
    Ok(true)
}
fn walk_all(
    value: &mut Value,
    legs: &[Leg],
    change: &mut dyn FnMut(Value) -> Result<Option<Value>>,
) -> Result<bool> {
    let mut gone = Vec::new();
    match value {
        Value::Array(array) => {
            for (at, item) in array.unshared().iter_mut().enumerate() {
                if !walk(item, legs, change)? && legs.is_empty() {
                    gone.push(vec![at.into()].into());
                }
            }
        }
        Value::Object(object) => {
            for (name, item) in Rc::make_mut(object).iter_mut() {
                if !walk(item, legs, change)? && legs.is_empty() {
                    gone.push(vec![name.clone().into()].into());
                }
            }
        }
        other => return no_members(other),
    }
    if !gone.is_empty() {
        *value = operate::delete(std::mem::take(value), &gone.into())?;
    }
    Ok(true)
}

impl Array {
    /// The elements, if nobody else has them.
    fn take(self) -> std::result::Result<Vec<Value>, Self> {
        if self.is_alone() {
            return Ok(self.into_vec());
        }
        Err(self)
    }
}
