//! The tables that hold every string, object, shape, and environment, and the collector.
use crate::{
    bigint::BigInt,
    code::{Code, Seen},
    interp::LEXICAL,
    kinds::*,
    outside::{Name, Reach},
    stack::Stack,
    string::{JsStr, MAX_LENGTH},
    value::*,
};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
    hash::{BuildHasherDefault, Hasher},
    rc::{Rc, Weak},
};

/// A quick hash for keys that a script cannot aim: numbers of the heap, and short names.
#[derive(Default, Clone, Copy)]
pub struct Quick(u64);
const MIX: u64 = 0x9E37_79B9_7F4A_7C15;
impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.write_u64(u64::from_le_bytes(chunk.try_into().unwrap_or_default()));
        }
        let mut rest = bytes.len() as u64;
        for b in chunks.remainder() {
            rest = rest << 8 | u64::from(*b);
        }
        self.write_u64(rest);
    }
    fn write_u8(&mut self, n: u8) {
        self.write_u64(n.into())
    }
    fn write_u16(&mut self, n: u16) {
        self.write_u64(n.into())
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n.into())
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(MIX);
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64)
    }
    fn write_isize(&mut self, n: isize) {
        self.write_u64(n as u64)
    }
}
pub type Map<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;

/// Attributes of a property.
pub const W: u8 = 1;
pub const E: u8 = 2;
pub const C: u8 = 4;
/// The place holds a pair of functions, and not a value.
pub const ACCESSOR: u8 = 8;
pub const WC: u8 = W | C;
pub const WEC: u8 = W | E | C;

/// Flags of an object.
pub const FROZEN_SHUT: u8 = 1;
/// Another object has it as its prototype.
pub const IS_PROTO: u8 = 2;
/// A function whose `length`, `name`, and `prototype` nobody asked for yet.
pub const LAZY: u8 = 4;
/// Elements are in the sparse table.
pub const SPARSE: u8 = 8;
/// `new` works on it.
pub const CONSTRUCTOR: u8 = 16;
/// `document.all` of the test suite, which says that it is undefined.
pub const LIKE_UNDEFINED: u8 = 32;
/// Every dense element is constant, and cannot be deleted.
pub const ELEMS_FROZEN: u8 = 64;
/// No dense element can be deleted.
pub const ELEMS_SEALED: u8 = 128;

pub struct Object {
    pub shape: ShapeId,
    pub realm: u16,
    pub flags: u8,
    pub mark: bool,
    pub slots: Vec<Value>,
    pub elems: Vec<Value>,
    pub kind: Kind,
}

#[derive(Clone, Copy)]
enum StrKey {
    Unknown,
    Name(StrId),
    Index(u32),
}
enum Body {
    Free,
    Flat(JsStr),
    Rope(StrId, StrId),
}
pub struct StrCell {
    body: Body,
    len: u32,
    key: StrKey,
    interned: bool,
    mark: bool,
}

pub struct Symbol {
    pub description: Option<StrId>,
    /// The name of a private part of a class.
    pub private: bool,
    /// Made by `Symbol.for`.
    pub registered: bool,
    free: bool,
    mark: bool,
}

