//! `ArrayBuffer` and `DataView` (sections 25.1 and 25.3), and the elements of typed arrays.
use super::*;
use crate::{bigint::BigInt, convert::to_int32, number};

pub fn install(vm: &mut Vm) {
    vm.global_class(
        P::ArrayBuffer,
        ctor!("ArrayBuffer", 1, new_buffer),
        defs![def("isView", 1, is_view), SPECIES],
        defs![
            def("get byteLength", 0, buffer_length),
            def("get detached", 0, detached),
            def("get maxByteLength", 0, most_length),
            def("get resizable", 0, resizable),
            def("resize", 1, resize),
            def("slice", 2, slice),
            def("transfer", 0, transfer),
            def("transferToFixedLength", 0, transfer_fixed),
        ],
    );
    let proto = vm.proto(P::ArrayBuffer);
    vm.tag(proto, "ArrayBuffer");
    vm.global_class(
        P::DataView,
        ctor!("DataView", 1, new_view),
        &[],
        defs![
            def("get buffer", 0, view_buffer),
            def("get byteLength", 0, view_length),
            def("get byteOffset", 0, view_offset),
            def("getBigInt64", 1, view_get),
            def("getBigUint64", 1, view_get),
            def("getFloat16", 1, view_get),
            def("getFloat32", 1, view_get),
            def("getFloat64", 1, view_get),
            def("getInt16", 1, view_get),
            def("getInt32", 1, view_get),
            def("getInt8", 1, view_get),
            def("getUint16", 1, view_get),
            def("getUint32", 1, view_get),
            def("getUint8", 1, view_get),
            def("setBigInt64", 2, view_set),
            def("setBigUint64", 2, view_set),
            def("setFloat16", 2, view_set),
            def("setFloat32", 2, view_set),
            def("setFloat64", 2, view_set),
            def("setInt16", 2, view_set),
            def("setInt32", 2, view_set),
            def("setInt8", 2, view_set),
            def("setUint16", 2, view_set),
            def("setUint32", 2, view_set),
            def("setUint8", 2, view_set),
        ],
    );
    let proto = vm.proto(P::DataView);
    vm.tag(proto, "DataView");
}

// Elements.

fn elem_named(name: &str) -> Elem {
    match name {
        "Int8" => Elem::I8,
        "Uint8" => Elem::U8,
        "Int16" => Elem::I16,
        "Uint16" => Elem::U16,
        "Int32" => Elem::I32,
        "Uint32" => Elem::U32,
        "Float16" => Elem::F16,
        "Float32" => Elem::F32,
        "BigInt64" => Elem::I64,
        "BigUint64" => Elem::U64,
        _ => Elem::F64,
    }
}
/// The number that the first bytes are, the lowest first.
#[inline]
pub fn number_of(elem: Elem, b: &[u8]) -> f64 {
    fn first<const N: usize>(b: &[u8]) -> [u8; N] {
        b[..N].try_into().unwrap_or([0; N])
    }
    match elem {
        Elem::I8 => (b[0] as i8).into(),
        Elem::U8 | Elem::U8C => b[0].into(),
        Elem::I16 => i16::from_le_bytes(first(b)).into(),
        Elem::U16 => u16::from_le_bytes(first(b)).into(),
        Elem::I32 => i32::from_le_bytes(first(b)).into(),
        Elem::U32 => u32::from_le_bytes(first(b)).into(),
        Elem::F16 => number::from_half(u16::from_le_bytes(first(b))),
        Elem::F32 => f32::from_le_bytes(first(b)).into(),
        Elem::F64 => f64::from_le_bytes(first(b)),
        Elem::I64 => i64::from_le_bytes(first(b)) as f64,
        Elem::U64 => u64::from_le_bytes(first(b)) as f64,
    }
}
fn bytes_of(elem: Elem, n: f64) -> [u8; 8] {
    let bits = match elem {
        Elem::U8C => n.clamp(0.0, 255.0).round_ties_even() as u64,
        Elem::F16 => number::to_half(n).into(),
        Elem::F32 => (n as f32).to_bits().into(),
        Elem::F64 => n.to_bits(),
        _ => to_int32(n) as u32 as u64,
    };
    bits.to_le_bytes()
}

