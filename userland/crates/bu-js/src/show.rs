//! Values as text for a person, and what a prompt needs to know of them. None of this runs code
//! of the script: a getter is only named, a proxy shows its target, and an iterator keeps what
//! it has.
use crate::{
    builtins::{sym, P},
    heap::*,
    kinds::*,
    names,
    string::JsStr,
    value::*,
    vm::Vm,
};

/// How wide a line gets before a value is laid out over several.
const WIDTH: usize = 76;
/// How many objects inside objects are shown whole.
const DEPTH: usize = 4;
const MOST_ITEMS: usize = 100;

/// A string as a program would write it, in single quotes unless others need fewer escapes.
pub fn quoted(s: &JsStr) -> String {
    let has = |q: char| s.units().any(|u| u32::from(u) == u32::from(q));
    let mark = if !has('\'') {
        '\''
    } else if !has('"') {
        '"'
    } else if !has('`') && !has('$') {
        '`'
    } else {
        '\''
    };
    let mut out = String::from(mark);
    for c in s.code_points() {
        match char::from_u32(c) {
            Some('\n') => out += "\\n",
            Some('\t') => out += "\\t",
            Some('\r') => out += "\\r",
            Some('\\') => out += "\\\\",
            Some(c) if c == mark => {
                out.push('\\');
                out.push(c);
            }
            Some(c) if c.is_control() => out += &format!("\\x{:02x}", u32::from(c)),
            Some(c) => out.push(c),
            None => out += &format!("\\u{c:04x}"),
        }
    }
    out.push(mark);
    out
}
fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    let first = chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || "_$".contains(c));
    first && chars.all(|c| c.is_alphanumeric() || "_$".contains(c))
}
fn width(s: &str) -> usize {
    s.chars().count()
}
/// Parts between brackets: on one line if they fit, and else over several.
fn lay_out(head: String, open: &str, parts: Vec<String>, close: &str, fill: bool) -> String {
    let head = match head.as_str() {
        "" => head,
        _ => head + " ",
    };
    if parts.is_empty() {
        return format!("{head}{open}{close}");
    }
    let space = if open == "[" { "" } else { " " };
    let total: usize = parts.iter().map(|p| width(p) + 2).sum();
    if width(&head) + total + 4 <= WIDTH && !parts.iter().any(|p| p.contains('\n')) {
        return format!("{head}{open}{space}{}{space}{close}", parts.join(", "));
    }
    let mut out = format!("{head}{open}\n");
    if fill {
        let mut line = String::from(" ");
        let count = parts.len();
        for (i, part) in parts.into_iter().enumerate() {
            if width(&line) + width(&part) + 2 > WIDTH && line.len() > 1 {
                out += &line;
                out.push('\n');
                line = String::from(" ");
            }
            line.push(' ');
            line += &part;
            if i + 1 < count {
                line.push(',');
            }
        }
        out += &line;
        out.push('\n');
    } else {
        let lines = parts
            .iter()
            .map(|p| format!("  {}", p.replace('\n', "\n  ")));
        out += &lines.collect::<Vec<_>>().join(",\n");
        out.push('\n');
    }
    out + close
}

