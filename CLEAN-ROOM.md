# How the clean room works

Wonderland was developed in the Breenix repository up to commit
`e06739edccea6a7ce45b5af9dfafafaf80095038`, made on 2026-12-21.
[PROVENANCE.md](PROVENANCE.md) lists the Breenix pull requests behind each command and
crate. Contributions here follow the clean-room rule below, and each pull request
attests to it (see [CONTRIBUTING.md](CONTRIBUTING.md)).

## The rule

Nobody reads the source of any program that Wonderland stands in for, in any version
and from any project: not GNU Coreutils, tar, grep, Bash, or curl, and not any other
package in the [tables of the README](README.md#every-command).

The rest of the rule is the one Breenix publishes in its research skill,
[`.claude/skills/os-research/SKILL.md`](https://github.com/ryanbreen/breenix/blob/e06739edccea6a7ce45b5af9dfafafaf80095038/.claude/skills/os-research/SKILL.md),
which Breenix's
[AGENTS.md](https://github.com/ryanbreen/breenix/blob/e06739edccea6a7ce45b5af9dfafafaf80095038/AGENTS.md)
and
[CLAUDE.md](https://github.com/ryanbreen/breenix/blob/e06739edccea6a7ce45b5af9dfafafaf80095038/CLAUDE.md)
link from the line "Follow the clean-room OS research rule". The links are to those
files at the commit above.

It also forbids reading, fetching, quoting, copying, or adapting implementation
source from another operating system, a copyleft emulator, or another C library, and
names Linux, BSD, illumos, QEMU, glibc, musl, newlib, and bionic among them. It treats
BusyBox as a black box too, tells the reader to skip mirrors, vendored copies, and
source excerpts in secondary material, and applies when debugging as well.

What it allows, summarized from its "Research sources" section:

- standards and specifications, such as ISO C, POSIX, published ABIs, and protocol
  specifications, for interface contracts;
- processor manuals, device datasheets, and other hardware documentation;
- man pages, for documented inputs, results, and errors; Linux syscall numbers and
  structure layouts are interface facts that may come from published ABI headers or
  kernel documentation, limited to those published facts;
- published papers, to compare designs;
- other systems as black boxes, through their public interfaces, recording the system
  version, inputs, and conditions of each observation.

It also keeps some permissively licensed references available, which in its own words
"include nouveau's MIT-licensed files, permissively licensed
material from Mesa, envytools, LLVM, virglrenderer, libepoxy, and ANGLE, NVIDIA's
open headers, and the rust-lang libc crate's ABI bindings", and asks that the license
of the specific material be checked. NVIDIA's proprietary driver and firmware dumps
are outside that allowance.

## Black-box references

A reference program is used as a black box: it is run, and its output is recorded.

- **bcapture** (`tools/bcapture/`) runs the reference program on a command's cases and
  records what it wrote and how it exited. A reference comes from a Homebrew package
  or runs in a container built from one of the Dockerfiles in `tools/bcapture/`
  (`linux.Dockerfile`, `patch.Dockerfile`, `dump.Dockerfile`, `cal.Dockerfile`,
  `resizecons.Dockerfile`, `hugetop.Dockerfile`, and `getino.Dockerfile`), which
  install distribution packages. `linux.Dockerfile`, `patch.Dockerfile`,
  `dump.Dockerfile`, `resizecons.Dockerfile`, `hugetop.Dockerfile`, and
  `getino.Dockerfile` pin their base images by digest; `cal.Dockerfile` names
  `fedora:43` by tag.
  `tools/bcapture/README.md` builds the local images from `cal.Dockerfile`,
  `resizecons.Dockerfile`, `hugetop.Dockerfile`, and `getino.Dockerfile`.
  `patch.Dockerfile` and `dump.Dockerfile` made captures that Debian 13's have
  replaced, so no row names their images now.
  `userland/COREUTILS-REFERENCE` names the coreutils release the coreutils captures
  use.
- **The suites** are each command's cases, in `userland/COMMAND/suite/manifest.json`,
  and their expected output, the goldens, in `userland/COMMAND/suite/golden/`
  (`CASE.out`, `CASE.err`, and `CASE.status`).
- **The ORACLE records** are `userland/COMMAND/suite/golden/ORACLE`: rows that give a
  case ID, the reference the row names, and the reference's version, some with a note.
  A case's row, where it has one, is the authority on where that case's golden came
  from.
- **breplay** (`tools/breplay/`) replays a suite against our build and compares its
  output with the goldens.

Some goldens are not a reference's output. `scripts/check.py` counts the cases and the
ORACLE rows by what they record, and fails when this text no longer matches them:

<!-- goldens: written by `python3 scripts/check.py goldens --write` -->
The suites' manifests hold 13,767 cases. bcapture records the 12,684 marked
`"source":"gnu"`, and the 1,083 marked `"source":"manual"` are written by hand.

The ORACLE files hold 13,196 rows, for 580 commands.

- 13,079 rows name a pinned reference program:
  - 13,069 by a container image's SHA-256 ID (`sha256:...`);
  - 9 by a local image tag (`breenix-p2c-util`);
  - 1 by a Homebrew package.

  436 of these rows carry a `manual:` note: bcapture did not record the case, and the
  note says why. The other 12,643 name the reference without a note.
- 101 rows, in 13 commands, record our own build's output (`Breenix PROGRAM TARGET`),
  checked by decoding it with the reference that the row names after `decoded by`.
- 16 of 13,196 rows, in 8 commands (`colcrt`, `crond`, `dircolors`, `ed`, `funzip`,
  `unzip`, `vi`, and `zip`), name the reference `none`. They are Breenix-only cases
  with no reference golden, so their goldens are not a reference's output. 16 of 16
  say why after `manual:`.

610 of 13,767 cases have no ORACLE row (1 of the 12,684 marked `gnu` and 609 of the
1,083 marked `manual`).
<!-- goldens: end -->

## Rules for the code

- Rust's standard library first, and no third-party crates in any command.
  `scripts/check.py` refuses a registry package in `userland/Cargo.lock`.
- Each constant and layout names its source.
- Unsafe code only in `userland/crates/bu-sys`, with a `// SAFETY:` comment on each
  block. `scripts/check.py` refuses unsafe code in the `src/` files of the other
  packages under `userland/` and `libs/`.

## Test data from outside sources

Outside sources supply data only, not harness code. Text from specifications,
manuals, CVE records, and bug reports is retyped in our own words with a citation.
Cases built from security advisories state the safe outcome by hand rather than
capturing a reference that may share the flaw; `tests/outside/README.md` describes
them, and `tests/outside/SOURCES.tsv` maps each case to its advisory.
