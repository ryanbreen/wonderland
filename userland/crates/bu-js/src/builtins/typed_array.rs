//! Typed arrays (section 23.2). What they have in common with arrays is in `array`, whose
//! functions know that they work on a typed one by the entry that they were called through.
use super::{
    array,
    array_more::{comparator, number_order, sort_values},
    *,
};
use crate::convert::to_integer;

const fn shared(name: &'static str, len: u8, f: NativeFn) -> Def {
    Def {
        typed: true,
        ..def(name, len, f)
    }
}
macro_rules! constructors {
    ($($p:ident $f:ident $elem:ident),* $(,)?) => {
        $(fn $f(vm: &mut Vm, c: &Call) -> Res {
            new_typed(vm, c, Elem::$elem)
        })*
        static CONSTRUCTORS: &[(P, Elem, Def)] = &[
            $((P::$p, Elem::$elem, constructor(stringify!($p), 3, $f))),*
        ];
    };
}
constructors! {
    Int8Array new_i8 I8, Uint8Array new_u8 U8, Uint8ClampedArray new_u8c U8C,
    Int16Array new_i16 I16, Uint16Array new_u16 U16, Int32Array new_i32 I32,
    Uint32Array new_u32 U32, Float16Array new_f16 F16, Float32Array new_f32 F32,
    Float64Array new_f64 F64, BigInt64Array new_i64 I64, BigUint64Array new_u64 U64,
}

pub fn install(vm: &mut Vm) {
    vm.class(
        P::TypedArray,
        ctor!("TypedArray", 0, no_constructor),
        defs![def("from", 1, from), def("of", 0, of), SPECIES],
        defs![
            shared("at", 1, array::at),
            def("get buffer", 0, buffer),
            def("get byteLength", 0, byte_length),
            def("get byteOffset", 0, byte_offset),
            def("copyWithin", 2, copy_within),
            shared("entries", 0, array::entries),
            shared("every", 1, array::every),
            def("fill", 1, fill),
            def("filter", 1, filter),
            shared("find", 1, array::find),
            shared("findIndex", 1, array::find_index),
            shared("findLast", 1, array::find_last),
            shared("findLastIndex", 1, array::find_last_index),
            shared("forEach", 1, array::for_each),
            shared("includes", 1, array::includes),
            shared("indexOf", 1, array::index_of),
            shared("join", 1, array::join),
            shared("keys", 0, array::keys),
            shared("lastIndexOf", 1, array::last_index_of),
            def("get length", 0, length),
            def("map", 1, map),
            shared("reduce", 1, array::reduce),
            shared("reduceRight", 1, array::reduce_right),
            def("reverse", 0, reverse),
            def("set", 1, set),
            def("slice", 2, slice),
            shared("some", 1, array::some),
            def("sort", 1, sort),
            def("subarray", 2, subarray),
            shared("toLocaleString", 0, array::to_locale_string),
            def("toReversed", 0, to_reversed),
            def("toSorted", 1, to_sorted),
            shared("values", 0, array::values),
            def("with", 2, with),
            def("get @@toStringTag", 0, tag),
        ],
    );
    let proto = vm.proto(P::TypedArray);
    let array = vm.proto(P::Array);
    let to_string = Key::Str(names::toString);
    if let Some((f, _)) = vm.own_raw(array, to_string) {
        vm.constant(proto, "toString", f, WC);
    }
    let values = vm.key("values");
    if let Some((f, _)) = vm.own_raw(proto, values) {
        vm.constant(proto, "@@iterator", f, WC);
    }
    for (p, elem, def) in CONSTRUCTORS {
        let f = vm.global_class(*p, def, &[], &[]);
        let proto = vm.proto(*p);
        for o in [f, proto] {
            vm.constant(o, "BYTES_PER_ELEMENT", Value::from(elem.size()), 0);
        }
    }
    typed_text::install(vm);
}

