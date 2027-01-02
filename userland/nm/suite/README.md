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

`fat.o` is C with an asm statement, compiled with `-O1 -flto -ffat-lto-objects`. We show the three
names of the asm statement too, here and in the index of an archive, so that golden is written by hand.

`names.a` holds such an object whose ordinary symbol table names a section that is not there, and an
ordinary object behind it. Standard output is the reference's. The message about the damaged member is ours.
