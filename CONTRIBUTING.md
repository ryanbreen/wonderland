# Contributing to Wonderland

Fork away, and do what you like with it, but it's hard to imagine a world in which I would
accept code contributions: it's easier to write the code than to find a stopping point to
review and merge it. What I would love is
[bug reports](https://github.com/ryanbreen/wonderland/issues/new), in any format, just
without the original program's source. To report a vulnerability, see
[SECURITY.md](SECURITY.md).

The rest of this page is the conventions that this repository's own work follows. They
should be useful to a fork too.

## Pull requests

This repository's own pull requests merge with merge commits. Before opening one, run

```sh
python3 scripts/check.py
```

which runs the policy checks and the Python tests. It needs Git, Python 3.11 or later, and
the Rust toolchain that `rust-toolchain.toml` names, because some of the tests build
commands with Cargo. [rustup](https://rustup.rs) installs that toolchain the first time
Cargo runs here. On Linux, add the target for
[static programs](README.md#one-command) too. The `python3` in Apple's developer tools is
too old. The checks do not
replay the suites of the commands: [the README](README.md#run-the-tests) says how to run
one suite, and all of them.

Build the commands that you changed, each with `-p`: without a name, `cargo build` stops with an error.
`--workspace` is for a change that reaches nearly all of them, such as one in `bu-sys`.

## Conventions

Each command follows the conventions checklist:

- the first line of `--version` is `NAME (Wonderland) VERSION`, but for
  [`jq`](docs/userland-versions.md#the-commands-that-do-not-print-their-own-version);
- `--help`, and a manual page in `userland/man/pages`;
- a row in `tools/breplay/options.tsv`, and a line in `userland/core.tsv`, with any second
  name in `userland/names.tsv`;
- a suite with cases for the options in daily use, captured from the reference
  with bcapture;
- `cmd: message` diagnostics and the documented exit statuses; where the reference
  writes a diagnostic in another form, the command keeps the reference's bytes, as
  its suite's goldens record them, and the suite's README names the exception (for
  example, getsubids's bare `Error fetching ranges`);
- unsafe code only in `bu-sys`, each block with a `// SAFETY:` comment
  ([an audit](docs/UNSAFE.md) records what that code relied on);
- `license = "MIT OR Apache-2.0"` in the package's `Cargo.toml`;
- the portable backend in `bu-sys` for anything the host provides.

Versions are raised by the maintainers' bump (`scripts/bump-versions.py`), not by
hand.

The goal is for every command to match the version in the current Debian stable, which is
Debian 13 (trixie) today, and to follow it as it updates. So capture from Debian stable's
package. Where no package has the command, name the source you used, and why, in an `absent`
line of `scripts/reference-projects.tsv`.

After a capture, run `python3 scripts/reference-versions.py`. It rewrites
[docs/compatibility.md](docs/compatibility.md) and `docs/compatibility.tsv`, which name the
version of the original that each command was really compared with, beside Debian stable's.
What the captures cannot say is in `scripts/reference-projects.tsv`. When Debian stable
updates, `python3 scripts/reference-versions.py stable` reads its versions again, with
Docker, and the table then shows which commands to capture again.

A pull request that changes what a command does also updates its manual page: the options, an
example, and what is missing, under LIMITS. Then `python3 scripts/command-pages.py NAME` makes
the command's page in [docs/commands](docs/commands/README.md) again from it, and without a
name the script makes all of them. Nobody edits those pages by hand.
`python3 scripts/completions.py` brings the new options to the Tab key of bash and psh. Correct
[README.md](README.md) too, wherever it speaks of the command.

## Commit messages

The maintainers' own commits say what a running Breenix system needs, in two lines above the
`Co-Authored-By:` and `Signed-off-by:` lines. If you are not a maintainer, leave them out:

- `Kernel-sync: no`, always, because no kernel is built from this repository;
- `Programs-sync: 3 (cpio, tar, unzip)`, or `Programs-sync: none`, or
  `Programs-sync: all, REASON`, where the diff shows the reason.

A program needs syncing when its built bytes change, so count each one that links a
changed library, not the files edited. Past about ten names, give the count and the
library or toolchain that causes it. Do not guess the count:
`cargo tree --manifest-path userland/Cargo.toml --workspace --target all --invert CRATE`
lists the commands that can link a changed crate, without a build. The pull request
description and the merge commit carry the two lines with the totals for the whole
pull request.

## Developer Certificate of Origin

Each commit carries a `Signed-off-by:` line (`git commit -s`), which certifies the
Developer Certificate of Origin 1.1 (https://developercertificate.org/). Inbound
contributions are licensed under the same terms as the repository, as section 5 of the
Apache License, Version 2.0, provides.

## Clean room

Read [CLEAN-ROOM.md](CLEAN-ROOM.md) before you start. Nobody may read the source of any
program that Wonderland stands in for. The pull request template asks the author to
attest that they:

- did not read the source of any program that Wonderland stands in for;
- did not read, fetch, quote, copy, or adapt implementation source from another
  operating system, a copyleft emulator, or another C library (the rule names Linux,
  BSD, illumos, QEMU, glibc, musl, newlib, and bionic), including mirrors, vendored
  copies, and source excerpts in secondary material;
- treated BusyBox and the original programs as black boxes, observed through their
  public interfaces;
- worked from the sources the rule allows, which CLEAN-ROOM.md lists;
- added no third-party crate to any command.

## Breenix build check

A change to `bu-sys` or to any code behind `cfg(target_os = "breenix")` also carries a
Breenix build check before merge, because the real `libs/libbreenix` lives in the
Breenix repository and a build here cannot compile that code. Commit the change, and with
a Breenix checkout beside this one, build the programs it reaches:

```sh
python3 ../breenix/scripts/lanes.py run --task 'Breenix build of losetup' \
    --commit origin/main --wonderland "$PWD" -- sh -c '
        userspace/programs/build.sh --arch aarch64 -p losetup'
```

Build with `--arch x86_64` too only when the change has code for one processor.

A change that uses something new in Breenix's kernel or in `libbreenix` also names the
Breenix commit that added it, in `libs/libbreenix/Cargo.toml`.