impl Heap {
    /// Where an element that is a number and is there lies in its buffer.
    #[inline]
    fn typed_place(&self, o: ObjId, n: f64) -> Option<(Elem, ObjId, usize)> {
        let Kind::Typed(t) = &self.o(o).kind else {
            return None;
        };
        let Kind::Buffer(b) = &self.o(t.buffer).kind else {
            return None;
        };
        let (i, size) = (n as usize, t.elem.size());
        let rest = b.data.len().checked_sub(t.offset)? / size;
        let len = t.len.unwrap_or(rest);
        let there = i as f64 == n && i < len && len <= rest;
        (there && !t.elem.is_big()).then(|| (t.elem, t.buffer, t.offset + i * size))
    }
    /// An element of a typed array that is a number, if there is one.
    pub fn typed_number(&self, o: ObjId, n: f64) -> Option<f64> {
        let (elem, buffer, at) = self.typed_place(o, n)?;
        match &self.o(buffer).kind {
            Kind::Buffer(b) => Some(number_of(elem, &b.data[at..])),
            _ => None,
        }
    }
    /// Write such an element. The result says whether it is there.
    pub fn set_typed_number(&mut self, o: ObjId, n: f64, x: f64) -> bool {
        let Some((elem, buffer, at)) = self.typed_place(o, n) else {
            return false;
        };
        if let Kind::Buffer(b) = &mut self.m(buffer).kind {
            let size = elem.size();
            b.data[at..at + size].copy_from_slice(&bytes_of(elem, x)[..size]);
        }
        true
    }
}

impl Vm {
    pub(crate) fn buffer(&self, o: ObjId) -> Option<&Buffer> {
        match &self.heap.o(o).kind {
            Kind::Buffer(b) => Some(b),
            _ => None,
        }
    }
    pub(crate) fn buffer_mut(&mut self, o: ObjId) -> Option<&mut Buffer> {
        match &mut self.heap.m(o).kind {
            Kind::Buffer(b) => Some(b),
            _ => None,
        }
    }
    pub(crate) fn new_buffer(
        &mut self,
        proto: ObjId,
        len: usize,
        most: Option<usize>,
    ) -> Res<ObjId> {
        if most.is_some_and(|most| len > most) {
            return self.range_error("the buffer cannot be longer than its maximum");
        }
        if len.max(most.unwrap_or(0)) > 1 << 32 {
            return self.range_error("the buffer cannot be this long");
        }
        self.room(len)?;
        self.heap.charge(len);
        let b = Buffer {
            data: vec![0; len],
            most,
            detached: false,
        };
        Ok(self.alloc_with(proto, Kind::Buffer(Box::new(b))))
    }
    pub(crate) fn typed(&self, o: ObjId) -> Option<Typed> {
        match &self.heap.o(o).kind {
            Kind::Typed(t) => Some(**t),
            _ => None,
        }
    }
    /// How many elements there are, or None when they are not all in the buffer any more.
    #[inline]
    fn length_in(&self, t: &Typed, size: usize) -> Option<usize> {
        let b = self.buffer(t.buffer)?;
        if b.detached {
            return None;
        }
        let rest = b.data.len().checked_sub(t.offset)?;
        match t.len {
            Some(len) => (len * size <= rest).then_some(len),
            None => Some(rest / size),
        }
    }
    pub(crate) fn typed_length(&self, o: ObjId) -> Option<usize> {
        let t = self.typed(o)?;
        self.length_in(&t, t.elem.size())
    }
    pub(crate) fn buffer_can_shrink(&self, buffer: ObjId) -> bool {
        self.buffer(buffer).is_some_and(|b| b.most.is_some())
    }
    /// The value of the bytes at a place that is there.
    pub(crate) fn load_elem(&mut self, elem: Elem, bytes: &[u8]) -> Value {
        if !elem.is_big() {
            return Value::Num(number_of(elem, bytes));
        }
        let bits = u64::from_le_bytes(bytes[..8].try_into().unwrap_or([0; 8]));
        self.heap.big(if elem == Elem::I64 {
            BigInt::from_i64(bits as i64)
        } else {
            BigInt::from_u64(bits)
        })
    }
    /// The bytes that a value has as an element.
    pub(crate) fn to_elem(&mut self, elem: Elem, v: Value) -> Res<[u8; 8]> {
        if elem.is_big() {
            return Ok(self.to_bigint(v)?.to_u64().to_le_bytes());
        }
        Ok(bytes_of(elem, self.to_number(v)?))
    }
    pub(crate) fn typed_get(&mut self, o: ObjId, i: usize) -> Option<Value> {
        let t = self.typed(o)?;
        let size = t.elem.size();
        if i >= self.length_in(&t, size)? {
            return None;
        }
        let at = t.offset + i * size;
        let data = &self.buffer(t.buffer)?.data;
        if !t.elem.is_big() {
            return Some(Value::Num(number_of(t.elem, &data[at..])));
        }
        let bytes: [u8; 8] = data[at..at + 8].try_into().unwrap_or([0; 8]);
        Some(self.load_elem(t.elem, &bytes))
    }
    /// Write an element. One that is not there is no error, but the value is converted.
    pub(crate) fn typed_set(&mut self, o: ObjId, key: Key, v: Value) -> Res<()> {
        let Some(t) = self.typed(o) else {
            return Ok(());
        };
        let bytes = self.to_elem(t.elem, v)?;
        if let Key::Idx(i) = key {
            self.put_bytes(&t, i as usize, &bytes);
        }
        Ok(())
    }
    pub(crate) fn put_bytes(&mut self, t: &Typed, i: usize, bytes: &[u8; 8]) {
        let size = t.elem.size();
        if self.length_in(t, size).is_some_and(|len| i < len) {
            let at = t.offset + i * size;
            if let Some(b) = self.buffer_mut(t.buffer) {
                b.data[at..at + size].copy_from_slice(&bytes[..size]);
            }
        }
    }
}

