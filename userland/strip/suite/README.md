# strip fixtures

The Linux image and binutils version are recorded in `golden/ORACLE`. The
[README of objdump's suite](../../objdump/suite/README.md) says how the inputs were built.

No captured case holds these options:

- `--help`, `--version`, and `--info` print our own text. `tests/messages.rs` runs them.
- `--plugin` loads a shared object into the reference. strip has no plugins.
- `--merge-notes` is accepted, but the notes are not merged.

The `failure` case strips a symbol that a relocation needs, in place. Its tree is the
unchanged input. The `mixed` case edits an archive in place that has a member of text.
The reference reports the member, keeps its bytes, replaces the archive, and succeeds.

The cases whose names start with `other` read files of other machines: x86 of 64 and 32
bits, and big-endian A64. The README of objdump's suite tells how they were built. The
archive of `other-index` has one small object. ar writes an index with offsets of 64 bits only for
archives of 4 GiB, so a script gave it one.
