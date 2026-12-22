# Wonderland

Wonderland began with a question: how deep does the rabbit hole go? How far can AI coding agents get rebuilding the GNU command-line tools in Rust, clean-room, as drop-in replacements? AI coding agents wrote the code here. What waits at the bottom is, I hope, a wonderland.

Wonderland is an offshoot of Breenix, my project to build a brand-new POSIX operating system from scratch. I wanted Breenix to have a userland of its own rather than BusyBox or something like it, and Wonderland grew out of that.

Wonderland is a portable, clean-room, GNU-compatible userland written in
Rust, licensed under MIT OR Apache-2.0. It is pre-release: there is no release yet.

Development happened in the Breenix repository, https://github.com/ryanbreen/breenix,
up to commit `e06739edccea6a7ce45b5af9dfafafaf80095038`, made on 2026-12-21. This
repository's first commit, with no earlier history, is that commit's tree at the
Wonderland paths except for `userland/Cargo.toml`, which keeps only Wonderland's
workspace members and tables: Breenix's eight members and its overlay tables stay in
Breenix.
[PROVENANCE.md](PROVENANCE.md) gives that comparison, which its script makes file by
file, and lists for each command and crate the Breenix commits and pull requests that
changed it.
[CLEAN-ROOM.md](CLEAN-ROOM.md) gives the clean-room rule Breenix publishes, with a link
to it; contributions here follow it too.

## What is here

- `userland/`: the Cargo workspace. Each top-level directory is a command package,
  `userland/crates/` holds the crates the commands share, and `userland/crates/bu` is
  `bu`, one program that holds the commands listed in `userland/core.tsv`.
- `userland/man/`: the `man` command, with the manual pages in `userland/man/pages/`.
- `libs/libvt/`: the terminal emulator library that breplay uses to play back
  terminal output.
- `tools/bcapture/`: captures a reference program's output for a command's suite.
- `tools/breplay/`: replays a suite against a build and compares the results.
- `docs/portable/`: notes and records for the hosts and for releases.
- `libs/libbreenix/`: a placeholder (see "Breenix" below).

## Build

Install [rustup](https://rustup.rs). It reads the compiler version from
`rust-toolchain.toml`. Then build `bu` and install a link for each command:

```sh
cargo build --manifest-path userland/Cargo.toml --release --locked -p bu
userland/target/release/bu --list
userland/target/release/bu --install DIR --symlink
```

Put DIR on your PATH to use the commands by name. `--hardlink` makes hard links
instead. A command is also a package with its own binary, so
`cargo build --manifest-path userland/Cargo.toml --release --locked -p sort` builds
one, and `--workspace` builds the 559 workspace members.

For a static Linux binary, add the musl target and link with the linker that comes
with Rust:

```sh
rustup target add x86_64-unknown-linux-musl
CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
  cargo build --manifest-path userland/Cargo.toml --release --locked -p bu \
  --target x86_64-unknown-linux-musl
```

## Test

A command keeps its cases in `userland/COMMAND/suite/manifest.json` and the expected
output of each case, its golden, in `userland/COMMAND/suite/golden/`. breplay runs the
cases against a build and compares the output with the goldens;
`tools/breplay/README.md` explains how. bcapture records a reference program's output
as goldens (`tools/bcapture/README.md`).

Some goldens are not a reference's output. A case's row in
`userland/COMMAND/suite/golden/ORACLE`, where it has one, says where its golden came
from and is the authority for that case. `scripts/check.py` counts the cases and the
rows by what they record:

<!-- goldens: written by `python3 scripts/check.py goldens --write` -->
The suites' manifests hold 5,650 cases. bcapture records the 4,764 marked
`"source":"gnu"`, and the 886 marked `"source":"manual"` are written by hand. The
ORACLE files hold 5,115 rows, for 479 commands: 5,021 name a pinned reference program
(296 of them with a `manual:` note, for a case bcapture did not record), 81 record our
own build's output checked by decoding it with the reference, and 13 name no reference
(`none`): Breenix-only cases with no reference golden. 570 of 5,650 cases have no
ORACLE row (570 of the 886 marked `manual`).
<!-- goldens: end -->

[CLEAN-ROOM.md](CLEAN-ROOM.md#black-box-references) breaks these counts down.

`python3 scripts/check.py` runs the repository's policy checks and its Python tests.
Run it locally before a merge.

## Breenix

Breenix consumes Wonderland at pinned commits. Builds for Breenix come from the
Breenix tree, which supplies the real `libs/libbreenix`. The copy here is a
placeholder: `scripts/check.py` requires each dependency on it to be gated to
`target_os = "breenix"`, so builds for other hosts do not compile it.

## Roadmap

The goal is for Wonderland to build itself with its own tools. It cannot yet:
[ROADMAP.md](ROADMAP.md) says what exists, what is missing, and how anyone will be able
to check the result.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [CLEAN-ROOM.md](CLEAN-ROOM.md). To report a
vulnerability, see [SECURITY.md](SECURITY.md).

## License

Licensed under either of the MIT License ([LICENSE-MIT](LICENSE-MIT)) or the Apache
License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE)), at your option.
[NOTICE](NOTICE) lists the third-party data in the repository and its terms.
