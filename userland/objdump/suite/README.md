# objdump fixtures

The Linux image and binutils version are recorded in `golden/ORACLE`.

The inputs of the `kinds`, `lines`, `split`, `formats`, `isa`, `gnu`, `debuglink`,
`mixed`, and `headless` fixtures come from the files in `sources/`, which were written for these suites. The pinned image built them:
`build.sh` ran there through `bcapture --linux`, with the other files beside it, and
the results were copied as bytes. The suites of nm, strip, objcopy, and readelf use the
same results. A new build gives the same bytes, except for the date of the symbol index
in `dated.a`.

- `kinds.s` has one symbol, section, or relocation of each common kind. `plain.o` is the
  same file with ASCII names only.
- `lines.c` gives debugging data, an inlined call, and a procedure linkage table.
- `split.c` gives split debugging data, CTF, SFrame, and the sections of an object for
  link-time optimization.
- `stabs.s` has a few stabs.
- `isa.s` has one word for each A64 mnemonic, and several for the instructions with the
  most operand forms. The words were picked at random from those that the reference
  could name, without SVE and SME.
- `sve.s` has one word for each SVE and SME instruction that the reference can name, with
  random operands.
- `isa64.s` and `isa32.s` have x86 instructions of 64 bits and of 32 bits: one or more
  words for each opcode, prefix, and operand form, picked at random from those that both
  programs name. The same bytes are also read as 16-bit code.
- `isaarm.s` has the 32-bit Arm instructions of both sets, A32 and T32: one or two words
  for each form, picked at random from those that both programs name.
- `inline.cc` has C++ functions within functions, some with a name of the source only, and
  names with parameter packs, `decltype`, and the short forms of the standard library.
- `frame.s` has call frame instructions that a compiler seldom writes.
- `data.s` has data after code, for big-endian files of A64 and of 32-bit Arm.
- `two.c` has two functions, each in a section of its own in `two.o`.
- `wide.s` has moves with an absolute address, which takes eight bytes with `-M addr32` too, and
  an addend that a 32-bit file has no room for.
- `property.s` has the note of a 32-bit object that tells its properties, and `stack.s` one that
  tells the size of its stack.
- `kernel.s` and `kernel.ld` make a small kernel that starts at a low address and runs at a high
  one. `small.s` has the relocations that x86-64 and i386 share.

The files of the `other-code`, `other-big`, `other-arm`, and `other-isa` fixtures are for x86
of 64 and 32 bits, for big-endian A64, and for 32-bit Arm of both byte orders.
`sources/other.sh` built them from `lines.c` and the assembler files with the compilers in
the image of `tools/bcapture/binutils.Dockerfile`, which also has the programs of Debian's
binutils-multiarch that read them. It also built the files of the `other-inline` and
`other-bytes` fixtures: `inline.debug` has the debugging data alone, and `inline.bin` has the
bytes of the code without any headers. The suites of nm, size, strip, objcopy, addr2line,
elfedit, and readelf use the same results.

The `sources` in `lines.json` are older than the objects, because the reference warns
about a source file that is newer.

`no-links-lines` shows that `-WN` does not keep `-l` from the file that a debugging
link names. It limits the DWARF reports only.

No captured case holds these options:

- `--help`, `--version`, and `--info` print our own text. `tests/messages.rs` runs them.
- `-P` (`--private`) has no report for ELF files.
- `-WD` and `-WE` are not options of the pinned reference, which was built without
  debuginfod.