fn no_constructor(vm: &mut Vm, _: &Call) -> Res {
    vm.type_error("TypedArray itself makes no objects")
}
fn proto_kind(elem: Elem) -> P {
    let found = CONSTRUCTORS.iter().find(|c| c.1 == elem);
    found.map_or(P::Uint8Array, |c| c.0)
}
impl Vm {
    pub(crate) fn make_typed(&mut self, proto: ObjId, elem: Elem, len: usize) -> Res<ObjId> {
        let Some(size) = len.checked_mul(elem.size()) else {
            return self.range_error("the typed array cannot be this long");
        };
        let buffers = self.proto(P::ArrayBuffer);
        let buffer = self.new_buffer(buffers, size, None)?;
        let t = Typed {
            buffer,
            elem,
            offset: 0,
            len: Some(len),
        };
        Ok(self.alloc_with(proto, Kind::Typed(Box::new(t))))
    }
    /// A typed array whose elements are all in its buffer, and how many there are.
    pub(crate) fn valid_typed(&mut self, v: Value) -> Res<(ObjId, Typed, usize)> {
        let Some((o, t)) = v.obj().and_then(|o| Some((o, self.typed(o)?))) else {
            return self.type_error("this is no typed array");
        };
        match self.typed_length(o) {
            Some(len) => Ok((o, t, len)),
            None => self.type_error("the typed array is outside its buffer"),
        }
    }
    /// A copy of the bytes of some elements.
    fn bytes(&self, t: &Typed, start: usize, end: usize) -> Vec<u8> {
        let size = t.elem.size();
        let data = self.buffer(t.buffer).map(|b| b.data.as_slice());
        let range = t.offset + start * size..t.offset + end * size;
        data.and_then(|d| d.get(range)).unwrap_or_default().to_vec()
    }
    fn set_bytes(&mut self, t: &Typed, start: usize, bytes: &[u8]) {
        let at = t.offset + start * t.elem.size();
        if let Some(b) = self.buffer_mut(t.buffer) {
            if let Some(place) = b.data.get_mut(at..at + bytes.len()) {
                place.copy_from_slice(bytes);
            }
        }
    }
}

