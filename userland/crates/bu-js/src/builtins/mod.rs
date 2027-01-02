//! The library of the language, and how a realm gets it.

/// A constructor, and a list of functions, that live as long as the program.
macro_rules! ctor {
    ($($all:tt)*) => { const { &constructor($($all)*) } };
}
macro_rules! defs {
    ($($all:tt)*) => { const { &[$($all)*] } };
}
mod array;
mod array_more;
mod bigint;
mod collections;
pub mod date;
mod error;
mod function;
mod global;
mod iterator;
pub mod json;
mod math;
mod number;
mod object;
mod promise;
mod reflect;
mod regexp;
mod string;
mod symbol;
mod typed;
mod typed_array;
mod typed_text;

use crate::{
    heap::*,
    kinds::*,
    names,
    value::*,
    vm::{Realm, Vm},
};

macro_rules! kinds {
    ($($name:ident $parent:ident),* $(,)?) => {
        /// The prototypes of the library, each with the one above it.
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum P { $($name),* }
        impl P {
            const ALL: &[P] = &[$(P::$name),*];
            fn parent(self) -> P {
                match self { $(P::$name => P::$parent),* }
            }
            pub fn name(self) -> &'static str {
                match self { $(P::$name => stringify!($name)),* }
            }
        }
    };
}
kinds! {
    Object Object, Function Object, Array Object, String Object, Number Object, Boolean Object,
    Symbol Object, BigInt Object, Date Object, RegExp Object, Promise Object,
    Error Object, EvalError Error, RangeError Error, ReferenceError Error, SyntaxError Error,
    TypeError Error, URIError Error, AggregateError Error,
    Map Object, Set Object, WeakMap Object, WeakSet Object, WeakRef Object,
    FinalizationRegistry Object, ArrayBuffer Object, DataView Object,
    TypedArray Object, Int8Array TypedArray, Uint8Array TypedArray,
    Uint8ClampedArray TypedArray, Int16Array TypedArray, Uint16Array TypedArray,
    Int32Array TypedArray, Uint32Array TypedArray, Float16Array TypedArray,
    Float32Array TypedArray, Float64Array TypedArray, BigInt64Array TypedArray,
    BigUint64Array TypedArray,
    Iterator Object, ArrayIterator Iterator, MapIterator Iterator, SetIterator Iterator,
    StringIterator Iterator, RegExpStringIterator Iterator, IteratorHelper Iterator,
    WrapForValidIterator Iterator, Generator Iterator,
    AsyncIterator Object, AsyncFromSync AsyncIterator, AsyncGenerator AsyncIterator,
    GeneratorFunction Function, AsyncFunction Function, AsyncGeneratorFunction Function,
}

macro_rules! symbols {
    ($($name:ident),* $(,)?) => {
        /// The number of each well-known symbol.
        #[allow(non_upper_case_globals, non_camel_case_types, clippy::enum_variant_names)]
        pub mod sym {
            enum N { $($name),* }
            $(pub const $name: usize = N::$name as usize;)*
        }
        pub const SYMBOLS: &[&str] = &[$(stringify!($name)),*];
    };
}
symbols! {
    asyncIterator, hasInstance, isConcatSpreadable, iterator, r#match, matchAll, replace,
    search, species, split, toPrimitive, toStringTag, unscopables,
}

