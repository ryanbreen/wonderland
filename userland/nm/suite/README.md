# nm fixtures

The Linux image and binutils version are recorded in `golden/ORACLE`. The
[README of objdump's suite](../../objdump/suite/README.md) says how the inputs were built.

Two cases record what the options' descriptions leave open. `one-indirect` shows that
a single character in `--ifunc-chars` changes the class of global functions only.
`other-target` shows that `--target` does not refuse an ELF file of another format.

No captured case holds these options:

- `--help` and `--version` print our own text. `tests/messages.rs` runs them.
- `--plugin` loads a shared object into the reference. nm takes the option without effect.
- `--inlines` is not an option of the pinned reference's nm.

The cases whose names start with `other` read files of other machines: x86 of 64 and 32
bits, and big-endian A64. The README of objdump's suite tells how they were built.

`optimized.o` and `common.o` are C compiled with `-flto -O1`, so the reference lists what the
compiler keeps for the linker. It finds the compiler's plugin where Debian's GCC installs it.