fn new_typed(vm: &mut Vm, c: &Call, elem: Elem) -> Res {
    if !c.is_new() {
        return vm.type_error("a typed array needs new");
    }
    let p = proto_kind(elem);
    let first = c.arg(vm, 0);
    let Value::Obj(from) = first else {
        let len = vm.to_index(first)?;
        let proto = vm.proto_for(c, p)?;
        return vm.make_typed(proto, elem, len).map(Value::Obj);
    };
    let proto = vm.proto_for(c, p)?;
    match vm.heap.o(from).kind {
        Kind::Typed(_) => return copy_of(vm, proto, elem, first).map(Value::Obj),
        Kind::Buffer(_) => return on_buffer(vm, c, proto, elem, from).map(Value::Obj),
        _ => {}
    }
    let key = Key::Sym(vm.sym(sym::iterator));
    let list = match vm.method(first, key)? {
        Some(f) => {
            let i = vm.iterator_from(first, f)?;
            let all = vm.new_array(vec![]);
            vm.iterate_from(&i, &mut |vm, v| {
                vm.turn()?;
                vm.push_elem(Value::Obj(all), v);
                Ok(true)
            })?;
            all
        }
        None => from,
    };
    let len = vm.length_of(list)?;
    let o = vm.make_typed(proto, elem, len as usize)?;
    fill_from(vm, o, 0, list, len as usize)?;
    Ok(Value::Obj(o))
}
/// Write the elements of a list, one after the other.
fn fill_from(vm: &mut Vm, o: ObjId, at: usize, list: ObjId, len: usize) -> Res<()> {
    let mark = vm.mark();
    for i in 0..len {
        vm.turn()?;
        let v = vm.item(list, i as f64)?;
        let key = vm.key_from((at + i) as f64);
        vm.typed_set(o, key, v)?;
        vm.sweep_to(mark);
    }
    Ok(())
}
fn mixed<T>(vm: &mut Vm) -> Res<T> {
    vm.type_error("numbers and BigInts do not mix in typed arrays")
}
fn copy_of(vm: &mut Vm, proto: ObjId, elem: Elem, from: Value) -> Res<ObjId> {
    let (from, t, len) = vm.valid_typed(from)?;
    if t.elem.is_big() != elem.is_big() {
        // The length counts first, which only the size of the memory limits.
        return mixed(vm);
    }
    let o = vm.make_typed(proto, elem, len)?;
    if t.elem == elem {
        let bytes = vm.bytes(&t, 0, len);
        if let Some(new) = vm.typed(o) {
            vm.set_bytes(&new, 0, &bytes);
        }
    } else {
        fill_from(vm, o, 0, from, len)?;
    }
    Ok(o)
}
fn on_buffer(vm: &mut Vm, c: &Call, proto: ObjId, elem: Elem, buffer: ObjId) -> Res<ObjId> {
    let size = elem.size();
    let offset = vm.to_index(c.arg(vm, 1))?;
    if offset % size != 0 {
        return vm.range_error("the offset has to be a multiple of the size of an element");
    }
    let len = match c.arg(vm, 2) {
        Value::Undefined => None,
        v => Some(vm.to_index(v)?),
    };
    let Some((total, resizes)) = vm
        .buffer(buffer)
        .filter(|b| !b.detached)
        .map(|b| (b.data.len(), b.most.is_some()))
    else {
        return typed::gone(vm);
    };
    let len = match len {
        None if resizes => {
            if offset > total {
                return vm.range_error("the offset is outside the buffer");
            }
            None
        }
        None => {
            if total % size != 0 || offset > total {
                return vm.range_error("the typed array does not fit into the buffer");
            }
            Some((total - offset) / size)
        }
        Some(len) => {
            if len.saturating_mul(size).saturating_add(offset) > total {
                return vm.range_error("the typed array does not fit into the buffer");
            }
            Some(len)
        }
    };
    let t = Typed {
        buffer,
        elem,
        offset,
        len,
    };
    Ok(vm.alloc_with(proto, Kind::Typed(Box::new(t))))
}
/// What a constructor makes, which has to be a typed array, and long enough.
fn create(vm: &mut Vm, ctor: Value, args: &[Value]) -> Res<(ObjId, Typed, usize)> {
    let Some(f) = ctor.obj().filter(|_| vm.is_constructor(ctor)) else {
        return vm.type_error("this is no constructor");
    };
    let o = vm.construct(f, args, f)?;
    let new = vm.valid_typed(Value::Obj(o))?;
    if let [Value::Num(n)] = args {
        if (new.2 as f64) < *n {
            return vm.type_error("the constructor gave a typed array that is too short");
        }
    }
    Ok(new)
}
fn species(vm: &mut Vm, o: ObjId, t: &Typed, args: &[Value]) -> Res<(ObjId, Typed, usize)> {
    let ctor = vm.species_ctor(o, proto_kind(t.elem))?;
    let new = create(vm, ctor, args)?;
    if new.1.elem.is_big() != t.elem.is_big() {
        return mixed(vm);
    }
    Ok(new)
}
fn from(vm: &mut Vm, c: &Call) -> Res {
    if !vm.is_constructor(c.this) {
        return vm.type_error("this is no constructor");
    }
    let (f, that) = (c.arg(vm, 1), c.arg(vm, 2));
    let maps = !f.is_undefined();
    if maps && !vm.is_callable(f) {
        return vm.type_error("the second argument is no function");
    }
    let from = c.arg(vm, 0);
    let key = Key::Sym(vm.sym(sym::iterator));
    let list = match vm.method(from, key)? {
        Some(method) => {
            let i = vm.iterator_from(from, method)?;
            let all = vm.new_array(vec![]);
            vm.iterate_from(&i, &mut |vm, v| {
                vm.turn()?;
                vm.push_elem(Value::Obj(all), v);
                Ok(true)
            })?;
            all
        }
        None => vm.to_object(from)?,
    };
    let len = vm.length_of(list)?;
    let (o, ..) = create(vm, c.this, &[Value::Num(len)])?;
    let mark = vm.mark();
    let mut i = 0.0;
    while i < len {
        vm.turn()?;
        let mut v = vm.item(list, i)?;
        if maps {
            v = vm.call(f, that, &[v, Value::Num(i)])?;
        }
        vm.put_item(o, i, v)?;
        vm.sweep_to(mark);
        i += 1.0;
    }
    Ok(Value::Obj(o))
}
fn of(vm: &mut Vm, c: &Call) -> Res {
    let (o, ..) = create(vm, c.this, &[Value::from(c.argc)])?;
    for i in 0..c.argc {
        vm.put_item(o, i as f64, c.arg(vm, i))?;
    }
    Ok(Value::Obj(o))
}

// What it is.