impl Vm {
    pub(crate) fn sym(&self, i: usize) -> SymId {
        self.symbols[i]
    }
    /// The key of an entry of the library, and the part it plays: a getter is 1, a setter 2.
    pub(crate) fn def_key(&mut self, name: &str) -> (Key, u8) {
        let (name, part) = match (name.strip_prefix("get "), name.strip_prefix("set ")) {
            (Some(name), _) => (name, 1),
            (_, Some(name)) => (name, 2),
            _ => (name, 0),
        };
        let key = match name.strip_prefix("@@") {
            Some(name) => {
                let is_it = |s: &&str| s.trim_start_matches("r#") == name;
                let i = SYMBOLS.iter().position(is_it).unwrap_or(0);
                Key::Sym(self.sym(i))
            }
            None => self.heap.key(name),
        };
        (key, part)
    }
    pub(crate) fn functions(&mut self, o: ObjId, defs: &'static [Def]) {
        for def in defs {
            let f = Value::Obj(self.native(def));
            let (key, part) = self.def_key(def.name);
            if part == 0 {
                self.heap.add_prop(o, key, f, WC);
            } else {
                // An object of the library refuses nothing.
                let _ = self.define_member(o, key, f, part);
            }
        }
    }
    pub(crate) fn constant(&mut self, o: ObjId, name: &str, v: Value, attrs: u8) {
        let (key, _) = self.def_key(name);
        self.heap.add_prop(o, key, v, attrs);
    }
    /// What `Object.prototype.toString` calls an object.
    pub(crate) fn tag(&mut self, o: ObjId, name: &str) {
        let v = self.text(name);
        self.constant(o, "@@toStringTag", v, C);
    }
    /// A constructor with its prototype, the functions of both, and its global name.
    pub(crate) fn class(
        &mut self,
        p: P,
        def: &'static Def,
        own: &'static [Def],
        methods: &'static [Def],
    ) -> ObjId {
        let f = self.native(def);
        self.settle(f);
        if p.parent() != P::Object {
            let up = self.here().ctors[p.parent() as usize];
            if up != ObjId::NONE {
                self.heap.set_proto(f, up);
            }
        }
        let realm = self.realm as usize;
        self.realms[realm].ctors[p as usize] = f;
        let proto = self.proto(p);
        self.heap
            .add_prop(f, Key::Str(names::prototype), Value::Obj(proto), 0);
        self.heap
            .add_prop(proto, Key::Str(names::constructor), Value::Obj(f), WC);
        self.functions(f, own);
        self.functions(proto, methods);
        f
    }
    /// The same, as a global name.
    pub(crate) fn global_class(
        &mut self,
        p: P,
        def: &'static Def,
        own: &'static [Def],
        methods: &'static [Def],
    ) -> ObjId {
        let f = self.class(p, def, own, methods);
        let global = self.global();
        self.constant(global, def.name, Value::Obj(f), WC);
        f
    }
    /// An object of the library that is no constructor, such as `Math`.
    pub(crate) fn namespace_object(&mut self, name: &str, defs: &'static [Def]) -> ObjId {
        let o = self.new_object();
        self.functions(o, defs);
        self.tag(o, name);
        let global = self.global();
        self.constant(global, name, Value::Obj(o), WC);
        o
    }
    /// What remains in `temps` when a library function has a loop: give it back each turn.
    #[inline]
    pub(crate) fn mark(&self) -> usize {
        self.heap.temps.len()
    }
    #[inline]
    pub(crate) fn sweep_to(&mut self, mark: usize) {
        self.heap.temps.truncate(mark)
    }
    pub(crate) fn hold_value(&mut self, v: Value) {
        self.heap.temps.push(v)
    }
}

/// The getter `Symbol.species`, which gives the constructor itself.
fn species(_: &mut Vm, c: &Call) -> Res {
    Ok(c.this)
}
const SPECIES: Def = def("get @@species", 0, species);
fn nothing(_: &mut Vm, _: &Call) -> Res {
    Ok(Value::Undefined)
}
static NOTHING: Def = def("", 0, nothing);

/// Make the global object of the newest realm, and the library.
pub fn install(vm: &mut Vm) {
    let count = P::ALL.len();
    let base = vm.heap.root_shape(ObjId::NONE);
    let object = vm.heap.alloc(base, Kind::Ordinary);
    vm.realms.push(Realm {
        global: object,
        protos: vec![object; count],
        ctors: vec![ObjId::NONE; count],
        shapes: vec![base; count],
        lexical: Map::default(),
        values: vec![],
        thrower: ObjId::NONE,
        eval: ObjId::NONE,
        array_values: ObjId::NONE,
        nexts: [ObjId::NONE; 5],
        from_async: ObjId::NONE,
        regexp: base,
        regexp_proto: (base, vec![]),
    });
    let realm = vm.realm as usize;
    for p in P::ALL {
        let o = if *p == P::Object {
            object
        } else {
            let kind = match p {
                P::Function => Kind::Native(&NOTHING),
                P::Array => Kind::Array {
                    len: 0,
                    fixed: false,
                },
                P::String => Kind::String(names::empty),
                P::Number => Kind::Number(0.0),
                P::Boolean => Kind::Boolean(false),
                _ => Kind::Ordinary,
            };
            let above = vm.proto(p.parent());
            vm.alloc_with(above, kind)
        };
        vm.heap.m(o).realm = realm as u16;
        let shape = vm.heap.root_shape(o);
        vm.heap.kept_shapes.push(shape);
        vm.realms[realm].protos[*p as usize] = o;
        vm.realms[realm].shapes[*p as usize] = shape;
    }
    let function = vm.proto(P::Function);
    vm.heap.m(function).flags |= LAZY;
    vm.settle(function);
    vm.realms[realm].global = vm.new_object();
    object::install(vm);
    function::install(vm);
    error::install(vm);
    symbol::install(vm);
    iterator::install(vm);
    array::install(vm);
    string::install(vm);
    number::install(vm);
    bigint::install(vm);
    math::install(vm);
    date::install(vm);
    regexp::install(vm);
    json::install(vm);
    collections::install(vm);
    typed::install(vm);
    typed_array::install(vm);
    promise::install(vm);
    reflect::install(vm);
    global::install(vm);
}
