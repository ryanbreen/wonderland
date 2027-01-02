//! Objects whose inside belongs to the host.
use bu_js::{Answer, Answers, Call, Def, Host, Key, Limits, ObjId, Res, Value, Vm};
use std::{cell::RefCell, rc::Rc, time::Duration};

struct Still;
impl Host for Still {
    fn now(&self) -> f64 {
        0.0
    }
    fn elapsed(&self) -> Duration {
        Duration::ZERO
    }
    fn random(&self) -> u64 {
        7
    }
}

/// A host with shelves: each has a row of texts, and a shelf can stand on another one.
#[derive(Default)]
struct Shelves {
    rows: RefCell<Vec<Vec<String>>>,
    protos: RefCell<Vec<ObjId>>,
}
const SHELF: u16 = 3;
const LABELS: u16 = 4;

fn shelves(vm: &Vm) -> Rc<Shelves> {
    vm.data().expect("the host has its data")
}
fn this(vm: &mut Vm, c: &Call) -> Res<usize> {
    match vm.name_of(c.this) {
        Some((SHELF, id)) => Ok(id as usize),
        _ => vm.type_error("this is no shelf"),
    }
}
fn new_shelf(vm: &mut Vm, c: &Call) -> Res {
    if c.new_target.is_undefined() {
        return vm.type_error("a shelf needs new");
    }
    let all = shelves(vm);
    let proto = all.protos.borrow()[0];
    let proto = vm.wanted_proto(c, proto)?;
    all.rows.borrow_mut().push(vec![]);
    let id = all.rows.borrow().len() - 1;
    Ok(vm.new_outside(SHELF, id as u64, proto).into())
}
fn length(vm: &mut Vm, c: &Call) -> Res {
    let id = this(vm, c)?;
    let n = shelves(vm).rows.borrow()[id].len();
    Ok(n.into())
}
fn labels(vm: &mut Vm, c: &Call) -> Res {
    let id = this(vm, c)? as u64;
    if let Some(o) = vm.outside(LABELS, id) {
        return Ok(o.into());
    }
    let proto = shelves(vm).protos.borrow()[1];
    Ok(vm.new_outside(LABELS, id, proto).into())
}
static SHELF_DEF: Def = Def::constructor("Shelf", 0, new_shelf);
static LABELS_DEF: Def = Def::constructor("Labels", 0, new_shelf);
static MEMBERS: &[Def] = &[
    Def::function("get length", 0, length),
    Def::function("get labels", 0, labels),
];

struct Row;
impl Answers for Row {
    fn get(&self, vm: &mut Vm, _: ObjId, id: u64, key: Key) -> Res<Option<Answer>> {
        let Key::Idx(i) = key else { return Ok(None) };
        let text = shelves(vm).rows.borrow()[id as usize].get(i as usize).cloned();
        Ok(text.map(|t| Answer {
            value: vm.text(t),
            writable: true,
            visible: true,
        }))
    }
    fn set(&self, vm: &mut Vm, _: ObjId, id: u64, key: Key, v: Value) -> Res<Option<bool>> {
        let Key::Idx(i) = key else { return Ok(None) };
        let text = vm.to_text(v)?;
        let all = shelves(vm);
        let row = &mut all.rows.borrow_mut()[id as usize];
        row.resize(row.len().max(i as usize + 1), String::new());
        row[i as usize] = text;
        Ok(Some(true))
    }
    fn keys(&self, vm: &mut Vm, _: ObjId, id: u64) -> Vec<Key> {
        let n = shelves(vm).rows.borrow()[id as usize].len();
        (0..n as u32).map(Key::Idx).collect()
    }
}
/// Every name that begins with `x` is there.
struct Named;
impl Answers for Named {
    fn get(&self, vm: &mut Vm, _: ObjId, _: u64, key: Key) -> Res<Option<Answer>> {
        let name = vm.key_name(key).filter(|n| n.starts_with('x'));
        Ok(name.map(|n| Answer {
            value: vm.text(n.to_uppercase()),
            writable: false,
            visible: false,
        }))
    }
    fn keys(&self, _: &mut Vm, _: ObjId, _: u64) -> Vec<Key> {
        vec![]
    }
}

fn vm() -> Vm {
    let limits = Limits {
        stack: 1 << 20,
        ..Limits::default()
    };
    let mut vm = Vm::new(Rc::new(Still), limits);
    let all = Rc::new(Shelves::default());
    vm.set_data(all.clone());
    vm.answer_for(SHELF, Rc::new(Row));
    vm.answer_for(LABELS, Rc::new(Named));
    for (name, members) in [(&SHELF_DEF, MEMBERS), (&LABELS_DEF, &[][..])] {
        let (f, proto) = vm.interface(name, None, &[], members);
        let global = vm.global();
        vm.define(global, name.name, f.into());
        all.protos.borrow_mut().push(proto);
    }
    vm
}
fn run(vm: &mut Vm, text: &str) -> String {
    match vm.run_script("test.js", text) {
        Ok(v) => vm.to_text(v).unwrap_or_default(),
        Err(e) => vm.describe(e).lines().next().unwrap_or("").to_owned(),
    }
}

