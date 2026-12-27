//! The engine as a host sees it. test262 covers the language itself, and does not run here.
use bu_js::{Host, Limits, Module, Ran, Value, Vm};
use std::{cell::RefCell, rc::Rc, time::Duration};

/// A host with a clock that goes one millisecond on at each look, and modules from a list.
struct Test {
    clock: RefCell<u64>,
    modules: Vec<(&'static str, &'static str)>,
}
impl Host for Test {
    fn now(&self) -> f64 {
        1_000_000_000_000.0
    }
    fn elapsed(&self) -> Duration {
        *self.clock.borrow_mut() += 1;
        Duration::from_millis(*self.clock.borrow())
    }
    fn random(&self) -> u64 {
        7
    }
    fn offset(&self, _: f64) -> f64 {
        -5.0 * 3_600_000.0
    }
    fn zone(&self, _: f64) -> String {
        "EST".into()
    }
    fn module(&self, specifier: &str, _: &str, _: Option<&str>) -> Result<Module, String> {
        let found = self.modules.iter().find(|m| m.0 == specifier);
        let (name, text) = found.ok_or_else(|| format!("there is no module {specifier}"))?;
        Ok(Module {
            name: (*name).into(),
            text: text.as_bytes().into(),
        })
    }
}

type Log = Rc<RefCell<Vec<String>>>;

fn vm_with(mut limits: Limits, modules: &[(&'static str, &'static str)]) -> (Vm, Log) {
    // A test runs on a thread with a small stack.
    limits.stack = 1 << 20;
    let host = Test {
        clock: RefCell::new(0),
        modules: modules.to_vec(),
    };
    let mut vm = Vm::new(Rc::new(host), limits);
    let log = Log::default();
    let to = log.clone();
    vm.global_function("log", 1, move |vm, c| {
        let mut parts = vec![];
        for v in c.args(vm) {
            parts.push(vm.to_text(v)?);
        }
        to.borrow_mut().push(parts.join(" "));
        Ok(Value::Undefined)
    });
    (vm, log)
}
fn vm() -> (Vm, Log) {
    vm_with(Limits::default(), &[])
}
/// Run a script and its jobs. The result has what it logged, and an error at the end.
fn run_in(vm: &mut Vm, log: &Log, text: &str) -> String {
    let r = vm.run_script("test.js", text).and_then(|_| vm.run_jobs());
    if let Err(e) = r {
        let e = vm.describe(e);
        log.borrow_mut().push(e);
    }
    log.take().join("\n")
}
fn run(text: &str) -> String {
    let (mut vm, log) = vm();
    run_in(&mut vm, &log, text)
}

