# Roadmap

The goal is for Wonderland to build itself with its own tools, starting from one
published compiler binary that anyone can check.

It cannot do that today. Wonderland is written in Rust, and the stock Rust compiler
builds it, with LLVM generating the machine code. This page says what exists, what is
missing, and how to tell when each stage is done. It is a direction, not a schedule.

## Where the compiler chain is today

Breenix has a compiler chain of its own, written in Rust, for x86-64 and ARM64. It
lives in the Breenix repository, in
[`toolchain/`](https://github.com/ryanbreen/breenix/tree/main/toolchain),
under Breenix's license, GPL-2.0-only. None of it is in this repository yet.

| Tool | What it does | What it does not do |
|---|---|---|
| `bas` | Assembles, and can assemble the Breenix kernel's entry code | Do so in the kernel's default build, where it is still an option |
| `bld` | Links static executables and relocatable objects | Shared libraries, position-independent executables, or Rust programs for Linux |
| `bcc` | Compiles C11 and C17, with [listed gaps](https://github.com/ryanbreen/breenix/blob/4d9c9730ebd4c2b20272523a70ba2f10139f2054/toolchain/docs/c11-coverage.md) | Compile Rust, or build ordinary Linux programs |
| `bmake` | Runs makefiles: POSIX make plus some GNU features | |
| `bar`, `bnm` | Write archives and list symbols | Add much here: Wonderland already has `ar` and `nm` |

So the chain can assemble, link, and build C on Breenix. It cannot compile Wonderland,
because `bcc` compiles C and Wonderland is Rust.

One result points the way. Breenix also runs builds of `rustc` and Cargo, and in
November 2026, on both architectures, they rebuilt these tools, linked by `bld`, into
the same bytes as the build made on a Mac
([the suite](https://github.com/ryanbreen/breenix/blob/4d9c9730ebd4c2b20272523a70ba2f10139f2054/docs/suites/self-host.json)).
That `rustc` is a port of the upstream compiler and still uses LLVM, so this shows
repeatable builds, not a compiler of our own.

**Not built yet:** our own code generator for `rustc`, a `rustc` that rebuilds itself on
Breenix, a bootstrap compiler, and the script that would check one.

## The stages

Each stage has a finish line that someone else can check.

1. **Repeatable builds.** Two people on different machines build every command from the same
   commit, for the same target, with the same recipe, and get the SHA-256 committed
   here.
   *Today:* no program holds a path of the machine that built it, and `scripts/install.sh`
   fails if one does. For ARM64, two builds in the [container](container/Dockerfile) gave the
   same bytes for all 649 programs, and so did two folders on one Mac for 647 of them, and
   for x86-64 too. The other two, `screen` and `tmux`, contain `libs/libvt`, which lies outside
   the workspace `userland/`, so Cargo makes its whole path a part of the names of its symbols.
   A Mac and the Linux container give other bytes for every program, because Cargo does the same with
   the kind of system that the compiler runs on. So the container is the recipe. Two different
   computers are untested, and there is no checksum here yet.
2. **The tools live here.** The assembler, linker, make, and C compiler build from this
   repository, under its license and its clean-room rule, and pass their suites on
   Linux.
   *Today:* they compile for Linux. Passing their suites there is still to do. They are
   under Breenix's license, so their author has to give them Wonderland's when they move.
3. **Wonderland links itself.** Every command for Linux, linked by our linker and no other,
   passes its suite on x86-64 and ARM64.
   *Today:* `bld` cannot link a Rust program for Linux. The first gaps are known, among
   them a form of thread-local storage that Rust's Linux library uses.
4. **Our own code generator.** Every command, with the Rust library inside it, is compiled with
   our code generator in place of LLVM and passes its suite on both architectures.
   *Today:* not started. This is the largest piece.
5. **The compiler builds itself.** `rustc` with our code generator and linker compiles
   its own source, and the result passes the bootstrap rule below,
   including the check with an outside compiler.
   *Today:* not started.

Even at stage 5, not everything is ours. The front end of `rustc` and the crates it
depends on, Rust's standard library, Cargo, and the musl C library inside the static
Linux binaries are other projects' work under their own licenses.
[CLEAN-ROOM.md](CLEAN-ROOM.md) describes Wonderland's code, not theirs.

## The bootstrap rule

A compiler that compiles itself needs a first binary to start from. Nobody should have
to take that binary on faith, so the rule is:

- **Published** is the compiler binary we release.
- **Stage 1** is what the published compiler makes from the compiler's source.
- **Stage 2** is what stage 1 makes from the same source.

All three must be identical, bit for bit, for a named target, source commit, and build
recipe. If the bootstrap has more than one file, the rule covers every file.

The checksum is committed in this repository. The binary is a release asset unless it is
small enough for git, which keeps every version forever.

### Checking it yourself

This is the comparison to run once a bootstrap exists. `build-compiler` stands for the
build recipe, which is **not written yet**: it takes a compiler and an output file, and
builds the source at the named commit.

```sh
sha256sum -c SHA256SUMS                 # the download matches the committed checksum
./build-compiler ./published ./stage1   # the published compiler builds the source
./build-compiler ./stage1 ./stage2      # stage 1 builds the same source
cmp published stage1 && cmp stage1 stage2 && echo identical
```

### What a match proves

A match proves that the published binary reproduces itself from that source, with that
recipe. Anyone can repeat the test without trusting our build machine.

It does not prove that the binary is honest. In his Turing Award lecture,
["Reflections on Trusting Trust"](https://doi.org/10.1145/358198.358210) (1984), Ken
Thompson showed that a compiler binary can carry a backdoor that appears nowhere in its
source. It recognizes its own source and puts the tampering back each time, so all three
files still match, and reading every line of the source would not reveal it. This applies
to every compiler, including the one you use now, and it is worth asking about any project
that ships one. Nor does a match prove that the source is free of bugs, and a backdoor
written openly in the source would pass too.

So the rule has a second half, David A. Wheeler's
[diverse double-compiling](https://dwheeler.com/trusting-trust/). Build the same source
with a compiler obtained independently, then use the result to build the source again:

```sh
./build-compiler ./independent ./other1   # expected to differ from the published binary
./build-compiler ./other1 ./other2        # expected to match it
cmp published other2 && echo identical
```

The outside compiler's own output, `other1`, is never what is compared. It is our
compiler with different bytes but the same behavior, so when it runs, it applies our code
generator's rules to the same source and should write the same bytes. That needs a
deterministic compiler. A mismatch calls for an investigation: the cause can be a bug or
something that varies between runs, not only tampering.

A match here shows that the binary corresponds to its source, unless the independent
compiler carries the same tampering, or the machine running the comparison is itself
tampered with. The more independent that compiler is, the stronger
the result. The official `rustc` is only partly independent, because ours would share its
front end. The check therefore requires a compiler that this project has never contributed
to and that shares no code with ours. One candidate to investigate is
[mrustc](https://github.com/thepowersgang/mrustc), which describes itself as an
alternative Rust compiler, written in C++. Whether it can build our compiler is untested.

## Also under way

- **Option coverage.** [`tools/breplay/options.tsv`](tools/breplay/options.tsv) lists the
  options that count for each command, and the [breplay README](tools/breplay/README.md)
  explains how suites earn coverage.
- **Shell batteries.** Scripts of about a hundred steps drive many commands together and
  compare each step with the reference. The
  [batteries README](userland/batteries/README.md) lists them.