impl Vm {
    /// A value as a prompt shows it, and as `console.log` shows what is no string.
    pub fn show(&mut self, v: Value) -> String {
        let mark = self.mark();
        let out = self.show_in(v, &mut vec![]);
        self.sweep_to(mark);
        out
    }
    fn show_in(&mut self, v: Value, above: &mut Vec<ObjId>) -> String {
        match v {
            Value::Obj(o) => self.show_object(o, above),
            Value::Str(s) => quoted(&self.heap.str(s)),
            Value::Num(n) if n == 0.0 && n.is_sign_negative() => "-0".into(),
            Value::Big(_) => {
                let text = self.to_string(v).map(|s| self.heap.peek(s));
                text.unwrap_or_default() + "n"
            }
            Value::Sym(s) => self.show_symbol(s),
            Value::Empty | Value::Env(_) | Value::Ref(..) => "<not set>".into(),
            v => match self.to_string(v) {
                Ok(s) => self.heap.str(s).to_text(),
                Err(_) => String::new(),
            },
        }
    }
    fn show_symbol(&mut self, s: SymId) -> String {
        let name = self.heap.syms[s.at()].description;
        let name = name.map(|s| self.heap.str(s).to_text());
        format!("Symbol({})", name.unwrap_or_default())
    }
    /// A data property of an object or one above it, found without running code.
    fn peek_at(&mut self, o: ObjId, key: Key) -> Option<Value> {
        let mut at = o;
        for _ in 0..1000 {
            if let Kind::Proxy(_) = self.heap.o(at).kind {
                return None;
            }
            if let Some((v, attrs)) = self.own_plain(at, key) {
                return (attrs & ACCESSOR == 0).then_some(v);
            }
            at = self.heap.proto(at);
            if at == ObjId::NONE {
                break;
            }
        }
        None
    }
    fn text_at(&mut self, o: ObjId, key: Key) -> Option<String> {
        match self.peek_at(o, key)? {
            Value::Str(s) => Some(self.heap.str(s).to_text()).filter(|s| !s.is_empty()),
            _ => None,
        }
    }
    /// The name of the constructor, unless it is plain.
    fn class_of(&mut self, o: ObjId) -> Option<String> {
        if self.heap.proto(o) == ObjId::NONE {
            return Some("[no prototype]".into());
        }
        let made = self.peek_at(o, Key::Str(names::constructor));
        let name = match made {
            Some(Value::Obj(f)) => self.text_at(f, Key::Str(names::name)),
            _ => None,
        };
        let tag = Key::Sym(self.sym(sym::toStringTag));
        let tag = self.text_at(o, tag).filter(|t| Some(t) != name.as_ref());
        match (name, tag) {
            (Some(name), Some(tag)) if name == "Object" => Some(tag),
            (Some(name), Some(tag)) => Some(format!("{name} [{tag}]")),
            (name, tag) => name.or(tag),
        }
    }
    fn show_function(&mut self, o: ObjId) -> String {
        let name = self.text_at(o, Key::Str(names::name));
        let is_class = match &self.heap.o(o).kind {
            Kind::Func { code, .. } => code.is_class(),
            Kind::Method(m) => m.code.is_class(),
            _ => false,
        };
        let parent = self.heap.proto(o);
        if !is_class {
            return match name {
                Some(name) => format!("[Function: {name}]"),
                None => "[Function]".into(),
            };
        }
        let mut out = format!("[class {}", name.unwrap_or_else(|| "(no name)".into()));
        if parent != ObjId::NONE && !matches!(self.heap.o(parent).kind, Kind::Native(_)) {
            if let Some(name) = self.text_at(parent, Key::Str(names::name)) {
                out += " extends ";
                out += &name;
            }
        }
        out + "]"
    }
    fn show_error(&mut self, o: ObjId, above: &mut Vec<ObjId>) -> String {
        let mut out = match self.own_plain(o, Key::Str(names::stack)) {
            Some((Value::Str(s), attrs)) if attrs & ACCESSOR == 0 => self.heap.str(s).to_text(),
            _ => {
                let name = self.text_at(o, Key::Str(names::name));
                let message = self.text_at(o, Key::Str(names::message));
                let name = name.unwrap_or_else(|| "Error".into());
                message.map_or(name.clone(), |m| format!("{name}: {m}"))
            }
        };
        if let Some((cause, _)) = self.own_plain(o, Key::Str(names::cause)) {
            out += "\n  cause: ";
            out += &self.show_in(cause, above).replace('\n', "\n  ");
        }
        if let Some((Value::Obj(list), _)) = self.own_plain(o, Key::Str(names::errors)) {
            out += "\n  errors: ";
            out += &self.show_in(Value::Obj(list), above).replace('\n', "\n  ");
        }
        out
    }
    /// What an iterator of the library has not given yet.
    fn show_rest(&mut self, o: ObjId, above: &mut Vec<ObjId>) -> Option<Vec<String>> {
        let mut parts = vec![];
        let pair = |vm: &mut Vm, above: &mut Vec<ObjId>, what, k: String, v| match what {
            What::Keys => k,
            What::Values => vm.show_in(v, above),
            What::Entries => {
                let v = vm.show_in(v, above);
                format!("[{k}, {v}]")
            }
        };
        match &self.heap.o(o).kind {
            Kind::ArrayIter(i) => {
                let (target, at, what) = (i.target.obj(), i.at, i.what);
                let Some(target) = target else {
                    return Some(parts);
                };
                let len = match &self.heap.o(target).kind {
                    Kind::Array { len, .. } => *len as usize,
                    Kind::Typed(_) => self.typed_length(target).unwrap_or(0),
                    _ => return None,
                };
                for i in at..len {
                    if parts.len() == MOST_ITEMS {
                        parts.push(format!("... {} more", len - i));
                        break;
                    }
                    let v = self.own_plain(target, Key::Idx(i as u32));
                    let v = v.map_or(Value::Undefined, |v| v.0);
                    parts.push(pair(self, above, what, i.to_string(), v));
                }
            }
            Kind::MapIter(i) | Kind::SetIter(i) => {
                let (target, mut seq, what) = (i.target.obj(), i.seq, i.what);
                loop {
                    let table = target.map(|t| &self.heap.o(t).kind);
                    let (Some(Kind::Map(t)) | Some(Kind::Set(t))) = table else {
                        break;
                    };
                    let left = t.len();
                    let Some((k, v, next)) = t.from(seq) else {
                        break;
                    };
                    if parts.len() == MOST_ITEMS {
                        parts.push(format!("... {} more", left.saturating_sub(MOST_ITEMS)));
                        break;
                    }
                    let k = self.show_in(k, above);
                    parts.push(pair(self, above, what, k, v));
                    seq = next;
                }
            }
            Kind::StringIter(i) => {
                let (s, at) = **i;
                let s = self.heap.str(s);
                let rest = s.slice(at.min(s.len())..s.len());
                let points: Vec<_> = rest.code_points().take(MOST_ITEMS).collect();
                for c in points {
                    let mut one = crate::string::Builder::new();
                    one.point(c);
                    parts.push(quoted(&one.finish()));
                }
            }
            _ => return None,
        }
        Some(parts)
    }
    fn show_object(&mut self, o: ObjId, above: &mut Vec<ObjId>) -> String {
        if above.contains(&o) {
            return "[Circular]".into();
        }
        if self.check_stack().is_err() {
            return "[...]".into();
        }
        let is_array = matches!(self.heap.o(o).kind, Kind::Array { .. });
        let is_plain = matches!(self.heap.o(o).kind, Kind::Ordinary);
        if above.len() >= DEPTH && (is_array || is_plain) {
            let class = self.class_of(o).unwrap_or_else(|| "Object".into());
            return format!("[{class}]");
        }
        above.push(o);
        let out = self.show_whole(o, above);
        above.pop();
        out
    }
    fn show_whole(&mut self, o: ObjId, above: &mut Vec<ObjId>) -> String {
        let class = self.class_of(o);
        let name = |plain: &str| class.clone().unwrap_or_else(|| plain.into());
        let mut parts = vec![];
        // What the object is, if that is one piece of text.
        let mut whole = None;
        let mut head = String::new();
        let (mut open, mut close, mut fill) = ("{", "}", false);
        match &self.heap.o(o).kind {
            Kind::Array { len, .. } => {
                let len = *len;
                (open, close, fill) = ("[", "]", true);
                if class.as_deref() != Some("Array") {
                    head = format!("{}({len})", name("Array"));
                }
                self.show_items(o, len, &mut parts, above);
                let simple = |p: &String| !p.contains('\n') && width(p) <= 24;
                fill = fill && parts.iter().all(simple);
            }
            Kind::Typed(_) => {
                let len = self.typed_length(o).unwrap_or(0) as u32;
                (open, close, fill) = ("[", "]", true);
                head = format!("{}({len})", name("TypedArray"));
                self.show_items(o, len, &mut parts, above);
            }
            Kind::Buffer(b) => {
                parts.push(format!("byteLength: {}", b.data.len()));
                head = name("ArrayBuffer");
            }
            Kind::Map(t) | Kind::Set(t) => {
                let is_map = matches!(self.heap.o(o).kind, Kind::Map(_));
                let len = t.len();
                let entries = t.iter().take(MOST_ITEMS);
                let entries: Vec<_> = entries.map(|e| (e.key, e.value)).collect();
                head = format!("{}({len})", name(if is_map { "Map" } else { "Set" }));
                for (k, v) in entries {
                    let mut part = self.show_in(k, above);
                    if is_map {
                        part += " => ";
                        part += &self.show_in(v, above);
                    }
                    parts.push(part);
                }
                if len > MOST_ITEMS {
                    parts.push(format!("... {} more", len - MOST_ITEMS));
                }
            }
            Kind::WeakMap(_) | Kind::WeakSet(_) | Kind::WeakRef(_) => {
                head = name("WeakRef");
                parts.push("<nobody can look inside>".into());
            }
            Kind::Promise(p) => {
                let (state, result) = (p.state, p.result);
                head = name("Promise");
                parts.push(match state {
                    State::Pending => "<pending>".into(),
                    State::Fulfilled => self.show_in(result, above),
                    State::Rejected => format!("<rejected> {}", self.show_in(result, above)),
                });
            }
            Kind::Proxy(p) => {
                let target = p.target;
                whole = Some(format!("Proxy {}", self.show_in(target, above)));
            }
            Kind::Error => whole = Some(self.show_error(o, above)),
            Kind::Date(t) => {
                whole = Some(match t.is_nan() {
                    true => "Invalid Date".into(),
                    false => crate::builtins::date::iso(*t),
                })
            }
            Kind::RegExp(r) => {
                let (source, flags) = (r.source, r.flags);
                let source = self.heap.str(source).to_text();
                whole = Some(format!("/{source}/{}", self.heap.str(flags).to_text()));
            }
            Kind::Boolean(b) => whole = Some(format!("[Boolean: {b}]")),
            Kind::Number(n) => {
                let n = self.show_in(Value::Num(*n), above);
                whole = Some(format!("[Number: {n}]"));
            }
            Kind::String(s) => {
                let s = quoted(&self.heap.str(*s));
                whole = Some(format!("[String: {s}]"));
            }
            Kind::Symbol(s) => whole = Some(format!("[{}]", self.show_symbol(*s))),
            Kind::BigInt(n) => {
                let n = self.show_in(Value::Big(*n), above);
                whole = Some(format!("[BigInt: {n}]"));
            }
            Kind::Generator(_) => {
                let state = match self.gen_state(o) {
                    GenState::Done => "<done>",
                    _ => "<not done: [...it] has the rest>",
                };
                head = name("Generator");
                parts.push(state.into());
            }
            Kind::ArrayIter(_) | Kind::MapIter(_) | Kind::SetIter(_) | Kind::StringIter(_) => {
                head = name("Iterator");
                fill = true;
                match self.show_rest(o, above) {
                    Some(list) => parts = list,
                    None => parts.push("<more: [...it] has them>".into()),
                }
            }
            Kind::Helper(_) | Kind::Wrap(_) | Kind::RegExpIter(_) => {
                head = name("Iterator");
                parts.push("<more: [...it] has them>".into());
            }
            Kind::Arguments | Kind::Mapped(_) => {
                (open, close) = ("[", "]");
                head = "Arguments".into();
            }
            _ if self.is_callable(Value::Obj(o)) => whole = Some(self.show_function(o)),
            _ => match class.as_deref() {
                Some("Object") | None => {}
                Some(name) => head = name.into(),
            },
        }
        self.show_props(o, &mut parts, above, whole.is_some());
        match whole {
            Some(whole) if parts.is_empty() => whole,
            Some(whole) => lay_out(whole, "{", parts, "}", false),
            None => lay_out(head, open, parts, close, fill),
        }
    }
    fn show_items(&mut self, o: ObjId, len: u32, parts: &mut Vec<String>, above: &mut Vec<ObjId>) {
        let mut holes = 0;
        let empty = |parts: &mut Vec<String>, holes: &mut u32| {
            if *holes > 0 {
                parts.push(format!("<{holes} empty>"));
            }
            *holes = 0;
        };
        let mut i = 0;
        while i < len {
            if parts.len() >= MOST_ITEMS {
                empty(parts, &mut holes);
                parts.push(format!("... {} more", len - i));
                return;
            }
            match self.own_plain(o, Key::Idx(i)) {
                None => holes += 1,
                Some((v, attrs)) => {
                    empty(parts, &mut holes);
                    parts.push(match attrs & ACCESSOR {
                        0 => self.show_in(v, above),
                        _ => "[Getter]".into(),
                    });
                }
            }
            i += 1;
            // A sparse array can have billions of holes.
            if holes > 1 << 16 {
                let keys = self.own_keys(o).unwrap_or_default();
                let later = keys.into_iter().filter_map(|key| match key {
                    Key::Idx(at) if at >= i && at < len => Some(at),
                    _ => None,
                });
                let next = later.min().unwrap_or(len);
                holes += next - i;
                i = next;
            }
        }
        empty(parts, &mut holes);
    }
    fn show_props(
        &mut self,
        o: ObjId,
        parts: &mut Vec<String>,
        above: &mut Vec<ObjId>,
        by_name_only: bool,
    ) {
        let items = match self.heap.o(o).kind {
            Kind::Proxy(_) => return,
            Kind::Array { .. } | Kind::Typed(_) | Kind::String(_) => true,
            _ => by_name_only,
        };
        let Ok(keys) = self.own_keys(o) else {
            return;
        };
        let mut shown = 0;
        for key in keys {
            if items && matches!(key, Key::Idx(_)) {
                continue;
            }
            let row = match self.heap.o(o).kind {
                Kind::Namespace(_) => match self.get_own(o, key) {
                    Ok(p) => p.map(|p| (p.value, p.attrs)),
                    Err(_) => Some((Value::Empty, E)),
                },
                _ => self.own_plain(o, key),
            };
            let Some((v, attrs)) = row.filter(|r| r.1 & E != 0) else {
                continue;
            };
            if shown == MOST_ITEMS {
                parts.push("... more".into());
                break;
            }
            shown += 1;
            let name = match key {
                Key::Idx(i) => i.to_string(),
                Key::Sym(s) => format!("[{}]", self.show_symbol(s)),
                Key::Str(s) => {
                    let s = self.heap.str(s);
                    let text = s.to_text();
                    if is_name(&text) {
                        text
                    } else {
                        quoted(&s)
                    }
                }
            };
            if matches!(self.heap.o(o).kind, Kind::Arguments | Kind::Mapped(_)) {
                parts.push(self.show_in(v, above));
                continue;
            }
            let value = if attrs & ACCESSOR == 0 {
                self.show_in(v, above)
            } else {
                match v.obj().map(|o| &self.heap.o(o).kind) {
                    Some(Kind::Accessor { get, .. }) if *get == ObjId::NONE => "[Setter]".into(),
                    Some(Kind::Accessor { set, .. }) if *set != ObjId::NONE => {
                        "[Getter/Setter]".into()
                    }
                    _ => "[Getter]".into(),
                }
            };
            parts.push(format!("{name}: {value}"));
        }
    }

