# vi's cases

Capture with `bcapture --linux` and the PTY driver that
[bcapture's guide](../../../tools/bcapture/README.md) describes. VIMINIT selects Vim's
multi-level undo for the reference. Each case ends with a command line, which gives the
cursor a known place.

[`../tests/keys.tsv`](../tests/keys.tsv) holds thousands of commands with what Vim leaves:
the text, the cursor, and the register. `cargo test -p vi` compares them all.
[`../tests/keys.py`](../tests/keys.py) records them, and its `--all` option records every
combination of operator, motion, count, and place.
[`../tests/typed.tsv`](../tests/typed.tsv) has the cases with texts of their own, among them
patterns, :s, :g, :sort, mappings, macros, gq, and the marks that a command leaves. keys.py
lists the few commands that vi answers differently on purpose, and vi's manual page names them.

These cases have expectations that Vim did not give:

- `recover-edit` recovers an insertion that `:preserve` saved. vi and Vim keep such edits
  in formats of their own, so vi's file cannot be compared.
- `hangup` and `term` send a signal. Vim leaves the terminal in its editing mode, and vi
  restores the mode it found. The screen, the mode while it runs, and the status are Vim's.

vi keeps an automatic copy of a file on its first change, and again each second that has
changes. It writes a fresh copy on `:preserve` and on a signal that ends it, and removes the
copy when it leaves normally. A copy holds the exact bytes and the full path.

## Other tests

`sh userland/vi/tests/recovery.sh` runs on macOS from the root of the checkout, after a
debug build of ex. It covers the startup files and recovery.

`full-disk.sh`, `interrupt.sh`, and `shell.sh` run in a Linux container. Build vi and the PTY
driver for it, and give each script a fresh `/work`, for example:

```sh
bin="$PWD/userland/target/aarch64-unknown-linux-musl/debug"
nice -n 15 docker run --rm --network none --read-only --tmpfs /work:size=4096 \
  -v "$bin/vi:/editor:ro" -v "$bin/examples/bcapture-pty:/pty:ro" \
  -v "$PWD/userland/vi/tests/full-disk.sh:/case:ro" debian:trixie-slim /bin/sh /case
```

Leave out `size=4096` for the other two. `full-disk.sh` needs a disk of one page.
