# How the clean room works

Wonderland was developed in the Breenix repository up to commit
`e06739edccea6a7ce45b5af9dfafafaf80095038`, made on 2026-12-21.
[PROVENANCE.md](PROVENANCE.md) lists the Breenix pull requests behind each command and
crate. Work here follows the clean-room rule below. Most pull requests attest to it in
a checklist (see [CONTRIBUTING.md](CONTRIBUTING.md)). Some have no checklist, and a few
leave a box open and say why.

## The rule

Nobody may read the source of any program that Wonderland stands in for, in any version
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

## Where the rule was broken

A run of the original `gawk` printed GNU's library for editing files in place, and the
agent that saw it then wrote our version ([#94](https://github.com/ryanbreen/wonderland/pull/94)).
A search result showed a scrap of another project's source to the agent that wrote how
`cp`, `mv`, and `install` give a copy its attributes and permissions. Both pieces were
taken out and written again by agents that had seen neither that source nor the old code
([#246](https://github.com/ryanbreen/wonderland/pull/246) and
[#252](https://github.com/ryanbreen/wonderland/pull/252)). Other excerpts reached agents in
[#154](https://github.com/ryanbreen/wonderland/pull/154),
[#336](https://github.com/ryanbreen/wonderland/pull/336),
[#354](https://github.com/ryanbreen/wonderland/pull/354),
[#419](https://github.com/ryanbreen/wonderland/pull/419),
[#610](https://github.com/ryanbreen/wonderland/pull/610),
[#668](https://github.com/ryanbreen/wonderland/pull/668),
[#686](https://github.com/ryanbreen/wonderland/pull/686),
[#700](https://github.com/ryanbreen/wonderland/pull/700),
[#707](https://github.com/ryanbreen/wonderland/pull/707), and
[#714](https://github.com/ryanbreen/wonderland/pull/714), and each of those says what was seen.
There may be cases that we have not found.

Debian's `ssh-copy-id` is a shell script. When ours was finished and was compared with it
([#547](https://github.com/ryanbreen/wonderland/pull/547)), a checker ran the script once with the
shell's trace on, and saw many of its steps. Ours was written before that, without a look at the
script. The checker wrote no code, passed on none of what the trace showed, and works on `ssh-copy-id` no more.

## Translations

The translations of an original command are works of their translators, under that program's license. So:

- Nobody who works here opens, copies, or quotes them, neither the files nor what a command prints from them, and nothing that we
  publish contains any.
- When one of our commands runs, it may look its messages up in the catalogs that the user's system has installed.
- Our own translations, in `userland/languages`, are written from our own English messages, without a look at the original's.
- To see whether a catalog has a message, only a tool of ours is asked (`scripts/installed-catalogs.py`), which
  answers yes or no, and shows no message that is not ours. Whether a command says the same as the original in another
  language is asked in the same way (`scripts/compare-languages.py`).
- In the locales C, POSIX, and C.UTF-8, and in English, no catalog is opened.

When the translations were finished, a run of our commands in German showed the agent that wrote them about six
messages out of the original's catalogs. It has changed none of ours since because of them.

## Two functions that live outside

The function that turns the passphrase of an OpenSSH key into its secret, bcrypt_pbkdf, has
no published specification that is free of source code. It is a port of the original, so it is
not in this repository: [bcrypt-pbkdf](https://github.com/ryanbreen/bcrypt-pbkdf) is a
program of its own, and `ssh`, `ssh-keygen`, and `ssh-add` start it when a key needs it. The agents that work here read its
manual and never its source.

The same goes for yescrypt, the method of Debian's passwords. The published paper leaves out parts that a
hash needs, so [yescrypt-hash](https://github.com/ryanbreen/yescrypt-hash) is a port too, and
the commands that check or make a password start it.

What OpenSSH's own documents say about its key files, its agent, and its additions to the
protocol (PROTOCOL.key, PROTOCOL.agent, and PROTOCOL) was read by one agent, which answered
written questions about them. The agents that write `ssh`, `sshd`, `ssh-keygen`,
`ssh-agent`, `ssh-add`, `sftp-server`, `sftp`, and `scp` had those answers and not the documents. For shared
connections, lists of revoked keys, security keys, and tunnels there were no such answers, and those agents did not read the documents: what the commands know of
these forms comes from runs of Debian's programs, as [docs/file-formats.md](docs/file-formats.md) lists. Signatures of
files (`ssh-keygen -Y`) come from a published draft, draft-josefsson-sshsig-format. Debian's `ssh-copy-id` is a script.
The agents that write ours did not read it. A checker saw a part of it later, as told above.

`openssl` is written from the standards that its code names, their published vectors, the manual pages, and runs
of Debian's program. Two tables have words that are not in the standards or the manual pages: the
numbers and reasons that `errstr` shows (`userland/openssl/src/errors.txt`) were asked for one by one from
Debian's program, and the names that `list` shows (`userland/openssl/src/lists.txt`) are those that it prints.

## Black-box references

A reference program is used as a black box: it is run, and its output is recorded.

- **bcapture** (`tools/bcapture/`) runs the reference program on a command's cases and
  records what it wrote and how it exited. A reference comes from a Homebrew package
  or runs in a container built from one of the Dockerfiles in `tools/bcapture/`
  (`linux.Dockerfile`, `patch.Dockerfile`, `dump.Dockerfile`, `resizecons.Dockerfile`,
  `hugetop.Dockerfile`, and `getino.Dockerfile`), which install distribution packages and
  pin their base images by digest.
  `tools/bcapture/README.md` builds the local images from `resizecons.Dockerfile`,
  `hugetop.Dockerfile`, and `getino.Dockerfile`.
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
The suites' manifests hold 22,078 cases. bcapture records the 19,894 marked
`"source":"gnu"`, and the 2,184 marked `"source":"manual"` are written by hand.

The ORACLE files hold 21,386 rows, for 644 commands.

- 21,244 rows name a pinned reference program:
  - 21,243 by a container image's SHA-256 ID (`sha256:...`);
  - 1 by a Homebrew package.

  1,401 of these rows carry a `manual:` note: bcapture did not record the case, and
  the note says why. The other 19,843 name the reference without a note.
- 116 rows, in 13 commands, record our own build's output (`Breenix PROGRAM TARGET`),
  checked by decoding it with the reference that the row names after `decoded by`.
- 26 of 21,386 rows, in 10 commands (`bits`, `cal`, `colcrt`, `crond`, `dircolors`,
  `ed`, `funzip`, `unzip`, `vi`, and `zip`), name the reference `none`. They are
  Breenix-only cases with no reference golden, so their goldens are not a reference's
  output. 26 of 26 say why after `manual:`.

728 of 22,078 cases have no ORACLE row (728 of the 2,184 marked `manual`).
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