pub struct Env {
    pub parent: EnvId,
    pub vars: Vec<Value>,
    /// For `with`, and for the variables that a direct eval adds.
    pub object: ObjId,
    /// The names of the variables, when some are found by name.
    pub names: Option<Rc<Names>>,
    free: bool,
    mark: bool,
}
pub struct Names {
    pub vars: Vec<(StrId, NameKind)>,
    /// `var` in an eval lands here.
    pub function: bool,
    /// The scope of parameters with expressions, none of which an eval can declare again.
    pub closed: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NameKind {
    Var,
    Let,
    Const,
    /// The name of a function inside itself: writing to it does nothing, or throws if strict.
    Own,
    Import,
}

pub struct Shape {
    pub proto: ObjId,
    parent: ShapeId,
    key: Key,
    attrs: u8,
    pub count: u32,
    /// It belongs to one object and changes in place.
    pub dict: bool,
    next: Vec<(Key, u8, ShapeId)>,
    table: Option<Box<PropTable>>,
    free: bool,
    mark: bool,
}
#[derive(Default, Clone)]
pub struct PropTable {
    map: Map<Key, u32>,
    /// By place. None is a property that was deleted.
    rows: Vec<Option<(Key, u8)>>,
}
/// How many properties an object has before its shape is its own.
const MOST_SHARED: u32 = 64;

pub type Sparse = BTreeMap<u32, (Value, u8)>;

pub struct Heap {
    pub objs: Vec<Object>,
    free_objs: Vec<u32>,
    strs: Vec<StrCell>,
    free_strs: Vec<u32>,
    pub envs: Vec<Env>,
    free_envs: Vec<u32>,
    pub syms: Vec<Symbol>,
    free_syms: Vec<u32>,
    bigs: Vec<Option<Rc<BigInt>>>,
    big_marks: Vec<bool>,
    free_bigs: Vec<u32>,
    pub shapes: Vec<Shape>,
    free_shapes: Vec<u32>,
    roots: Map<ObjId, ShapeId>,
    names: Map<JsStr, StrId>,
    pub sparse: Map<ObjId, Sparse>,
    /// What library functions hold in local variables.
    pub temps: Vec<Value>,
    /// Bytes since the last collection, and after it.
    debt: usize,
    live: usize,
    threshold: usize,
    pub limit: usize,
    /// A collection should happen at the next safe point.
    pub due: bool,
    /// Collect at every safe point, to find a value that no root holds.
    pub stress: bool,
    /// The stack of the host, which the compiler asks for as well.
    pub stack: Stack,
    /// It changes whenever an object that is a prototype changes, so that a place in the
    /// program that found something in a prototype looks again.
    pub epoch: u32,
    pinned: usize,
    marked_code: u32,
    /// All code there is, to make it forget shapes that are gone.
    codes: Vec<Weak<Code>>,
    /// Shapes that the realms begin new objects with.
    pub kept_shapes: Vec<ShapeId>,
    /// The objects of the host, those that are gone, and the one that knows which live.
    pub outside: Map<Name, ObjId>,
    pub dropped: Vec<Name>,
    pub reach: Option<Rc<Reach>>,
}

/// The least garbage that is worth a collection.
const LEAST: usize = 16 << 20;

pub struct Marker {
    stack: Vec<Value>,
    weak: Vec<ObjId>,
    /// Values of weak maps whose keys nothing has reached yet, by key.
    waiting: Map<u64, Vec<Value>>,
    size: usize,
    round: u32,
}
/// An object or a symbol as a key of `Marker::waiting`.
fn waiting_key(v: Value) -> u64 {
    match v {
        Value::Obj(o) => o.at() as u64,
        Value::Sym(s) => 1 << 32 | s.at() as u64,
        _ => u64::MAX,
    }
}
impl Marker {
    #[inline]
    pub fn value(&mut self, v: Value) {
        match v {
            Value::Env(e) | Value::Ref(e, _) if e == EnvId::NONE => {}
            Value::Obj(_)
            | Value::Str(_)
            | Value::Env(_)
            | Value::Sym(_)
            | Value::Big(_)
            | Value::Ref(..) => self.stack.push(v),
            _ => {}
        }
    }
    /// What waited for this key lives too.
    fn reached(&mut self, v: Value) {
        if !self.waiting.is_empty() {
            if let Some(values) = self.waiting.remove(&waiting_key(v)) {
                self.values(&values);
            }
        }
    }
    pub fn values(&mut self, vs: &[Value]) {
        vs.iter().for_each(|v| self.value(*v))
    }
    pub fn names<'a>(&mut self, names: impl IntoIterator<Item = &'a StrId>) {
        let names = names.into_iter().map(|n| Value::Str(*n));
        self.stack.extend(names);
    }
    pub fn object(&mut self, o: ObjId) {
        if o != ObjId::NONE {
            self.stack.push(Value::Obj(o))
        }
    }
    pub fn env(&mut self, e: EnvId) {
        if e != EnvId::NONE {
            self.stack.push(Value::Env(e))
        }
    }
    pub fn key(&mut self, k: Key) {
        match k {
            Key::Str(s) => self.stack.push(Value::Str(s)),
            Key::Sym(s) => self.stack.push(Value::Sym(s)),
            Key::Idx(_) => {}
        }
    }
    /// Count bytes that are not in the tables of the heap.
    pub fn grow(&mut self, bytes: usize) {
        self.size += bytes;
    }
    pub fn code(&mut self, code: &Rc<Code>) {
        if code.mark.replace(self.round) == self.round {
            return;
        }
        self.size += code.bytes();
        self.values(&code.consts);
        for ic in code.ics.iter() {
            self.key(ic.key);
        }
        for template in code.templates.iter() {
            self.value(template.object.get());
        }
        // The texts of templates and regular expressions are among the constants.
        for names in code.envs.iter().filter_map(|e| e.names.as_ref()) {
            self.names(names.vars.iter().map(|n| &n.0));
        }
        for eval in &code.evals {
            self.names(&eval.privates);
        }
        self.names(code.names.iter().chain([&code.name]));
        code.funcs.iter().for_each(|f| self.code(f));
    }
}

impl Heap {
    /// A heap with nothing in it, not even the names.
    pub fn nothing() -> Self {
        Heap {
            objs: vec![],
            free_objs: vec![],
            strs: vec![],
            free_strs: vec![],
            envs: vec![],
            free_envs: vec![],
            syms: vec![],
            free_syms: vec![],
            bigs: vec![],
            big_marks: vec![],
            free_bigs: vec![],
            shapes: vec![],
            free_shapes: vec![],
            roots: Map::default(),
            names: Map::default(),
            sparse: Map::default(),
            temps: vec![],
            debt: 0,
            live: 0,
            threshold: LEAST,
            limit: usize::MAX,
            due: false,
            stress: false,
            stack: Stack::new(usize::MAX),
            epoch: 1,
            pinned: 0,
            marked_code: 0,
            codes: vec![],
            kept_shapes: vec![],
            outside: Map::default(),
            dropped: vec![],
            reach: None,
        }
    }
    pub fn new(names: &[&str]) -> Self {
        let mut heap = Self::nothing();
        // The first 256 strings are those of one unit, and the names follow.
        for b in 0..=255u8 {
            let id = heap.flat_string(JsStr::from_latin1(&[b]));
            heap.pin(id);
        }
        for name in names {
            let id = heap.flat_string((*name).into());
            heap.pin(id);
        }
        heap.pinned = heap.strs.len();
        heap
    }
    fn pin(&mut self, id: StrId) {
        let Body::Flat(s) = &self.strs[id.at()].body else {
            return;
        };
        let s = s.clone();
        match s.index() {
            Some(n) => self.strs[id.at()].key = StrKey::Index(n),
            None => {
                self.strs[id.at()].interned = true;
                self.names.insert(s, id);
            }
        }
    }