#[test]
fn a_class_of_the_host_is_one_like_any_other() {
    let mut vm = vm();
    let text = r#"
        class Tall extends Shelf { get height() { return this.length * 10 } }
        const t = new Tall;
        t[1] = "b"; t[0] = "a"; t.owner = "me";
        [t.length, t.height, t[0] + t[1], t[2], 1 in t, 2 in t, Object.keys(t).join("+"),
         t instanceof Shelf, String(t), Array.prototype.join.call(t, "-"), delete t[0],
         Reflect.defineProperty(t, "0", { get() {} }), "length" in t].join()
    "#;
    let wanted = "2,20,ab,,true,false,0+1+owner,true,[object Shelf],a-b,false,false,true";
    assert_eq!(run(&mut vm, text), wanted);
    assert_eq!(run(&mut vm, "Shelf()"), "TypeError: a shelf needs new");
    let text = "Object.getOwnPropertyDescriptor(Shelf.prototype, 'length').get.call({})";
    assert_eq!(run(&mut vm, text), "TypeError: this is no shelf");
}

#[test]
fn names_come_after_what_the_object_has() {
    let mut vm = vm();
    let text = r#"
        const l = new Shelf().labels;
        const read = (o) => o.xa + o.toString.length;
        const first = [read(l), read(l), l.xtra, "xb" in l, "b" in l, Object.keys(l).length];
        "use strict"; l.xa = 5; l.b = 6;
        Object.prototype.xz = "above";
        Object.defineProperty(l, "constructor", { value: 1 });
        first.concat(read(l), l.b, l.xz, l.constructor, l === new Shelf().labels).join()
    "#;
    let wanted = "XA0,XA0,XTRA,true,false,0,XA0,6,above,1,false";
    assert_eq!(run(&mut vm, text), wanted);
}

#[test]
fn the_collector_asks_the_host_and_tells_it() {
    let mut vm = vm();
    // Each shelf with an odd number stands on the one before it.
    vm.on_collect(Rc::new(|live, waiting| {
        let on = |w: &&(u16, u64)| w.1 % 2 == 0 && live.contains(&(w.0, w.1 + 1));
        waiting.iter().filter(on).copied().collect()
    }));
    let text = r#"
        var kept = [], weak = new WeakMap;
        for (let i = 0; i < 6; i++) {
            const s = new Shelf; s.mine = i; weak.set(s, new Shelf);
            if (i == 3) kept.push(s);
        }
        kept.length
    "#;
    assert_eq!(run(&mut vm, text), "1");
    run(&mut vm, "0");
    vm.collect();
    // Numbers 6 and 7 belong to i = 3: the one in `kept`, which stands on nothing odd, and the
    // value of the weak map, which stands on it.
    let mut live: Vec<u64> = vm.all_outside().map(|n| n.1).collect();
    live.sort_unstable();
    assert_eq!(live, [6, 7]);
    let mut gone: Vec<u64> = vm.dropped().iter().map(|n| n.1).collect();
    gone.sort_unstable();
    assert_eq!(gone, [0, 1, 2, 3, 4, 5, 8, 9, 10, 11]);
    assert!(vm.dropped().is_empty());
    run(&mut vm, "kept = [weak.get(kept[0])]; weak = null; 0");
    vm.collect();
    let mut live: Vec<u64> = vm.all_outside().map(|n| n.1).collect();
    live.sort_unstable();
    assert_eq!(live, [6, 7]);
    let six = vm.outside(SHELF, 6).expect("it stands below another");
    let mine = vm.get_name(six, "mine");
    assert_eq!(mine, Ok(Value::Num(3.0)));
}

#[test]
fn held_values_live_with_the_object() {
    let mut vm = vm();
    run(&mut vm, "var s = new Shelf; 0");
    let global = vm.global();
    let Ok(Value::Obj(s)) = vm.get_name(global, "s") else {
        panic!("there is a shelf")
    };
    let v = vm.new_object();
    vm.define(v, "a", Value::Num(4.0));
    vm.hold_in(s, 1, v.into());
    run(&mut vm, "0");
    vm.collect();
    let Value::Obj(v) = vm.held_by(s, 1) else {
        panic!("it is still held")
    };
    assert_eq!(vm.get_name(v, "a"), Ok(Value::Num(4.0)));
    assert_eq!(vm.held_by(s, 0), Value::Undefined);
}

#[test]
fn the_host_can_wait_for_modules() {
    let mut vm = vm();
    let text = "import a from 'x'; export * from './y'; import b from 'x';";
    let wanted = vec![("x".to_owned(), None), ("./y".to_owned(), None)];
    assert_eq!(vm.requests("m.js", text), Ok(wanted));
    let asked = Rc::new(RefCell::new(vec![]));
    let to = asked.clone();
    vm.on_import(move |_, what, from, _| to.borrow_mut().push(format!("{what} {from}")));
    run(&mut vm, "import('./z')");
    assert_eq!(*asked.borrow(), ["./z test.js"]);
}