// Buffers.

/// The option `maxByteLength`.
fn most_option(vm: &mut Vm, v: Value) -> Res<Option<usize>> {
    let Value::Obj(o) = v else { return Ok(None) };
    match vm.get(o, Key::Str(names::maxByteLength))? {
        Value::Undefined => Ok(None),
        v => vm.to_index(v).map(Some),
    }
}
fn new_buffer(vm: &mut Vm, c: &Call) -> Res {
    if !c.is_new() {
        return vm.type_error("ArrayBuffer needs new");
    }
    let len = vm.to_index(c.arg(vm, 0))?;
    let most = most_option(vm, c.arg(vm, 1))?;
    if most.is_some_and(|most| len > most) {
        return vm.range_error("the buffer cannot be longer than its maximum");
    }
    let proto = vm.proto_for(c, P::ArrayBuffer)?;
    vm.new_buffer(proto, len, most).map(Value::Obj)
}
fn is_view(vm: &mut Vm, c: &Call) -> Res {
    let kind = c.arg(vm, 0).obj().map(|o| &vm.heap.o(o).kind);
    Ok(Value::Bool(matches!(
        kind,
        Some(Kind::Typed(_) | Kind::View(_))
    )))
}
fn this_buffer(vm: &mut Vm, v: Value) -> Res<ObjId> {
    match v {
        Value::Obj(o) if vm.buffer(o).is_some() => Ok(o),
        _ => vm.type_error("this is no ArrayBuffer"),
    }
}
/// The length, for which a buffer that gave its bytes away has 0, and that it did.
fn state(vm: &Vm, o: ObjId) -> (usize, Option<usize>, bool) {
    vm.buffer(o)
        .map_or((0, None, true), |b| (b.data.len(), b.most, b.detached))
}
fn buffer_length(vm: &mut Vm, c: &Call) -> Res {
    let o = this_buffer(vm, c.this)?;
    Ok(Value::from(state(vm, o).0))
}
fn detached(vm: &mut Vm, c: &Call) -> Res {
    let o = this_buffer(vm, c.this)?;
    Ok(Value::Bool(state(vm, o).2))
}
fn most_length(vm: &mut Vm, c: &Call) -> Res {
    let o = this_buffer(vm, c.this)?;
    let (len, most, gone) = state(vm, o);
    Ok(Value::from(if gone { 0 } else { most.unwrap_or(len) }))
}
fn resizable(vm: &mut Vm, c: &Call) -> Res {
    let o = this_buffer(vm, c.this)?;
    Ok(Value::Bool(state(vm, o).1.is_some()))
}
pub fn gone<T>(vm: &mut Vm) -> Res<T> {
    vm.type_error("the buffer gave its bytes away")
}
/// Make room in a buffer for so many bytes, of which it has some already.
fn grow(vm: &mut Vm, o: ObjId, len: usize) -> Res<()> {
    let has = vm.buffer(o).map_or(0, |b| b.data.capacity());
    let more = len.saturating_sub(has);
    vm.room(more)?;
    vm.heap.charge(more);
    if let Some(b) = vm.buffer_mut(o) {
        b.data.reserve_exact(len.saturating_sub(b.data.len()));
    }
    Ok(())
}
fn resize(vm: &mut Vm, c: &Call) -> Res {
    let o = this_buffer(vm, c.this)?;
    let Some(most) = state(vm, o).1 else {
        return vm.type_error("the buffer has a fixed length");
    };
    let len = vm.to_index(c.arg(vm, 0))?;
    if state(vm, o).2 {
        return gone(vm);
    }
    if len > most {
        return vm.range_error("the buffer cannot be longer than its maximum");
    }
    grow(vm, o, len)?;
    if let Some(b) = vm.buffer_mut(o) {
        b.data.resize(len, 0);
    }
    Ok(Value::Undefined)
}
fn slice(vm: &mut Vm, c: &Call) -> Res {
    let o = this_buffer(vm, c.this)?;
    let (len, _, is_gone) = state(vm, o);
    if is_gone {
        return gone(vm);
    }
    let start = vm.relative(c.arg(vm, 0), len as f64, 0.0)?;
    let end = vm.relative(c.arg(vm, 1), len as f64, len as f64)?;
    let count = (end - start).max(0.0);
    let ctor = vm.species_ctor(o, P::ArrayBuffer)?;
    let f = ctor.obj().unwrap_or(ObjId::NONE);
    let new = vm.construct(f, &[Value::Num(count)], f)?;
    this_buffer(vm, Value::Obj(new))?;
    let (new_len, _, new_gone) = state(vm, new);
    if new == o || new_gone || (new_len as f64) < count {
        return vm.type_error("the species of the buffer gave one that does not fit");
    }
    let (len, _, is_gone) = state(vm, o);
    if is_gone {
        return gone(vm);
    }
    let (start, end) = (start as usize, (start + count).min(len as f64) as usize);
    if start < end {
        let part = vm.buffer(o).map_or(vec![], |b| b.data[start..end].to_vec());
        if let Some(b) = vm.buffer_mut(new) {
            b.data[..part.len()].copy_from_slice(&part);
        }
    }
    Ok(Value::Obj(new))
}
fn give_away(vm: &mut Vm, c: &Call, fixed: bool) -> Res {
    let o = this_buffer(vm, c.this)?;
    let len = match c.arg(vm, 0) {
        Value::Undefined => state(vm, o).0,
        v => vm.to_index(v)?,
    };
    let (_, most, is_gone) = state(vm, o);
    if is_gone {
        return gone(vm);
    }
    let proto = vm.proto(P::ArrayBuffer);
    let new = vm.new_buffer(proto, 0, if fixed { None } else { most })?;
    if most.is_some_and(|most| !fixed && len > most) || len > 1 << 32 {
        return vm.range_error("the buffer cannot be this long");
    }
    grow(vm, o, len)?;
    let mut data = vm.detach(o);
    data.resize(len, 0);
    if let Some(b) = vm.buffer_mut(new) {
        b.data = data;
    }
    Ok(Value::Obj(new))
}
impl Vm {
    /// Take the bytes of a buffer, which has none any more.
    pub fn detach(&mut self, o: ObjId) -> Vec<u8> {
        match self.buffer_mut(o) {
            Some(b) => {
                b.detached = true;
                std::mem::take(&mut b.data)
            }
            None => vec![],
        }
    }
}
fn transfer(vm: &mut Vm, c: &Call) -> Res {
    give_away(vm, c, false)
}
fn transfer_fixed(vm: &mut Vm, c: &Call) -> Res {
    give_away(vm, c, true)
}