/// A program that touches most kinds of values, and what it logs.
const TOUR: &str = r#"
"use strict";
class Shape {
  static #count = 0;
  #name;
  constructor(name) { this.#name = name; Shape.#count++; }
  get name() { return this.#name; }
  static count() { return Shape.#count; }
}
class Circle extends Shape {
  constructor(r) { super("circle"); this.r = r; }
  area = () => Math.round(Math.PI * this.r ** 2);
}
const c = new Circle(3);
log(c.name, c.area(), Shape.count(), c instanceof Shape);

function* walk(tree) {
  if (!tree) return;
  yield* walk(tree.left);
  yield tree.value;
  yield* walk(tree.right);
}
const leaf = (value) => ({ value });
log([...walk({ value: "b", left: leaf("a"), right: leaf("c") })].join(""));

const { a, b: [, second = "none"], ...rest } = { a: 1, b: [2], x: 3, y: 4 };
log(a, second, JSON.stringify(rest));

const words = "the cat and the dog and the bird".split(" ");
const counts = new Map();
for (const w of words) counts.set(w, (counts.get(w) ?? 0) + 1);
log([...counts].sort((p, q) => q[1] - p[1] || (p[0] < q[0] ? -1 : 1)).map(p => p.join(":")));

const m = /(?<year>\d{4})-(?<month>\d\d)/u.exec("on 2026-12-26");
log(m.groups.year, m.groups.month, m.index);
log("a-b-c".replace(/-(.)/g, (_, x) => x.toUpperCase()), "naïve".normalize("NFD").length);
log(2n ** 100n, 0.1 + 0.2, (1234.5678).toFixed(2), (255).toString(16));
log(new Date(0).toISOString(), new Date(2020, 0, 1).getTime());

const seen = [];
const p = new Proxy({}, { get: (t, k) => (seen.push(String(k)), 42), has: () => true });
log(p.anything, "x" in p, seen);
log(`${Object.entries({ q: 1 })}`, [3, 1, 2].toSorted(), Object.groupBy([1, 2, 3], n => n % 2 ? "odd" : "even").odd);

const wait = (n) => new Promise(done => queue.push([n, done]));
const queue = [];
(async () => {
  const [x, y] = await Promise.all([wait(1), wait(2)]);
  log("both", x, y);
  try { await Promise.reject(new TypeError("no")); } catch (e) { log(e.name, e.message); }
  for await (const v of (async function* () { yield 1; yield 2; })()) log("got", v);
})();
for (const [n, done] of queue) done(n * 10);
log(new Uint8Array(new Float32Array([1]).buffer).join());
label: for (let i = 0; ; i++) { for (;;) { if (i > 2) break label; continue label; } }
log(typeof null, typeof (() => 1), [1, [2, [3]]].flat(Infinity).length);
"#;
const TOLD: &str = "circle 28 1 true
abc
1 none {\"x\":3,\"y\":4}
the:3,and:2,bird:1,cat:1,dog:1
2026 12 3
aBC 6
1267650600228229401496703205376 0.30000000000000004 1234.57 ff
1970-01-01T00:00:00.000Z 1577854800000
42 true anything
q,1 1,2,3 1,3
0,0,128,63
object function 3
both 10 20
TypeError no
got 1
got 2";

#[test]
fn a_tour_of_the_language() {
    assert_eq!(run(TOUR), TOLD);
}
/// The same with a collection at each safe point, which finds a value that no root holds.
#[test]
fn the_collector_keeps_what_is_in_use() {
    let (mut vm, log) = vm();
    vm.collect_always();
    assert_eq!(run_in(&mut vm, &log, TOUR), TOLD);
}
#[test]
fn names_stay_with_their_code() {
    let (mut vm, log) = vm();
    vm.collect_always();
    // None of the many names in the text may come to be the name of the parameter.
    let text = "
        let text = [];
        for (let i = 0; i < 2000; i++) text.push('typeof n' + i);
        text = text.join('+');
        let see = Function('return function (secret) { return eval(secret); }');
        for (let i = 0; i < 9; i++);
        log(see()(text).replaceAll('undefined', '').length)";
    assert_eq!(run_in(&mut vm, &log, text), "0");
}
/// Arguments that are spread can be more than the registers of the caller.
#[test]
fn spread_arguments_stay() {
    let (mut vm, log) = vm();
    vm.collect_always();
    let text = "const names = Array.from({ length: 30 }, (_, i) => 'file' + i).join(' ');
        const show = (...all) => all.map(o => o.v).join(' ');
        log(show(...names.split(' ').map(v => ({ v }))) === names);
        class C { x = [0].length; constructor(...args) { this.args = args } }
        const make = (a) => new C(...a);
        log(make(names.split(' ')).args.join(' ') === names);";
    assert_eq!(run_in(&mut vm, &log, text), "true\ntrue");
}
/// What a place in the program remembers must fit the next object that comes there.
#[test]
fn places_remember_the_right_thing() {
    let text = "function read() { return toString }
        log(read() === read(), read() === Object.prototype.toString);
        function write(o) { o.x = 1 }
        write(Object.create(null)); write(Object.create(null));
        const target = {}, seen = [];
        write(new Proxy(target, { set(t, k, v) { seen.push(k); t[k] = v; return true } }));
        log(seen, target.x);
        const list = { __proto__: Uint8Array.prototype };
        Uint8Array.prototype[1.5] = 'no';
        const half = ({ 1.5: x }) => x;
        log(half(list), half(list), half(new Uint8Array(3)));
        const name = ({ 0() {} })[0].name;
        log([42][name]);";
    assert_eq!(run(text), "true true\nx 1\nno no undefined\n42");
}
#[test]
fn garbage_goes() {
    let limits = Limits {
        memory: 32 << 20,
        ..Limits::default()
    };
    let (mut vm, log) = vm_with(limits, &[]);
    let text = "let keep; for (let i = 0; i < 300000; i++) keep = { i, a: [i, i, i], s: 'x' + i };
        const m = new WeakMap(); let k = {};
        for (let i = 0; i < 1000; i++) { const next = {}; m.set(k, next); k = next; }
        log(keep.i)";
    assert_eq!(run_in(&mut vm, &log, text), "299999");
}
#[test]
fn the_head_of_a_class_is_strict() {
    let text = "const o = Object.freeze({ a: 1 });
        const told = [];
        const say = (f) => { try { f(); told.push('fine') } catch (e) { told.push(e.name) } };
        say(() => class { [o.a = 2]() {} });
        say(() => class extends (nowhere = Object) {});
        say(() => { class A {} o.a = 2; });
        log(told.join())";
    assert_eq!(run(text), "TypeError,ReferenceError,fine");
}
#[test]
fn errors_say_where() {
    assert_eq!(
        run("let x = 1;\nlet y = (x +;"),
        "SyntaxError: expected an expression, but found ';'\n    at test.js:2:13"
    );
    assert_eq!(
        run("function f(o) {\n  return o.a.b;\n}\nf({});"),
        "TypeError: cannot read property b of undefined\n    at f (test.js:2:14)\n    at test.js:4:1"
    );
    assert_eq!(
        run("try { missing } catch (e) { log(e instanceof ReferenceError, e.message) }"),
        "true missing is not defined"
    );
}
#[test]
fn a_script_can_catch_its_limits() {
    assert_eq!(
        run("function f() { return 1 + f() } try { f() } catch (e) { log(e.name) } log('on')"),
        "RangeError\non"
    );
    // Through functions of the library, which use the stack of the host.
    assert_eq!(
        run("function f() { return [1].map(f) } try { f() } catch (e) { log(e.name) } log('on')"),
        "RangeError\non"
    );
    let limits = Limits {
        memory: 8 << 20,
        ..Limits::default()
    };
    for text in [
        "const a = []; try { for (;;) a.push({}) } catch (e) { a.length = 0; log(e.name) }",
        "let s = 'x'; try { for (;;) s += s + 'y'.at(0) } catch (e) { s = ''; log(e.name) }",
        "try { 'x'.repeat(1e9) } catch (e) { log(e.name) }",
        "try { new Array(1e7).fill(0) } catch (e) { log(e.name) }",
        "try { new ArrayBuffer(1e8) } catch (e) { log(e.name) }",
        "const a = []; function f() { for (;;) a[a.length] = {} }
            try { f() } catch (e) { a.length = 0; log(e.name) }",
        "try { JSON.parse('[' + '1,'.repeat(4e6) + '1]') } catch (e) { log(e.name) }",
        "try { [...'ab'.repeat(2e6)] } catch (e) { log(e.name) }",
        "try { Object.keys('ab'.repeat(2e6)) } catch (e) { log(e.name) }",
        "try { new Uint8Array(4 << 20).sort((a, b) => 0) } catch (e) { log(e.name) }",
        "const a = [];
            try { for (;;) a.push(RegExp('\\\\p{L}'.repeat(200), 'u')) }
            catch (e) { a.length = 0; log(e.name) }",
    ] {
        let (mut vm, log) = vm_with(limits, &[]);
        assert_eq!(run_in(&mut vm, &log, text), "RangeError", "{text}");
        assert_eq!(run_in(&mut vm, &log, "log([1, 2].length)"), "2", "{text}");
    }
}
/// What a script lets go of, or never had twice, does not count.
#[test]
fn only_what_is_in_use_counts() {
    let limits = Limits {
        memory: 8 << 20,
        ..Limits::default()
    };
    for text in [
        "const b = new ArrayBuffer(6 << 20, { maxByteLength: 6 << 20 });
            b.resize(4 << 20); b.resize(6 << 20); b.transfer(); log('on')",
        "const a = new Uint8Array(2 << 20); a[0] = 1; a.sort(); log(a.at(-1) ? 'on' : '')",
        "(async () => {
            for (let i = 0; i < 100; i++) {
                try { await Promise.reject(new ArrayBuffer(1 << 20)) } catch {}
            }
            log('on');
        })()",
    ] {
        let (mut vm, log) = vm_with(limits, &[]);
        assert_eq!(run_in(&mut vm, &log, text), "on", "{text}");
    }
    let (mut vm, _) = vm_with(limits, &[]);
    for _ in 0..100 {
        assert!(vm.run_script("line", "new ArrayBuffer(1 << 20)").is_ok());
    }
}
#[test]
fn time_ends() {
    let limits = Limits {
        time: Some(Duration::from_millis(20)),
        ..Limits::default()
    };
    let (mut vm, log) = vm_with(limits, &[]);
    let text = "try { for (;;); } catch (e) { log(e.message) }";
    assert_eq!(
        run_in(&mut vm, &log, text),
        "the script took more time than it may"
    );
    // Where the loop is, and what runs it, make no difference.
    for text in [
        "function f() { for (;;); } try { f() } catch (e) { log(e.message) }",
        "function f() { try { for (;;); } catch (e) { return e.message } } log(f())",
        "try { Iterator.from({ next: () => ({}) }).find(() => false) } catch (e) { log(e.message) }",
        "const i = Iterator.from({ next: Object.bind(null, {}) });
            try { i.drop(1 / 0).next() } catch (e) { log(e.message) }",
    ] {
        let (mut vm, log) = vm_with(limits, &[]);
        assert_eq!(
            run_in(&mut vm, &log, text),
            "the script took more time than it may",
            "{text}"
        );
    }
    // A promise that is settled with an error does not lose the last one.
    let (mut vm, log) = vm_with(limits, &[]);
    let text = "for (let i = 0; i < 5; i++) new Promise(r => r({ get then() { for (;;); } }));
        log('on')";
    let r = vm.run_script("test.js", text);
    assert!(matches!(r, Err(Value::Empty)) && log.borrow().is_empty());
    // One that will not hear is stopped for good.
    let (mut vm, _) = vm_with(limits, &[]);
    let r = vm.run_script("test.js", "for (;;) try { for (;;); } catch {} finally { }");
    assert!(matches!(r, Err(Value::Empty)));
    // The host can go on, with new time.
    vm.restart_clock();
    assert!(vm.run_script("test.js", "1 + 1").is_ok());
    // A regular expression that tries without an end hears it too.
    let (mut vm, log) = vm_with(limits, &[]);
    let text = "try { /^(a+)+$/.test('a'.repeat(60) + 'b') } catch (e) { log(e.name) }";
    assert_eq!(run_in(&mut vm, &log, text), "RangeError");
}
/// What a shell does: a function starts something, and the host settles its promise later.
#[test]
fn a_host_settles_promises() {
    let (mut vm, log) = vm();
    let started = Rc::new(RefCell::new(vec![]));
    let list = started.clone();
    vm.global_function("start", 1, move |vm, c| {
        let what = vm.to_text(c.arg(vm, 0))?;
        let promise = vm.new_promise();
        let handle = vm.keep(Value::Obj(promise));
        list.borrow_mut().push((what, handle));
        Ok(Value::Obj(promise))
    });
    let text = "(async () => {
        log(await start('one'));
        try { await start('two') } catch (e) { log(e.message) }
    })()";
    assert_eq!(run_in(&mut vm, &log, text), "");
    vm.collect();
    for expected in ["done one", "two failed"] {
        let (what, handle) = started.borrow_mut().remove(0);
        let result = if what == "one" {
            Ok(vm.text("done one"))
        } else {
            Err(vm.error(bu_js::ErrorKind::Error, "two failed"))
        };
        if let Value::Obj(promise) = vm.kept(&handle) {
            vm.settle_promise(promise, result);
        }
        vm.release(handle);
        assert!(vm.run_jobs().is_ok());
        assert_eq!(log.take().join("\n"), expected);
    }
    assert_eq!(
        run_in(
            &mut vm,
            &log,
            "Promise.reject(1); Promise.reject(2).catch(() => 0)"
        ),
        ""
    );
    assert_eq!(vm.unhandled_rejections(), [Value::Num(1.0)]);
}
#[test]
fn modules_come_from_the_host() {
    let modules = [
        ("a", "import { b } from 'b'; export const a = 'a'; export default () => a + b;"),
        ("b", "import * as all from 'a'; export let b = 'b'; export const keys = () => Object.keys(all);"),
        ("data", "{\"x\": [1, 2]}"),
        ("wrong", "export { nothing } from 'a'"),
    ];
    let (mut vm, log) = vm_with(Limits::default(), &modules);
    let text = "import f, { a } from 'a'; import { keys } from 'b';
        import data from 'data' with { type: 'json' };
        log(f(), a, keys(), data.x.length);
        await import('wrong').catch(e => log(e.name));
        await import('c').catch(e => log(e.message));
        export default 1;";
    let r = vm.run_module("main", text);
    assert!(r.is_ok() && vm.run_jobs().is_ok());
    assert_eq!(
        log.take(),
        [
            "ab a a,default 2",
            "SyntaxError",
            "module c cannot be loaded: there is no module c"
        ]
    );
    assert!(vm.unhandled_rejections().is_empty());
}
#[test]
fn a_line_imports_what_later_lines_use() {
    let modules = [
        (
            "a",
            "export let a = 1, none; export default 'whole'; export const more = () => a++;",
        ),
        ("d", "{\"n\": 5}"),
    ];
    let (mut vm, _) = vm_with(Limits::default(), &modules);
    let table = [
        (
            "import whole, { a, more as add, none } from 'a'",
            "undefined",
        ),
        ("[whole, a, none]", "['whole', 1, undefined]"),
        (
            "add(); import * as all from 'a'; import { a } from 'a'",
            "1",
        ),
        ("all.a + a", "4"),
        ("import data from 'd' with { type: 'json' }; data.n", "5"),
        ("import 'a'", "undefined"),
        ("a = 1", "TypeError"),
        (
            "import { odd } from 'a'",
            "SyntaxError: module a does not export odd",
        ),
        ("odd", "ReferenceError"),
        ("{ import 'a' }", "SyntaxError"),
        ("export let b", "SyntaxError"),
    ];
    for (text, shown) in table {
        let own = line(&mut vm, text);
        assert!(own.starts_with(shown), "{text}: {own}");
    }
    assert!(vm.check("import 'a'").is_err() && vm.check_line("import 'a'").is_ok());
    assert!(vm.check_line("import {").is_err_and(|e| e.unfinished));
}
/// A shell keeps its variables from line to line, and shows the value of each.
#[test]
fn lines_share_their_variables() {
    let (mut vm, log) = vm();
    run_in(&mut vm, &log, "let n = 1; const f = () => n; class C {}");
    assert_eq!(
        run_in(&mut vm, &log, "n++; log(f(), typeof C)"),
        "2 function"
    );
    assert!(run_in(&mut vm, &log, "let n = 3").starts_with("SyntaxError: "));
    let v = vm.run_script("line", "if (n) { n * 2 }");
    assert_eq!(v, Ok(Value::Num(4.0)));
}