    /// Count bytes that a value takes besides its row in a table.
    #[inline]
    pub fn charge(&mut self, bytes: usize) {
        self.debt += bytes;
        if self.debt > self.threshold {
            self.due = true;
        }
    }
    /// The bytes that a script may still take.
    pub fn left(&self) -> usize {
        self.limit.saturating_sub(self.bytes())
    }
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        self.plan();
    }
    /// Say when to collect again: when the heap has doubled, or soon after it is past its
    /// limit, so that the script hears of that in time.
    fn plan(&mut self) {
        let near = self.limit.saturating_sub(self.live);
        let near = near.max(self.live / 16).max(1 << 20);
        self.threshold = if self.stress {
            0
        } else {
            self.live.max(LEAST).min(near)
        };
    }
    /// Whether this many bytes more fit.
    pub fn fits(&mut self, bytes: usize) -> bool {
        let fits = self.live.saturating_add(self.debt).saturating_add(bytes) <= self.limit;
        self.due |= !fits;
        fits
    }
    pub fn full(&self) -> bool {
        self.live > self.limit
    }
    /// Whether a loop that the collector cannot interrupt took so much that it has to end,
    /// even if some of it is garbage.
    pub fn far_over(&self) -> bool {
        self.live.saturating_add(self.debt) > self.limit.saturating_mul(2)
    }

    // Strings.

    fn flat_string(&mut self, s: JsStr) -> StrId {
        let len = s.len();
        self.charge(48 + s.bytes());
        self.string_cell(Body::Flat(s), len)
    }
    fn string_cell(&mut self, body: Body, len: usize) -> StrId {
        let cell = StrCell {
            body,
            len: len as u32,
            key: StrKey::Unknown,
            interned: false,
            mark: false,
        };
        let id = match self.free_strs.pop() {
            Some(at) => {
                self.strs[at as usize] = cell;
                StrId(at)
            }
            None => {
                self.strs.push(cell);
                StrId(self.strs.len() as u32 - 1)
            }
        };
        self.temps.push(Value::Str(id));
        id
    }
    pub fn string(&mut self, s: impl Into<JsStr>) -> StrId {
        let s = s.into();
        match &s {
            JsStr::L(b) if b.len() == 1 => StrId(b[0].into()),
            JsStr::L(b) if b.is_empty() => EMPTY,
            _ => self.flat_string(s),
        }
    }
    pub fn unit(&mut self, u: u16) -> StrId {
        if u < 256 {
            StrId(u.into())
        } else {
            self.flat_string(JsStr::from_units(&[u]))
        }
    }
    #[inline]
    pub fn len(&self, id: StrId) -> usize {
        self.strs[id.at()].len as usize
    }
    /// The text of a string. A rope becomes flat.
    #[inline]
    pub fn str(&mut self, id: StrId) -> JsStr {
        if let Body::Flat(s) = &self.strs[id.at()].body {
            return s.clone();
        }
        self.flatten(id)
    }
    /// A string that is flat, as each name is.
    pub fn flat(&self, id: StrId) -> Option<&JsStr> {
        match &self.strs[id.at()].body {
            Body::Flat(s) => Some(s),
            _ => None,
        }
    }
    /// The text of a name, which is always flat.
    pub fn peek(&self, id: StrId) -> String {
        match &self.strs[id.at()].body {
            Body::Flat(s) => s.to_text(),
            _ => String::new(),
        }
    }
    /// The unit at a place of a string that is flat.
    #[inline]
    pub fn unit_at(&mut self, id: StrId, i: usize) -> Option<u16> {
        match &self.strs[id.at()].body {
            Body::Flat(s) => s.get(i),
            _ => self.flatten(id).get(i),
        }
    }
    #[cold]
    fn flatten(&mut self, id: StrId) -> JsStr {
        let len = self.len(id);
        let mut wide = false;
        let mut parts = vec![];
        let mut stack = vec![id];
        while let Some(at) = stack.pop() {
            match &self.strs[at.at()].body {
                Body::Flat(s) => {
                    wide |= matches!(s, JsStr::W(_));
                    parts.push(s.clone());
                }
                Body::Rope(a, b) => {
                    stack.push(*b);
                    stack.push(*a);
                }
                Body::Free => {}
            }
        }
        let s = if wide {
            let mut units = Vec::with_capacity(len);
            for part in &parts {
                match part {
                    JsStr::L(p) => units.extend(p.iter().map(|b| u16::from(*b))),
                    JsStr::W(p) => units.extend_from_slice(p),
                }
            }
            JsStr::W(units.into())
        } else {
            let mut bytes = Vec::with_capacity(len);
            for part in &parts {
                if let JsStr::L(p) = part {
                    bytes.extend_from_slice(p)
                }
            }
            JsStr::L(bytes.into())
        };
        self.charge(s.bytes());
        self.strs[id.at()].body = Body::Flat(s.clone());
        s
    }
    /// Both strings in one, or None when it is too long.
    pub fn concat(&mut self, a: StrId, b: StrId) -> Option<StrId> {
        let (m, n) = (self.len(a), self.len(b));
        if n == 0 {
            return Some(a);
        }
        if m == 0 {
            return Some(b);
        }
        if m + n > MAX_LENGTH {
            return None;
        }
        if m + n < 32 {
            let (a, b) = (self.str(a), self.str(b));
            let both = match (&a, &b) {
                (JsStr::L(a), JsStr::L(b)) => {
                    let mut row = [0; 32];
                    row[..m].copy_from_slice(a);
                    row[m..m + n].copy_from_slice(b);
                    JsStr::from_latin1(&row[..m + n])
                }
                _ => {
                    let mut units = a.to_units();
                    units.extend(b.units());
                    JsStr::W(units.into())
                }
            };
            return Some(self.flat_string(both));
        }
        self.charge(48);
        Some(self.string_cell(Body::Rope(a, b), m + n))
    }
    pub fn same_string(&mut self, a: StrId, b: StrId) -> bool {
        if a == b {
            return true;
        }
        let (x, y) = (&self.strs[a.at()], &self.strs[b.at()]);
        if x.len != y.len || x.interned && y.interned {
            return false;
        }
        if let (Body::Flat(x), Body::Flat(y)) = (&x.body, &y.body) {
            return x == y;
        }
        self.str(a) == self.str(b)
    }
    /// The order of two strings, by their units.
    pub fn compare_strings(&mut self, a: StrId, b: StrId) -> Ordering {
        if let (Some(x), Some(y)) = (self.flat(a), self.flat(b)) {
            return x.cmp(y);
        }
        self.str(a).cmp(&self.str(b))
    }
    /// The one string for a name.
    pub fn intern(&mut self, s: impl Into<JsStr>) -> StrId {
        let s = s.into();
        if let Some(id) = self.names.get(&s) {
            let id = *id;
            self.temps.push(Value::Str(id));
            return id;
        }
        let id = self.flat_string(s.clone());
        // The compiler asks for this of the name of a method that is a number, too.
        if let Some(n) = s.index() {
            self.strs[id.at()].key = StrKey::Index(n);
        }
        self.strs[id.at()].interned = true;
        self.names.insert(s, id);
        id
    }
    /// The name of a property that a string stands for.
    #[inline]
    pub fn key_of(&mut self, id: StrId) -> Key {
        let cell = &self.strs[id.at()];
        match cell.key {
            StrKey::Index(n) => Key::Idx(n),
            _ if cell.interned => Key::Str(id),
            StrKey::Name(name) => Key::Str(name),
            StrKey::Unknown => {
                let s = self.str(id);
                let key = match s.index() {
                    Some(n) => StrKey::Index(n),
                    None => StrKey::Name(self.intern(s)),
                };
                self.strs[id.at()].key = key;
                self.key_of(id)
            }
        }
    }
    pub fn key(&mut self, s: &str) -> Key {
        let s = JsStr::from(s);
        match s.index() {
            Some(n) => Key::Idx(n),
            None => Key::Str(self.intern(s)),
        }
    }

    // Symbols and big integers.

    pub fn symbol(&mut self, description: Option<StrId>, private: bool) -> SymId {
        let cell = Symbol {
            description,
            private,
            registered: false,
            free: false,
            mark: false,
        };
        self.charge(24);
        let id = match self.free_syms.pop() {
            Some(at) => {
                self.syms[at as usize] = cell;
                SymId(at)
            }
            None => {
                self.syms.push(cell);
                SymId(self.syms.len() as u32 - 1)
            }
        };
        self.temps.push(Value::Sym(id));
        id
    }
    pub fn big(&mut self, n: BigInt) -> Value {
        self.charge(32 + n.size());
        let cell = Some(Rc::new(n));
        let id = match self.free_bigs.pop() {
            Some(at) => {
                self.bigs[at as usize] = cell;
                BigId(at)
            }
            None => {
                self.bigs.push(cell);
                self.big_marks.push(false);
                BigId(self.bigs.len() as u32 - 1)
            }
        };
        self.temps.push(Value::Big(id));
        Value::Big(id)
    }
    pub fn big_value(&self, id: BigId) -> Rc<BigInt> {
        self.bigs[id.at()].clone().unwrap_or_default()
    }

    // Environments.

    pub fn env(&mut self, parent: EnvId, count: usize, names: Option<Rc<Names>>) -> EnvId {
        self.charge(64 + count * 16);
        match self.free_envs.pop() {
            Some(at) => {
                let env = &mut self.envs[at as usize];
                env.parent = parent;
                env.vars.resize(count, Value::Empty);
                env.object = ObjId::NONE;
                env.names = names;
                env.free = false;
                EnvId(at)
            }
            None => {
                self.envs.push(Env {
                    parent,
                    vars: vec![Value::Empty; count],
                    object: ObjId::NONE,
                    names,
                    free: false,
                    mark: false,
                });
                EnvId(self.envs.len() as u32 - 1)
            }
        }
    }

    // Objects.

    #[inline]
    pub fn alloc(&mut self, shape: ShapeId, kind: Kind) -> ObjId {
        self.charge(80);
        let id = match self.free_objs.pop() {
            Some(at) => {
                let o = &mut self.objs[at as usize];
                o.shape = shape;
                o.realm = 0;
                o.flags = 0;
                o.kind = kind;
                ObjId(at)
            }
            None => {
                self.objs.push(Object {
                    shape,
                    realm: 0,
                    flags: 0,
                    mark: false,
                    slots: vec![],
                    elems: vec![],
                    kind,
                });
                ObjId(self.objs.len() as u32 - 1)
            }
        };
        self.temps.push(Value::Obj(id));
        id
    }
    #[inline(always)]
    pub fn o(&self, id: ObjId) -> &Object {
        &self.objs[id.at()]
    }
    #[inline(always)]
    pub fn m(&mut self, id: ObjId) -> &mut Object {
        &mut self.objs[id.at()]
    }
    #[inline]
    pub fn proto(&self, id: ObjId) -> ObjId {
        self.shapes[self.objs[id.at()].shape.at()].proto
    }

    // Shapes.

    fn add_shape(&mut self, shape: Shape) -> ShapeId {
        self.charge(80);
        match self.free_shapes.pop() {
            Some(at) => {
                self.shapes[at as usize] = shape;
                ShapeId(at)
            }
            None => {
                self.shapes.push(shape);
                ShapeId(self.shapes.len() as u32 - 1)
            }
        }
    }
    /// The shape of an object without properties.
    pub fn root_shape(&mut self, proto: ObjId) -> ShapeId {
        if let Some(id) = self.roots.get(&proto) {
            return *id;
        }
        if proto != ObjId::NONE {
            self.m(proto).flags |= IS_PROTO;
        }
        let id = self.add_shape(Shape {
            proto,
            parent: ShapeId::NONE,
            key: Key::Idx(0),
            attrs: 0,
            count: 0,
            dict: false,
            next: vec![],
            table: None,
            free: false,
            mark: false,
        });
        self.roots.insert(proto, id);
        id
    }
    /// The place and the attributes of a property.
    pub fn find(&mut self, shape: ShapeId, key: Key) -> Option<(u32, u8)> {
        let s = &self.shapes[shape.at()];
        if let Some(table) = &s.table {
            let at = *table.map.get(&key)?;
            return table.rows[at as usize].map(|(_, attrs)| (at, attrs));
        }
        if s.count > 8 {
            let table = Box::new(self.table_of(shape));
            self.shapes[shape.at()].table = Some(table);
            return self.find(shape, key);
        }
        let mut at = s;
        while at.count > 0 {
            if at.key == key {
                return Some((at.count - 1, at.attrs));
            }
            at = &self.shapes[at.parent.at()];
        }
        None
    }
    fn table_of(&self, shape: ShapeId) -> PropTable {
        let rows: Vec<_> = self.rows(shape).into_iter().map(Some).collect();
        let map = (0..)
            .zip(&rows)
            .filter_map(|(i, row)| row.map(|(key, _)| (key, i)));
        PropTable {
            map: map.collect(),
            rows,
        }
    }
    /// The names and attributes of a shape's properties, in the order in which they came.
    pub fn rows(&self, shape: ShapeId) -> Vec<(Key, u8)> {
        let mut at = &self.shapes[shape.at()];
        if let Some(table) = &at.table {
            return table.rows.iter().flatten().copied().collect();
        }
        let mut rows = Vec::with_capacity(at.count as usize);
        while at.count > 0 {
            rows.push((at.key, at.attrs));
            at = &self.shapes[at.parent.at()];
        }
        rows.reverse();
        rows
    }
    /// The shape with one property more, which is not there yet.
    pub fn next_shape(&mut self, shape: ShapeId, key: Key, attrs: u8) -> Option<ShapeId> {
        let s = &self.shapes[shape.at()];
        if s.dict || s.count >= MOST_SHARED {
            return None;
        }
        if let Some(next) = s.next.iter().find(|n| n.0 == key && n.1 == attrs) {
            return Some(next.2);
        }
        // An object that is used as a map would leave a shape for every key.
        if s.next.len() >= 128 {
            return None;
        }
        let (proto, count) = (s.proto, s.count + 1);
        let next = self.add_shape(Shape {
            proto,
            parent: shape,
            key,
            attrs,
            count,
            dict: false,
            next: vec![],
            table: None,
            free: false,
            mark: false,
        });
        self.shapes[shape.at()].next.push((key, attrs, next));
        Some(next)
    }
    /// Note that a prototype changed.
    #[inline]
    pub fn touched(&mut self, o: ObjId) {
        if self.o(o).flags & IS_PROTO != 0 {
            self.epoch = self.epoch.wrapping_add(1);
        }
    }
    /// Add a property that the object does not have.
    pub fn add_prop(&mut self, o: ObjId, key: Key, value: Value, attrs: u8) {
        self.touched(o);
        self.charge(16);
        let shape = self.o(o).shape;
        match self.next_shape(shape, key, attrs) {
            Some(next) => {
                let o = self.m(o);
                o.shape = next;
                o.slots.push(value);
            }
            None => {
                if !self.shapes[shape.at()].dict {
                    self.own_shape(o);
                }
                self.charge(48);
                let shape = self.o(o).shape;
                let s = &mut self.shapes[shape.at()];
                if let Some(table) = &mut s.table {
                    table.map.insert(key, table.rows.len() as u32);
                    table.rows.push(Some((key, attrs)));
                    s.count += 1;
                }
                self.m(o).slots.push(value);
            }
        }
    }
    /// Give the object a shape that no other has, and that no place in the program knows.
    pub fn own_shape(&mut self, o: ObjId) {
        let id = self.o(o).shape;
        let shape = &mut self.shapes[id.at()];
        let (proto, count) = (shape.proto, shape.count);
        let table = match shape.table.take_if(|_| shape.dict) {
            Some(table) => table,
            None => Box::new(self.table_of(id)),
        };
        let id = self.add_shape(Shape {
            proto,
            parent: ShapeId::NONE,
            key: Key::Idx(0),
            attrs: 0,
            count,
            dict: true,
            next: vec![],
            table: Some(table),
            free: false,
            mark: false,
        });
        self.m(o).shape = id;
    }
    pub fn remove_prop(&mut self, o: ObjId, key: Key) {
        let Some((at, _)) = self.find(self.o(o).shape, key) else {
            return;
        };
        self.touched(o);
        self.own_shape(o);
        let shape = self.o(o).shape;
        let object = &mut self.objs[o.at()];
        let shape = &mut self.shapes[shape.at()];
        let Some(table) = &mut shape.table else {
            return;
        };
        table.map.remove(&key);
        table.rows[at as usize] = None;
        object.slots[at as usize] = Value::Undefined;
        // Close the gaps when they are most of the row.
        if table.rows.len() > 16 && table.map.len() < table.rows.len() / 2 {
            let mut to = 0;
            for from in 0..table.rows.len() {
                if let Some(row) = table.rows[from] {
                    table.rows[to] = Some(row);
                    table.map.insert(row.0, to as u32);
                    object.slots[to] = object.slots[from];
                    to += 1;
                }
            }
            table.rows.truncate(to);
            object.slots.truncate(to);
            shape.count = to as u32;
        }
    }
    pub fn set_attrs(&mut self, o: ObjId, key: Key, attrs: u8) {
        let shape = self.o(o).shape;
        let Some((at, old)) = self.find(shape, key) else {
            return;
        };
        if old == attrs {
            return;
        }
        self.touched(o);
        // The newest property can take another way from the shape before it.
        let s = &self.shapes[shape.at()];
        if !s.dict && s.count == at + 1 {
            let parent = s.parent;
            if let Some(next) = self.next_shape(parent, key, attrs) {
                self.m(o).shape = next;
                return;
            }
        }
        self.own_shape(o);
        let shape = self.o(o).shape;
        if let Some(table) = &mut self.shapes[shape.at()].table {
            table.rows[at as usize] = Some((key, attrs));
        }
    }
    pub fn set_proto(&mut self, o: ObjId, proto: ObjId) {
        self.touched(o);
        let shape = self.o(o).shape;
        if self.shapes[shape.at()].dict {
            self.own_shape(o);
            let shape = self.o(o).shape;
            self.shapes[shape.at()].proto = proto;
            if proto != ObjId::NONE {
                self.m(proto).flags |= IS_PROTO;
            }
            return;
        }
        let rows = self.rows(shape);
        let mut to = self.root_shape(proto);
        for (key, attrs) in rows {
            match self.next_shape(to, key, attrs) {
                Some(next) => to = next,
                None => {
                    self.own_shape(o);
                    return self.set_proto(o, proto);
                }
            }
        }
        self.m(o).shape = to;
    }

    // The collector.

    pub fn is_marked(&self, v: Value) -> bool {
        match v {
            Value::Obj(o) => self.objs[o.at()].mark,
            Value::Sym(s) => self.syms[s.at()].mark || self.syms[s.at()].registered,
            _ => true,
        }
    }
    fn drain(&mut self, m: &mut Marker) {
        while let Some(v) = m.stack.pop() {
            match v {
                Value::Obj(id) => {
                    let o = &mut self.objs[id.at()];
                    if o.mark || matches!(o.kind, Kind::Free) {
                        continue;
                    }
                    o.mark = true;
                    m.reached(v);
                    m.size += 80 + 16 * (o.slots.capacity() + o.elems.capacity());
                    m.size += o.kind.weight();
                    m.values(&o.slots);
                    m.values(&o.elems);
                    o.kind.trace(id, m);
                    if o.flags & SPARSE != 0 {
                        if let Some(sparse) = self.sparse.get(&id) {
                            m.size += 48 * sparse.len();
                            sparse.values().for_each(|(v, _)| m.value(*v));
                        }
                    }
                    let mut at = o.shape;
                    while at != ShapeId::NONE {
                        let shape = &mut self.shapes[at.at()];
                        if shape.mark {
                            break;
                        }
                        shape.mark = true;
                        m.size += 80;
                        m.object(shape.proto);
                        if shape.dict {
                            if let Some(table) = &shape.table {
                                m.size += 48 * table.rows.len();
                                table.rows.iter().flatten().for_each(|row| m.key(row.0));
                            }
                        } else {
                            m.key(shape.key);
                        }
                        at = shape.parent;
                    }
                }
                Value::Str(id) => {
                    let s = &mut self.strs[id.at()];
                    if s.mark {
                        continue;
                    }
                    s.mark = true;
                    m.size += 48;
                    if let StrKey::Name(name) = s.key {
                        m.stack.push(Value::Str(name));
                    }
                    match &s.body {
                        Body::Rope(a, b) => {
                            m.stack.push(Value::Str(*a));
                            m.stack.push(Value::Str(*b));
                        }
                        Body::Flat(s) => m.size += s.bytes(),
                        Body::Free => {}
                    }
                }
                Value::Env(id) | Value::Ref(id, _) => {
                    let env = &mut self.envs[id.at()];
                    if env.mark || env.free {
                        continue;
                    }
                    env.mark = true;
                    m.size += 64 + 16 * env.vars.capacity();
                    m.values(&env.vars);
                    m.env(env.parent);
                    m.object(env.object);
                    if let Some(names) = &env.names {
                        m.names(names.vars.iter().map(|n| &n.0));
                    }
                }
                Value::Sym(id) => {
                    let s = &mut self.syms[id.at()];
                    s.mark = true;
                    m.reached(v);
                    if let Some(d) = s.description {
                        m.stack.push(Value::Str(d));
                    }
                }
                Value::Big(id) => {
                    self.big_marks[id.at()] = true;
                    if let Some(n) = &self.bigs[id.at()] {
                        m.size += 32 + n.size();
                    }
                }
                _ => {}
            }
        }
    }
    /// The environment so many steps out.
    #[inline]
    pub fn env_at(&self, env: EnvId, depth: u16) -> EnvId {
        let mut env = env;
        for _ in 0..depth {
            env = self.envs[env.at()].parent;
        }
        env
    }
    /// Free what nothing reaches. `roots` marks where the search begins. The result is what
    /// finalization registries have to say: the registry and the value it holds.
    pub fn collect(&mut self, roots: impl FnOnce(&mut Marker)) -> Vec<(ObjId, Value)> {
        self.marked_code = self.marked_code.wrapping_add(1).max(1);
        let mut m = Marker {
            stack: vec![],
            weak: vec![],
            waiting: Map::default(),
            size: 0,
            round: self.marked_code,
        };
        roots(&mut m);
        m.values(&self.temps);
        for (i, s) in self.syms.iter().enumerate() {
            if s.registered {
                m.stack.push(Value::Sym(SymId(i as u32)));
            }
        }
        self.drain(&mut m);
        // A value of a weak map lives while its key does (ephemerons, after Hayes 1997).
        // Each map is read once, and what its keys do not hold yet waits for them.
        let mut read = 0;
        loop {
            while let Some(id) = m.weak.get(read) {
                read += 1;
                if let Kind::WeakMap(table) = &self.objs[id.at()].kind {
                    for entry in table.iter() {
                        if self.is_marked(entry.key) {
                            m.value(entry.value);
                        } else {
                            let list = m.waiting.entry(waiting_key(entry.key)).or_default();
                            list.push(entry.value);
                        }
                    }
                }
                self.drain(&mut m);
            }
            // Objects of the host can hold each other in ways that only the host knows.
            let Some(reach) = self.reach.clone() else {
                break;
            };
            let (live, waiting): (Vec<_>, Vec<_>) =
                (self.outside.iter()).partition(|(_, o)| self.objs[o.at()].mark);
            let names = |list: Vec<(&Name, &ObjId)>| list.iter().map(|n| *n.0).collect::<Vec<_>>();
            let more = reach(&names(live), &names(waiting));
            let more = more.iter().filter_map(|name| self.outside.get(name));
            let more: Vec<_> = more.filter(|o| !self.objs[o.at()].mark).collect();
            if more.is_empty() {
                break;
            }
            more.iter().for_each(|o| m.object(**o));
            self.drain(&mut m);
        }
        let mut finished = vec![];
        for id in std::mem::take(&mut m.weak) {
            let mut kind = std::mem::replace(&mut self.objs[id.at()].kind, Kind::Ordinary);
            match &mut kind {
                Kind::WeakMap(table) | Kind::WeakSet(table) => {
                    m.size += 32 * table.len();
                    table.retain(|key| self.is_marked(key))
                }
                Kind::WeakRef(target) if !self.is_marked(**target) => **target = Value::Undefined,
                Kind::Registry(registry) => registry.cells.retain_mut(|cell| {
                    let lives = self.is_marked(cell.target);
                    if !self.is_marked(cell.token) {
                        cell.token = Value::Undefined;
                    }
                    if !lives {
                        finished.push((id, cell.held));
                    }
                    lives
                }),
                _ => {}
            }
            self.objs[id.at()].kind = kind;
        }
        // What the registries hold stays until their functions have run.
        finished.iter().for_each(|(_, held)| m.value(*held));
        self.drain(&mut m);
        for id in &self.kept_shapes {
            self.shapes[id.at()].mark = true;
        }
        self.sweep();
        self.live = m.size;
        self.debt = 0;
        self.plan();
        self.due = self.stress;
        finished
    }
    fn sweep(&mut self) {
        for (i, o) in self.objs.iter_mut().enumerate() {
            if o.mark {
                o.mark = false;
            } else if !matches!(o.kind, Kind::Free) {
                if let Kind::Outside(b) = &o.kind {
                    let name = (b.class, b.id);
                    if self.outside.get(&name) == Some(&ObjId(i as u32)) {
                        self.outside.remove(&name);
                    }
                    self.dropped.push(name);
                }
                o.kind = Kind::Free;
                if o.flags & SPARSE != 0 {
                    self.sparse.remove(&ObjId(i as u32));
                }
                for row in [&mut o.slots, &mut o.elems] {
                    row.clear();
                    if row.capacity() > 8 {
                        *row = vec![];
                    }
                }
                self.free_objs.push(i as u32);
            }
        }
        for (i, s) in self.strs.iter_mut().enumerate().skip(self.pinned) {
            if s.mark {
                s.mark = false;
            } else if let Body::Flat(text) = &s.body {
                if s.interned {
                    self.names.remove(text);
                }
                s.interned = false;
                s.body = Body::Free;
                self.free_strs.push(i as u32);
            } else if let Body::Rope(..) = &s.body {
                s.body = Body::Free;
                self.free_strs.push(i as u32);
            }
        }
        for s in &mut self.strs[..self.pinned] {
            s.mark = false;
        }
        for (i, env) in self.envs.iter_mut().enumerate() {
            if env.mark {
                env.mark = false;
            } else if !env.free {
                env.free = true;
                env.names = None;
                env.vars.clear();
                if env.vars.capacity() > 8 {
                    env.vars = vec![];
                }
                self.free_envs.push(i as u32);
            }
        }
        for (i, s) in self.syms.iter_mut().enumerate() {
            if s.mark || s.registered {
                s.mark = false;
            } else if !s.free {
                s.free = true;
                self.free_syms.push(i as u32);
            }
        }
        for (i, mark) in self.big_marks.iter_mut().enumerate() {
            if !std::mem::take(mark) && self.bigs[i].take().is_some() {
                self.free_bigs.push(i as u32);
            }
        }
        // A shape whose objects are all gone goes too, and its number can be used again.
        // `forget_shapes` tells the code that remembers it.
        let live: Vec<bool> = self.shapes.iter().map(|s| s.mark).collect();
        self.roots.retain(|_, id| live[id.at()]);
        for (i, s) in self.shapes.iter_mut().enumerate() {
            if s.mark {
                s.mark = false;
                s.next.retain(|next| live[next.2.at()]);
            } else if !s.free {
                s.free = true;
                s.table = None;
                s.next = vec![];
                self.free_shapes.push(i as u32);
            }
        }
    }
    /// Whether a shape is still there after a collection.
    fn is_shape(&self, id: u32) -> bool {
        self.shapes.get(id as usize).is_some_and(|s| !s.free)
    }
    /// Remember code, so that its places forget shapes that are gone.
    pub fn add_code(&mut self, code: &Rc<Code>) {
        self.charge(code.bytes());
        self.codes.push(Rc::downgrade(code));
        code.funcs.iter().for_each(|f| self.add_code(f));
    }
    pub fn forget_shapes(&mut self) {
        let mut codes = std::mem::take(&mut self.codes);
        codes.retain(|code| {
            let Some(code) = code.upgrade() else {
                return false;
            };
            for ic in code.ics.iter() {
                let seen = ic.seen.get();
                // A write that adds a property remembers the next shape as its holder. The
                // holder of a read is an object, and forgetting one too many does no harm.
                let gone = |id| !self.is_shape(id);
                if seen.shape != ShapeId::NONE
                    && (gone(seen.shape.0) || seen.holder < LEXICAL && gone(seen.holder))
                {
                    ic.seen.set(Seen::NOTHING);
                }
            }
            true
        });
        self.codes = codes;
    }
    pub fn weak(m: &mut Marker, id: ObjId) {
        m.weak.push(id);
    }
    /// The bytes in use, as the collector counts them.
    pub fn bytes(&self) -> usize {
        self.live + self.debt
    }
}

pub const EMPTY: StrId = crate::names::empty;