// Views.

fn new_view(vm: &mut Vm, c: &Call) -> Res {
    if !c.is_new() {
        return vm.type_error("DataView needs new");
    }
    let buffer = this_buffer(vm, c.arg(vm, 0))?;
    let offset = vm.to_index(c.arg(vm, 1))?;
    let fits = |vm: &mut Vm, wanted: Option<usize>| -> Res<()> {
        let (len, _, is_gone) = state(vm, buffer);
        if is_gone {
            return gone(vm);
        }
        if offset > len || wanted.is_some_and(|n| offset + n > len) {
            return vm.range_error("the view does not fit into the buffer");
        }
        Ok(())
    };
    fits(vm, None)?;
    let (whole, most, _) = state(vm, buffer);
    let len = match c.arg(vm, 2) {
        Value::Undefined if most.is_some() => None,
        Value::Undefined => Some(whole - offset),
        v => Some(vm.to_index(v)?),
    };
    fits(vm, len)?;
    let proto = vm.proto_for(c, P::DataView)?;
    fits(vm, len)?;
    let view = Typed {
        buffer,
        elem: Elem::U8,
        offset,
        len,
    };
    Ok(Value::Obj(vm.alloc_with(proto, Kind::View(Box::new(view)))))
}
fn this_view(vm: &mut Vm, c: &Call) -> Res<Typed> {
    match c.this.obj().map(|o| &vm.heap.o(o).kind) {
        Some(Kind::View(t)) => Ok(**t),
        _ => vm.type_error("this is no DataView"),
    }
}
/// How many bytes the view has.
fn view_size(vm: &mut Vm, t: &Typed) -> Res<usize> {
    match vm.length_in(t, 1) {
        Some(len) => Ok(len),
        None => vm.type_error("the view is outside its buffer"),
    }
}
fn view_buffer(vm: &mut Vm, c: &Call) -> Res {
    Ok(Value::Obj(this_view(vm, c)?.buffer))
}
fn view_length(vm: &mut Vm, c: &Call) -> Res {
    let t = this_view(vm, c)?;
    view_size(vm, &t).map(Value::from)
}
fn view_offset(vm: &mut Vm, c: &Call) -> Res {
    let t = this_view(vm, c)?;
    view_size(vm, &t)?;
    Ok(Value::from(t.offset))
}
/// The kind of element that a function such as `getInt8` has in its name.
fn elem_of(vm: &Vm, c: &Call) -> Elem {
    match vm.heap.o(c.func).kind {
        Kind::Native(def) => elem_named(&def.name[3..]),
        _ => Elem::F64,
    }
}
fn view_place(vm: &mut Vm, t: &Typed, i: usize, elem: Elem) -> Res<usize> {
    let len = view_size(vm, t)?;
    if i + elem.size() > len {
        return vm.range_error("the place is outside the view");
    }
    Ok(t.offset + i)
}
fn view_get(vm: &mut Vm, c: &Call) -> Res {
    let t = this_view(vm, c)?;
    let elem = elem_of(vm, c);
    let i = vm.to_index(c.arg(vm, 0))?;
    let little = vm.truthy(c.arg(vm, 1));
    let at = view_place(vm, &t, i, elem)?;
    let mut bytes = [0; 8];
    let size = elem.size();
    if let Some(b) = vm.buffer(t.buffer) {
        bytes[..size].copy_from_slice(&b.data[at..at + size]);
    }
    if !little {
        bytes[..size].reverse();
    }
    Ok(vm.load_elem(elem, &bytes))
}
fn view_set(vm: &mut Vm, c: &Call) -> Res {
    let t = this_view(vm, c)?;
    let elem = elem_of(vm, c);
    let i = vm.to_index(c.arg(vm, 0))?;
    let mut bytes = vm.to_elem(elem, c.arg(vm, 1))?;
    let little = vm.truthy(c.arg(vm, 2));
    let at = view_place(vm, &t, i, elem)?;
    let size = elem.size();
    if !little {
        bytes[..size].reverse();
    }
    if let Some(b) = vm.buffer_mut(t.buffer) {
        b.data[at..at + size].copy_from_slice(&bytes[..size]);
    }
    Ok(Value::Undefined)
}