fn this_typed(vm: &mut Vm, c: &Call) -> Res<(ObjId, Typed)> {
    match c.this.obj().and_then(|o| Some((o, vm.typed(o)?))) {
        Some(found) => Ok(found),
        None => vm.type_error("this is no typed array"),
    }
}
fn buffer(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Obj(this_typed(vm, c)?.1.buffer))
}
fn byte_length(vm: &mut Vm, c: &Call) -> Res {
    let (o, t) = this_typed(vm, c)?;
    Ok(Value::from(vm.typed_length(o).unwrap_or(0) * t.elem.size()))
}
fn byte_offset(vm: &mut Vm, c: &Call) -> Res {
    let (o, t) = this_typed(vm, c)?;
    let there = vm.typed_length(o).is_some();
    Ok(Value::from(if there { t.offset } else { 0 }))
}
fn length(vm: &mut Vm, c: &Call) -> Res {
    let (o, _) = this_typed(vm, c)?;
    Ok(Value::from(vm.typed_length(o).unwrap_or(0)))
}
fn tag(vm: &mut Vm, c: &Call) -> Res {
    let t = c.this.obj().and_then(|o| vm.typed(o));
    Ok(match t {
        Some(t) => vm.text(proto_kind(t.elem).name()),
        None => Value::Undefined,
    })
}

// Methods that are not those of an array.