/// Run a line of a prompt, and show its value or its error.
fn line(vm: &mut Vm, text: &str) -> String {
    let r = match vm.start("line", text, true) {
        Ok(Ran::Done(v)) => Ok(v),
        Ok(Ran::Waits(p)) => {
            vm.run_jobs().unwrap();
            vm.handle_promise(p);
            vm.promise_result(p).unwrap_or(Ok(Value::Null))
        }
        Err(e) => Err(e),
    };
    vm.forget_unset();
    match r {
        Ok(v) => vm.show(v),
        Err(e) => vm.describe(e),
    }
}
/// At a prompt a name may be declared again, and code that was there before sees the new one.
#[test]
fn a_line_declares_again_what_another_declared() {
    let (mut vm, _) = vm();
    let mut line = |text| line(&mut vm, text);
    line("let n = 1; const f = () => n; class C {}; var v = 1; function g() { return n }");
    assert_eq!(line("f()"), "1");
    assert_eq!(line("const n = 5; f() + g()"), "10");
    assert!(line("n = 6").starts_with("TypeError: n is constant"));
    assert_eq!(line("var n = 7; f() + globalThis.n"), "14");
    assert_eq!(line("let v = 8, C = 9; v + C"), "17");
    assert_eq!(line("function v() {}; typeof v"), "'function'");
    assert!(line("let a = 1; let a = 2").starts_with("SyntaxError: "));
    // A line that fails leaves no name behind that nobody can use.
    assert!(line("let later = nothing()").starts_with("ReferenceError: nothing"));
    assert!(line("later").starts_with("ReferenceError: later is not defined"));
    assert!(line("let undefined = 1").starts_with("SyntaxError: "));
}
#[test]
fn a_script_awaits() {
    let (mut vm, log) = vm();
    let mut line = |text| line(&mut vm, text);
    assert_eq!(line("let x = await Promise.resolve(4); x * 2"), "8");
    assert_eq!(line("for await (const y of [1, 2]) log(y); x"), "4");
    assert_eq!(line("await 1; Promise.resolve(3)"), "Promise { 3 }");
    let failed = line("await 1;\n  await Promise.reject(new Error('no'))");
    assert_eq!(failed, "Error: no\n    at line:2:24");
    assert_eq!(line("await 1; this === globalThis"), "true");
    assert_eq!(line("const f = async () => await 5; await f()"), "5");
    assert_eq!(line("var await = 3; await + 1"), "4");
    assert_eq!(line("await new Promise(() => {})"), "null");
    assert_eq!(log.take(), ["1", "2"]);
}
#[test]
fn a_text_that_stops_too_early_is_not_wrong_yet() {
    let (mut vm, _) = vm();
    let early = [
        "f(1,",
        "{",
        "if (x) {\n",
        "`a",
        "/* note",
        "a = ",
        "for (const x of y)",
        "[1, 2",
        "x => ",
        "class A {",
        "a ? b :",
        "(1 + 2 // note",
        "function f",
    ];
    for text in early {
        assert!(vm.check(text).is_err_and(|e| e.unfinished), "{text}");
    }
    for text in ["1 +* 2", "'a", ")", "let let", "a b", "/x", "f(1))", "{]"] {
        assert!(vm.check(text).is_err_and(|e| !e.unfinished), "{text}");
    }
    for text in ["", "f(1)", "await f()", "a\nb", "for (;;) {}", "// note"] {
        assert!(vm.check(text).is_ok(), "{text}");
    }
    let e = vm.check("let a;\n  a b").unwrap_err();
    assert_eq!((e.line, e.column), (2, 5));
}
#[test]
fn values_are_shown() {
    let (mut vm, log) = vm();
    let table = [
        ("[2, 4, 6]", "[2, 4, 6]"),
        ("'it\\'s\\n' + '\\udc80'", "\"it's\\n\\udc80\""),
        ("({a: 1, 'b-c': [null, undefined], [Symbol('s')]: -0})", "{ a: 1, 'b-c': [null, undefined], [Symbol(s)]: -0 }"),
        ("new Map([['a', {b: 1n}]])", "Map(1) { 'a' => { b: 1n } }"),
        ("new Set([1, 'x']).values()", "Set Iterator { 1, 'x' }"),
        ("let i = [5, 6, 7].entries(); i.next(); i", "Array Iterator { [1, 6], [2, 7] }"),
        ("i.next().value", "[1, 6]"),
        ("'héé'[Symbol.iterator]()", "String Iterator { 'h', 'é', 'é' }"),
        ("(function* walk() { yield 1 })()", "Generator { <not done: [...it] has the rest> }"),
        ("[1, , , 4]", "[1, <2 empty>, 4]"),
        ("let far = []; far[70000] = 42; far[200000] = 1; far", "[<70000 empty>, 42, <129999 empty>, 1]"),
        ("let o = {name: 'o'}; o.self = o; o", "{ name: 'o', self: [Circular] }"),
        ("({get a() { log('ran'); }, set b(x) {}})", "{ a: [Getter], b: [Setter] }"),
        ("new Proxy([1], {get() { log('ran') }})", "Proxy [1]"),
        ("class A {}; class B extends A { x = 1 }; new B", "B { x: 1 }"),
        ("B", "[class B extends A]"),
        ("Object.assign(() => 1, {k: 2})", "[Function] { k: 2 }"),
        ("Math.max", "[Function: max]"),
        ("Math", "Math {}"),
        ("[new Date(0), /a\\/b/gi, Symbol.iterator]", "[1970-01-01T00:00:00.000Z, /a\\/b/gi, Symbol(Symbol.iterator)]"),
        ("new Uint8Array([1, 255])", "Uint8Array(2) [1, 255]"),
        ("Promise.reject(1)", "Promise { <rejected> 1 }"),
        ("Object.create(null)", "[no prototype] {}"),
        ("({a: {b: {c: {d: {e: 1}}}}})", "{ a: { b: { c: { d: [Object] } } } }"),
        ("Array.from({length: 40}, (_, i) => 1000 + i)", "[\n  1000, 1001, 1002, 1003, 1004, 1005, 1006, 1007, 1008, 1009, 1010, 1011,\n  1012, 1013, 1014, 1015, 1016, 1017, 1018, 1019, 1020, 1021, 1022, 1023,\n  1024, 1025, 1026, 1027, 1028, 1029, 1030, 1031, 1032, 1033, 1034, 1035,\n  1036, 1037, 1038, 1039\n]"),
        ("({first: 'x'.repeat(40), second: ['y'.repeat(40)]})", "{\n  first: 'xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx',\n  second: ['yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy']\n}"),
        ("new Error('no', {cause: 'why'})", "Error: no\n    at line:1:1\n  cause: 'why'"),
    ];
    for (text, shown) in table {
        assert_eq!(line(&mut vm, text), shown, "{text}");
    }
    assert!(line(&mut vm, "new Array(2 ** 32 - 1)").contains("empty"));
    assert!(log.take().is_empty());
}
/// A host learns which promise nobody took, and where a value that is no error was thrown.
#[test]
fn a_host_hears_of_what_a_statement_drops() {
    let (mut vm, log) = vm();
    let to = log.clone();
    vm.on_drop(move |vm, p| {
        let n = vm.peek(Value::Obj(p), "n").unwrap_or(Value::Null);
        let text = vm.show(n);
        to.borrow_mut().push(format!("dropped {text}"));
        Ok(())
    });
    line(
        &mut vm,
        "function p(n) { return Object.assign(new Promise(() => {}), {n}) }",
    );
    line(
        &mut vm,
        "p(1); let kept = p(2); void p(3); if (kept) { p(4) } kept && p(5); await 0",
    );
    line(
        &mut vm,
        "(() => { p(6); return p(7) })(); [8, 9].forEach(p); [10].map(p); 0",
    );
    assert_eq!(
        log.take(),
        ["1", "4", "5", "6", "7", "8", "9"].map(|n| format!("dropped {n}"))
    );
    line(&mut vm, "0;\n throw 3");
    assert_eq!(vm.thrown_at().as_deref(), Some("line:2:2"));
}
#[test]
fn a_getter_and_bytes_of_the_host() {
    let (mut vm, _) = vm();
    let o = vm.new_object();
    let global = vm.global();
    vm.define(global, "made", Value::Obj(o));
    vm.define_getter(o, "size", |_, _| Ok(Value::Num(3.0)));
    let bytes = vm.new_bytes(vec![1, 200]);
    vm.define(o, "bytes", Value::Obj(bytes));
    assert_eq!(line(&mut vm, "made.size + made.bytes[1]"), "203");
    assert_eq!(vm.bytes_of(Value::Obj(bytes)), Some(vec![1, 200]));
    let known = vm.variable("made").unwrap();
    let names = vm.property_names(known);
    assert!(names.contains(&"size".into()) && names.contains(&"hasOwnProperty".into()));
    assert!(vm.variable_names().contains(&"made".into()) && vm.variable("not").is_none());
}
