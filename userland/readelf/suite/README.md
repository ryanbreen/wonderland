# readelf fixtures

The Linux image and binutils version are recorded in `golden/ORACLE`. The
[README of objdump's suite](../../objdump/suite/README.md) says how the inputs were built.

The program in `dynamic-versions` has no section headers. With `-D` the reference still
finds the version of each symbol, but `-V` reports that there are none.

No captured case holds these options:

- `--help` and `--version` print our own text. `tests/messages.rs` runs them.
- `--quiet`, `--got-contents`, `-wD`, and `-wE` are not options of the pinned reference.

In a UTF-8 locale the reference cuts a symbol name inside a character that is not ASCII.
readelf keeps the name whole, so the cases that print every name use `plain.o`.