fn copy_within(vm: &mut Vm, c: &Call) -> Res {
    let (o, t, len) = vm.valid_typed(c.this)?;
    let len = len as f64;
    let to = vm.relative(c.arg(vm, 0), len, 0.0)?;
    let from = vm.relative(c.arg(vm, 1), len, 0.0)?;
    let end = vm.relative(c.arg(vm, 2), len, len)?;
    let count = (end - from).min(len - to);
    if count > 0.0 {
        let (_, _, now) = vm.valid_typed(Value::Obj(o))?;
        let count = count.min(now as f64 - from.max(to));
        if count > 0.0 {
            let bytes = vm.bytes(&t, from as usize, (from + count) as usize);
            vm.set_bytes(&t, to as usize, &bytes);
        }
    }
    Ok(c.this)
}
fn fill(vm: &mut Vm, c: &Call) -> Res {
    let (_, t, len) = vm.valid_typed(c.this)?;
    let bytes = vm.to_elem(t.elem, c.arg(vm, 0))?;
    let start = vm.relative(c.arg(vm, 1), len as f64, 0.0)?;
    let end = vm.relative(c.arg(vm, 2), len as f64, len as f64)?;
    let (_, _, now) = vm.valid_typed(c.this)?;
    for i in start as usize..(end as usize).min(now) {
        vm.put_bytes(&t, i, &bytes);
    }
    Ok(c.this)
}
fn with_function(vm: &mut Vm, c: &Call) -> Res<(ObjId, Typed, usize, Value)> {
    let (o, t, len) = vm.valid_typed(c.this)?;
    let f = c.arg(vm, 0);
    if !vm.is_callable(f) {
        return vm.type_error("the argument is no function");
    }
    Ok((o, t, len, f))
}
fn map(vm: &mut Vm, c: &Call) -> Res {
    let (o, t, len, f) = with_function(vm, c)?;
    let (to, ..) = species(vm, o, &t, &[Value::from(len)])?;
    let mark = vm.mark();
    for i in 0..len {
        vm.turn()?;
        let v = vm.item(o, i as f64)?;
        let r = vm.call(f, c.arg(vm, 1), &[v, Value::from(i), c.this])?;
        vm.put_item(to, i as f64, r)?;
        vm.sweep_to(mark);
    }
    Ok(Value::Obj(to))
}
fn filter(vm: &mut Vm, c: &Call) -> Res {
    let (o, t, len, f) = with_function(vm, c)?;
    let kept = Value::Obj(vm.new_array(vec![]));
    let mark = vm.mark();
    let mut count = 0;
    for i in 0..len {
        vm.turn()?;
        let v = vm.item(o, i as f64)?;
        vm.hold_value(v);
        let r = vm.call(f, c.arg(vm, 1), &[v, Value::from(i), c.this])?;
        if vm.truthy(r) {
            vm.push_elem(kept, v);
            count += 1;
        }
        vm.sweep_to(mark);
    }
    let (to, ..) = species(vm, o, &t, &[Value::from(count)])?;
    if let Value::Obj(kept) = kept {
        for i in 0..count {
            let v = vm.item(kept, i as f64)?;
            vm.put_item(to, i as f64, v)?;
        }
    }
    Ok(Value::Obj(to))
}
fn reversed(vm: &mut Vm, t: &Typed, len: usize) -> Vec<u8> {
    let mut bytes = vm.bytes(t, 0, len);
    let size = t.elem.size();
    bytes.reverse();
    bytes.chunks_exact_mut(size).for_each(<[u8]>::reverse);
    bytes
}
fn reverse(vm: &mut Vm, c: &Call) -> Res {
    let (_, t, len) = vm.valid_typed(c.this)?;
    let bytes = reversed(vm, &t, len);
    vm.set_bytes(&t, 0, &bytes);
    Ok(c.this)
}
fn to_reversed(vm: &mut Vm, c: &Call) -> Res {
    let (_, t, len) = vm.valid_typed(c.this)?;
    let bytes = reversed(vm, &t, len);
    same_kind(vm, &t, len, &bytes)
}
/// A new one with the same kind of elements.
fn same_kind(vm: &mut Vm, t: &Typed, len: usize, bytes: &[u8]) -> Res {
    let proto = vm.proto(proto_kind(t.elem));
    let o = vm.make_typed(proto, t.elem, len)?;
    if let Some(new) = vm.typed(o) {
        vm.set_bytes(&new, 0, bytes);
    }
    Ok(Value::Obj(o))
}
fn set(vm: &mut Vm, c: &Call) -> Res {
    let (o, t) = this_typed(vm, c)?;
    let at = to_integer(vm.to_number(c.arg(vm, 1))?);
    if at < 0.0 {
        return vm.range_error("the offset is negative");
    }
    let from = c.arg(vm, 0);
    let (_, _, len) = vm.valid_typed(c.this)?;
    let long = |vm: &mut Vm| vm.range_error("the elements do not fit into the typed array");
    if from.obj().is_some_and(|o| vm.typed(o).is_some()) {
        let (from, s, count) = vm.valid_typed(from)?;
        if s.elem.is_big() != t.elem.is_big() {
            return mixed(vm);
        }
        if at + count as f64 > len as f64 {
            return long(vm);
        }
        let bytes = vm.bytes(&s, 0, count);
        if s.elem == t.elem {
            vm.set_bytes(&t, at as usize, &bytes);
        } else if s.buffer != t.buffer {
            fill_from(vm, o, at as usize, from, count)?;
        } else {
            // Both use the same bytes, so read all of them first.
            let size = s.elem.size();
            for (i, one) in bytes.chunks_exact(size).enumerate() {
                let mut wide = [0; 8];
                wide[..size].copy_from_slice(one);
                let v = vm.load_elem(s.elem, &wide);
                let new = vm.to_elem(t.elem, v)?;
                vm.put_bytes(&t, at as usize + i, &new);
            }
        }
        return Ok(Value::Undefined);
    }
    let list = vm.to_object(from)?;
    let count = vm.length_of(list)?;
    if at + count > len as f64 {
        return long(vm);
    }
    fill_from(vm, o, at as usize, list, count as usize)?;
    Ok(Value::Undefined)
}
fn slice(vm: &mut Vm, c: &Call) -> Res {
    let (o, t, len) = vm.valid_typed(c.this)?;
    let start = vm.relative(c.arg(vm, 0), len as f64, 0.0)?;
    let end = vm.relative(c.arg(vm, 1), len as f64, len as f64)?;
    let count = (end - start).max(0.0);
    let (to, new, _) = species(vm, o, &t, &[Value::Num(count)])?;
    if count > 0.0 {
        let (_, _, now) = vm.valid_typed(c.this)?;
        let (start, end) = (start as usize, (end as usize).min(now));
        if new.elem == t.elem && start < end {
            let mut bytes = vm.bytes(&t, start, end);
            if new.buffer == t.buffer {
                // Byte after byte, so that what was written is read again further on.
                let from = t.offset + start * t.elem.size();
                if let Some(b) = vm.buffer_mut(t.buffer) {
                    for i in 0..bytes.len() {
                        if new.offset + i < b.data.len() {
                            b.data[new.offset + i] = b.data[from + i];
                        }
                    }
                }
            } else {
                let room = vm.buffer(new.buffer).map_or(0, |b| b.data.len());
                bytes.truncate(room.saturating_sub(new.offset));
                vm.set_bytes(&new, 0, &bytes);
            }
        } else {
            for (n, i) in (start..end).enumerate() {
                let v = vm.item(o, i as f64)?;
                vm.put_item(to, n as f64, v)?;
            }
        }
    }
    Ok(Value::Obj(to))
}
fn subarray(vm: &mut Vm, c: &Call) -> Res {
    let (o, t) = this_typed(vm, c)?;
    let len = vm.typed_length(o).unwrap_or(0) as f64;
    let start = vm.relative(c.arg(vm, 0), len, 0.0)?;
    let end = c.arg(vm, 1);
    let count = if t.len.is_none() && end.is_undefined() {
        None
    } else {
        Some((vm.relative(end, len, len)? - start).max(0.0))
    };
    let offset = t.offset as f64 + start * t.elem.size() as f64;
    let mut args = vec![Value::Obj(t.buffer), Value::Num(offset)];
    args.extend(count.map(Value::Num));
    let (new, ..) = species(vm, o, &t, &args)?;
    Ok(Value::Obj(new))
}
fn put_in_order<const N: usize>(elem: Elem, bytes: &mut [u8]) {
    let (all, _) = bytes.as_chunks_mut::<N>();
    if elem.is_big() {
        all.sort_unstable_by_key(|b| {
            let bits = u64::from_le_bytes(b[..].try_into().unwrap_or([0; 8]));
            // The sign of a signed one is the highest bit, which comes first.
            if elem == Elem::I64 {
                bits ^ 1 << 63
            } else {
                bits
            }
        });
    } else {
        all.sort_unstable_by(|a, b| {
            number_order(typed::number_of(elem, a), typed::number_of(elem, b))
        });
    }
}
/// The elements in order, as bytes.
fn sorted(vm: &mut Vm, t: &Typed, len: usize, f: Value) -> Res<Vec<u8>> {
    let size = t.elem.size();
    vm.room(len * size)?;
    let mut bytes = vm.bytes(t, 0, len);
    if f.is_undefined() {
        match size {
            1 => put_in_order::<1>(t.elem, &mut bytes),
            2 => put_in_order::<2>(t.elem, &mut bytes),
            4 => put_in_order::<4>(t.elem, &mut bytes),
            _ => put_in_order::<8>(t.elem, &mut bytes),
        }
        return Ok(bytes);
    }
    // The values, and two rows of them while they are sorted.
    vm.room(len * 3 * size_of::<Value>())?;
    let list = vm.new_array(vec![]);
    for one in bytes.chunks_exact(size) {
        vm.turn()?;
        let v = vm.load_elem(t.elem, one);
        vm.push_elem(Value::Obj(list), v);
    }
    let values = vm.heap.o(list).elems.clone();
    let mut out = Vec::with_capacity(bytes.len());
    for v in sort_values(vm, values, f)? {
        let one = vm.to_elem(t.elem, v)?;
        out.extend_from_slice(&one[..size]);
    }
    Ok(out)
}
fn sort(vm: &mut Vm, c: &Call) -> Res {
    let f = comparator(vm, c)?;
    let (o, t, len) = vm.valid_typed(c.this)?;
    let mut bytes = sorted(vm, &t, len, f)?;
    let now = vm.typed_length(o).unwrap_or(0).min(len);
    bytes.truncate(now * t.elem.size());
    vm.set_bytes(&t, 0, &bytes);
    Ok(c.this)
}
fn to_sorted(vm: &mut Vm, c: &Call) -> Res {
    let f = comparator(vm, c)?;
    let (_, t, len) = vm.valid_typed(c.this)?;
    let bytes = sorted(vm, &t, len, f)?;
    same_kind(vm, &t, len, &bytes)
}
fn with(vm: &mut Vm, c: &Call) -> Res {
    let (o, t, len) = vm.valid_typed(c.this)?;
    let n = vm.to_integer(c.arg(vm, 0))?;
    let at = if n < 0.0 { len as f64 + n } else { n };
    let new = vm.to_elem(t.elem, c.arg(vm, 1))?;
    let now = vm.typed_length(o).unwrap_or(0);
    if at < 0.0 || at >= now as f64 {
        return vm.range_error("the index is out of range");
    }
    let size = t.elem.size();
    let mut bytes = vm.bytes(&t, 0, len.min(now));
    let at = at as usize;
    // Elements that are gone since are undefined, which is NaN or 0, and no BigInt.
    for i in now..len {
        let none = if i == at {
            [0; 8]
        } else {
            vm.to_elem(t.elem, Value::Undefined)?
        };
        bytes.extend_from_slice(&none[..size]);
    }
    if at < len {
        bytes[at * size..(at + 1) * size].copy_from_slice(&new[..size]);
    }
    same_kind(vm, &t, len, &bytes)
}
