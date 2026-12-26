# The JavaScript engine

`userland/crates/bu-js` runs ECMAScript as ECMA-262 defines it in the edition of June 2026
(ECMAScript 2026). It is made for `bsh`, the shell that speaks JavaScript. It has no outside
crates and no unsafe code, and it was written from the standard, the Unicode data in this
repository, and published papers, never from another engine.

## Values and memory

A value is a small `Copy` enum of 16 bytes: undefined, null, a boolean, a double, or the number
of a string, a symbol, a big integer, or an object. The numbers are indices into tables that the
heap owns (`heap.rs`), so a stale one can name the wrong thing but never touch free memory.

- **Objects** have a shape, a row of values for the named properties, a row of values for the
  dense elements, and a kind that holds what an array, a function, or a date has besides. Few
  objects need elements that are sparse or have attributes of their own, and those have an
  ordered map on the side.
- **Shapes** say which property is in which place of the row, and what the prototype is.
  Objects that got the same properties in the same order share a shape, so a place in the
  program can remember a shape and a place in the row, and skip the search the next time
  (inline caches, after Deutsch and Schiffman 1984, and Hölzle, Chambers, and Ungar 1991). An
  object that lost a property, or has more than 64, gets a shape of its own with a hash table.
- **Strings** are Latin-1 or UTF-16. Adding two long ones makes a rope, which becomes flat when
  someone reads it. Names of properties are interned, so they compare as numbers.
- **Variables** that no inner function uses live in registers. The others live in environments,
  small rows on the heap that a closure keeps.

**The collector** marks and sweeps, and nothing moves. It runs only between two instructions of
a program, at a call or a jump back, when the heap has doubled since the last time. Its roots
are the registers in use, the frames, the realms, the queue of jobs, and `temps`. Library
functions in Rust keep values in local variables, where the collector cannot look, so each
value they make or read goes on `temps` too, until they return.

## From source to a result

The lexer and the parser (`lexer.rs`, `parser.rs`) make a tree. A pass over it (`scope.rs`)
finds where each name is declared, which variables a closure takes, and the early errors about
names. The compiler (`compile/`) turns each function into code for a machine with registers.
An instruction is 12 bytes and holds the numbers of its registers. The interpreter
(`interp.rs`) is one loop: a call of a JavaScript function adds a frame and does not go deeper
into the stack of Rust, and a generator or an async function takes its registers along to the
heap when it stops. A table gives each instruction its place in the source, for the line and
the column of an error.

`with` and a sloppy direct `eval` are looked up by name while the program runs, and they slow
down only the functions that can see them.

Regular expressions have a matcher of their own (`regexp/`), which goes back as the standard
describes it. `bu-pcre` and `bu-regex` are not used: they match UTF-8 and characters, where
JavaScript matches UTF-16 and single surrogates, clears groups at each turn of a loop, and
looks behind from right to left. Numbers are printed and read with Rust's standard library,
which gives the shortest digits that the standard asks for.

## The host

A program that embeds the engine makes a `Vm`, adds functions with `Vm::global_function`, and
runs source with `Vm::run_script` or `Vm::run_module`. To await a process, a host function
returns `Vm::new_promise`, and the host settles it later and calls `Vm::run_jobs`. Modules are
found by a function that the host gives. The engine opens no files, and it prints nothing.

## Limits

`Limits` gives the most memory, frames, and time that a script gets. Past one of them the
script gets a `RangeError` that it can catch. A script that goes on after its time is over is
ended a second later, with an error that it cannot catch.

## What is left out

ECMA-402, except that `toLocaleString`, `localeCompare`, and their like exist and use the root
locale; `SharedArrayBuffer` and `Atomics`; and the parts of Annex B that only old browsers need.
What is not there is a `SyntaxError` or absent. The conformance figures, by part of the
standard, are in the pull requests that change the engine.
