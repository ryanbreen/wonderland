# bu-js

A JavaScript engine in Rust, written from the published standard: ECMA-262 in the edition of
June 2026 (ECMAScript 2026). It is made for `bsh`, the shell that speaks JavaScript, and any
other program can use it too.

It depends on nothing but Rust's standard library, and has no `unsafe` code. All that belongs
to it is in this folder, so it can move to a repository of its own. [DESIGN.md](DESIGN.md)
says how it works.

## What it covers

The whole language: scripts and modules, strict and sloppy code, classes with private parts,
generators, async functions, destructuring, tagged templates, and `with` and `eval`. And the
whole library: `Object`, `Function`, `Array`, `String`, `Number`, `Math`, `BigInt`, `Date`,
`RegExp` with all its flags, `JSON`, `Map`, `Set`, their weak kin, `Proxy`, `Reflect`,
iterators and their helpers, typed arrays, `DataView`, and `Promise`. Annex B, which describes
what browsers kept from older days, is there as well.

These parts are left out by choice. Each is absent or gives a `SyntaxError`:

- ECMA-402. `toLocaleString`, `localeCompare`, and their like are there and know one locale,
  which has the root order of code points, the dates of English, and no grouping of its own.
- `SharedArrayBuffer` and `Atomics`, because there is one thread.
- `\p{...}` in a regular expression for properties of whole strings, such as `RGI_Emoji`.
- `document.all`, which only browsers have.
- Proposals that are not in the edition of 2026, such as `Temporal`, `using`, and decorators.

## How to use it

```rust
let mut vm = Vm::new(host, Limits::default());
vm.global_function("shout", 1, |vm, c| {
    let s = vm.to_string(c.arg(vm, 0))?;
    let s = vm.string(s).to_uppercase();
    Ok(vm.text(s))
});
let v = vm.run_script("hello.js", "shout('hello')")?;
vm.run_jobs()?;
```

`host` is a `Host`, a small trait for what the engine needs from the system: the time, a clock,
a random number to start from, the time zone, and the text of modules. The engine opens no
files and prints nothing.

To let a script await something, a function of the host returns `Vm::new_promise`. When it is
done, the host calls `Vm::settle_promise` and `Vm::run_jobs`.

## Tests

`cargo test -p bu-js` runs the tests of the engine itself.

`examples/js.rs` is a small host for tests. It runs a file, a line after `-e`, or
[test262](https://github.com/tc39/test262), the test suite of the standard. The suite is no part
of this repository. Clone it elsewhere, and say where:

```sh
cargo build --release -p bu-js --example js
target/release/examples/js --test262 ../../test262 --failures failures.txt
target/release/examples/js --test262 ../../test262 built-ins/Array language/statements/class
```

Each test that has no flag about it runs twice, as sloppy and as strict code. The runner prints
the share that passes for each part of the standard, and counts what is left out by choice.

`src/tables.rs` comes from the Unicode Character Database:

```sh
python3 generate.py ../../data/unicode
```

## Where it comes from

The sources are ECMA-262, IEEE 754, the Unicode Standard and its data, and published papers,
which the comments name. No source code of another engine was read, and no design document
that quotes any. test262 was used as data. `src/natural.rs` is a copy of our own arithmetic for
large numbers in `bu-num`, so that this crate stands alone.