    // What there is, for a prompt that completes names.

    /// The names of all global variables and functions.
    pub fn variable_names(&mut self) -> Vec<String> {
        let global = Value::Obj(self.global());
        let mut out = self.property_names(global);
        let names: Vec<_> = self.here().lexical.keys().copied().collect();
        out.extend(names.into_iter().map(|s| self.heap.peek(s)));
        out
    }
    /// The value of a global variable or function. One that a getter makes, or that has no
    /// value yet, is undefined.
    pub fn variable(&mut self, name: &str) -> Option<Value> {
        let key = self.heap.key(name);
        if let Key::Str(s) = key {
            if let Some((at, _)) = self.here().lexical.get(&s) {
                let v = self.here().values[*at as usize];
                return Some(if v.is_empty() { Value::Undefined } else { v });
            }
        }
        let global = self.global();
        if !self.has(global, key).unwrap_or(false) {
            return None;
        }
        Some(self.peek_at(global, key).unwrap_or(Value::Undefined))
    }
    /// The object in which the properties of a value are looked up.
    fn holder(&self, v: Value) -> Option<ObjId> {
        v.obj().or_else(|| self.proto_of(v))
    }
    /// A property of a value, if no code has to run to get it.
    pub fn peek(&mut self, v: Value, name: &str) -> Option<Value> {
        let o = self.holder(v)?;
        let key = self.heap.key(name);
        self.peek_at(o, key)
    }
    /// The names of the properties of a value, those of its prototypes included.
    pub fn property_names(&mut self, v: Value) -> Vec<String> {
        let mut out = vec![];
        let mark = self.mark();
        let mut at = self.holder(v);
        while let Some(o) = at {
            if let Kind::Proxy(_) = self.heap.o(o).kind {
                break;
            }
            for key in self.own_keys(o).unwrap_or_default() {
                if let Key::Str(s) = key {
                    out.push(self.heap.peek(s));
                }
            }
            let p = self.heap.proto(o);
            at = (p != ObjId::NONE).then_some(p);
        }
        self.sweep_to(mark);
        out.sort_unstable();
        out.dedup();
        out
    }
    /// Whether a value is an array of the library.
    pub fn is_list(&self, v: Value) -> bool {
        matches!(
            v.obj().map(|o| &self.heap.o(o).kind),
            Some(Kind::Array { .. })
        )
    }
    /// Whether it is an error, and so has the place where it was made.
    pub fn is_error(&self, v: Value) -> bool {
        matches!(v.obj().map(|o| &self.heap.o(o).kind), Some(Kind::Error))
    }
    /// The bytes of a typed array or a buffer.
    pub fn bytes_of(&self, v: Value) -> Option<Vec<u8>> {
        let o = v.obj()?;
        match &self.heap.o(o).kind {
            Kind::Buffer(b) => Some(b.data.clone()),
            Kind::Typed(t) | Kind::View(t) => {
                let count = self.typed_length(o).unwrap_or(0) * t.elem.size();
                match &self.heap.o(t.buffer).kind {
                    Kind::Buffer(b) => b.data.get(t.offset..t.offset + count).map(<[u8]>::to_vec),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    /// A new `Uint8Array` of these bytes.
    pub fn new_bytes(&mut self, data: Vec<u8>) -> ObjId {
        self.heap.charge(data.len());
        let len = data.len();
        let buffer = Buffer {
            data,
            ..Buffer::default()
        };
        let buffer = self.alloc(P::ArrayBuffer, Kind::Buffer(Box::new(buffer)));
        self.heap.temps.push(Value::Obj(buffer));
        let typed = Typed {
            buffer,
            elem: Elem::U8,
            offset: 0,
            len: Some(len),
        };
        self.alloc(P::Uint8Array, Kind::Typed(Box::new(typed)))
    }
}
