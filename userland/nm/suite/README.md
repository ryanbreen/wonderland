# nm fixtures

The Linux image and binutils version are recorded in `golden/ORACLE`. The
[README of objdump's suite](../../objdump/suite/README.md) says how the inputs were built.

No captured case holds these options:

- `--help` and `--version` print our own text. `tests/messages.rs` runs them.
- `--plugin` loads a shared object into the reference. nm has no plugins.
- `--inlines` is not an option of the pinned reference's nm.
