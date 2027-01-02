# The JavaScript engine

`userland/crates/bu-js` runs ECMAScript as ECMA-262 defines it in the edition of June 2026
(ECMAScript 2026). It is made for `bsh`, the shell that speaks JavaScript. It has no outside
crates and no unsafe code, and it depends on no other crate of this repository, so that it can
move to one of its own. It was written from the standard, the data of Unicode, and published
papers, never from another engine.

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
a program, at a call or a jump back, and where a library function calls another or asks for much
memory at once. It does so when the heap has doubled since the last time, or soon after it is
past its limit. Its roots are the registers in use, the frames, the realms, the queue of jobs,
and `temps`. Library functions in Rust keep values in local variables, where the collector
cannot look, so each value they make or read goes on `temps` too, until they return. A value in a weak map waits
under its key until the key is found, so that each map is read once however they hang together
(ephemerons, after Hayes 1997). `Vm::collect_always` collects at every such place, which finds
a value that nothing holds; the runner of test262 does so with `--collect`.

## From source to a result

The lexer and the parser (`lexer.rs`, `parser.rs`) make a tree. A pass over it (`scope.rs`)
finds where each name is declared, which variables a closure takes, and the early errors about
names. The compiler (`compile/`) turns each function into code for a machine with registers.
An instruction is 12 bytes and holds the numbers of its registers. A call of a JavaScript
function adds a frame and does not go deeper into the stack of Rust, and a generator or an
async function takes its registers along to the heap when it stops. A table gives each
instruction its place in the source, for the line and the column of an error.

The interpreter (`interp.rs`) is two loops. The inner one has the registers at hand and does
the common case of common instructions: numbers, comparisons, jumps, variables, and properties
that an inline cache knows. Anything else leaves it for the outer loop, which has every
instruction whole.

`with` and a sloppy direct `eval` are looked up by name while the program runs, and they slow
down only the functions that can see them.

Regular expressions have a matcher of their own (`regexp/`), which goes back as the standard
describes it. `bu-pcre` and `bu-regex` are not used: they match UTF-8 and characters, where
JavaScript matches UTF-16 and single surrogates, clears groups at each turn of a loop, and
looks behind from right to left. Numbers are printed and read with Rust's standard library,
which gives the shortest digits that the standard asks for. Big integers use `natural.rs`, a
copy of our own arithmetic in `bu-num`, and the properties, cases, and normal forms of
characters are in `tables.rs`, which `generate.py` makes from the data of Unicode.

## The host

A program that embeds the engine makes a `Vm`, adds functions with `Vm::global_function`, and
runs source with `Vm::run_script` or `Vm::run_module`. To await a process, a host function
returns `Vm::new_promise`, and the host settles it later with `Vm::settle_promise` and calls
`Vm::run_jobs`. The result of a script stays while its jobs run, until the host runs the next
one. Any other value that the host keeps between calls needs `Vm::keep`, or the collector takes
it.

What the engine needs from the system comes through the trait `Host`: the time, a clock, a
random number to start from, the time zone, and the text of a module. It opens no files, reads
no environment, and prints nothing. It asks `Host::interrupted` now and then, which ends an
endless loop when the user presses Ctrl-C.

An object can stand for something of the host (`outside.rs`): the engine knows a class and a number,
and finds the one object of a number again with `Vm::outside`. Interfaces come from tables of
functions (`Vm::interface`), which find the state of the host with `Vm::data`. A class whose objects
have properties with numbers or names of their own answers for them through the trait `Answers`; the
host is asked for a name only when neither the object nor its prototypes have it, so a place in the
program can still remember where a method was. The collector asks the host which of its objects live
because others do, as the nodes of one tree do, and keeps a list of the numbers whose objects are
gone.

`Host::module` cannot wait. A host that loads files meanwhile asks `Vm::requests` what a module
needs before it runs it, and takes `import()` over with `Vm::on_import`.

`Vm::start` is for a shell. A script that it runs may use `await` outside its functions, which
otherwise only a module may. Its frame then moves to the heap at each `await`, as that of an async
function does, and a promise gets the value of the last statement. For a line of a prompt, `let`,
`const`, and `class` may declare a name again, and code from before sees the new variable.
An `import` there is a statement that awaits the module and declares constants with what it exports
by then. `Vm::check`, and `Vm::check_line` for a prompt, tell a text that is not finished from one
that is wrong, by where the parser stopped.

A host whose promises stand for something that runs can ask with `Vm::on_drop` which of them a
program lets go: the value of an expression statement, or what a function gave to `forEach`. The
compiler adds an instruction for that only when a host asks.

`Vm::show` (`show.rs`) writes a value for a person. It runs no code of the program: it names a
getter, shows the target of a proxy, and lists what an iterator still has without taking it.
`Vm::peek`, `Vm::property_names`, and `Vm::variable_names` tell a prompt what it can complete.

## Limits

`Limits` gives the most memory, frames, and time that a script gets, and how many bytes of the
host's own stack the engine may use. Past one of them the script gets a `RangeError` that it
can catch. A script that goes on after its time is over is ended a second later, and one that
takes 64 MiB more after it was told that it has too much is ended then, with an error that it
cannot catch. That error comes again at each place where the collector may run until the host
has it, so nothing that settles a promise with it can lose it.

The collector counts what is in use: objects, strings, code, buffers, and compiled regular
expressions. What needs much at once asks first (`Vm::room`), and loops of the library look at
the clock and at the memory (`Vm::turn`). The registers of deep calls and the rows that a
library function works with for a moment are not counted.

Rust ends the process when its stack overflows, so what goes deeper as a script says (the
parser, the compiler, a library function that calls back, a proxy) asks first. `stack.rs` tells
how much is in use from the address of a local variable, which needs no unsafe code. The host
has to give the thread more than the limit, which is 4 MiB unless it says otherwise.

## What is left out

ECMA-402, except that `toLocaleString`, `localeCompare`, and their like exist and use the root
locale; `SharedArrayBuffer` and `Atomics`; `document.all`; and proposals that are not in the
edition of 2026. What is not there is a `SyntaxError` or absent. README.md has the figures.
