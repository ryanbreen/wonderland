<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/stdbuf.1. Do not edit it by hand. -->

# stdbuf

Run a command with other buffers for its standard streams.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [4 test cases](../../userland/stdbuf/suite).

**Where it works:** Linux: yes · macOS: only for Wonderland's commands · FreeBSD: only for Wonderland's commands · Breenix: yes

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Exit status](#exit-status) · [Systems](#systems) · [Limits](#limits) · [Files](#files) · [Related](#related)

## Examples

Show each match at once, though grep writes to a pipe:

```sh
tail -f access.log | stdbuf -oL grep 404 | cut -d ' ' -f 1
```

Read one line, and leave the others for the next command:

```sh
sort names.txt | (stdbuf -i0 sed 1q; wc -l)
```

## Usage

```
stdbuf [-i MODE] [-o MODE] [-e MODE] COMMAND [ARG]...
```

A program that writes to a pipe or a file usually collects its output, and writes a few thousand bytes at a time. stdbuf runs COMMAND so that it writes sooner, or later. Name at least one stream.

The programs that COMMAND starts get the same settings, through the environment variables `_STDBUF_I`, `_STDBUF_O`, and `_STDBUF_E`. On Linux, `LD_PRELOAD` also names a small library that carries them out, after any libraries that it already names.

## Options

- **`-i`**, **`--input=MODE`**\
  Set the buffer of standard input.

- **`-o`**, **`--output=MODE`**\
  Set the buffer of standard output.

- **`-e`**, **`--error=MODE`**\
  Set the buffer of standard error.

- **`--help`**\
  Show the help and exit.

- **`--version`**\
  Show the version and exit.

MODE is one of these:

- **`0`**\
  No buffer: each read and write happens at once.

- **`L`**\
  Write at the end of each line. Input refuses this.

- **`SIZE`**\
  Use a buffer of this many bytes. A size can have a unit: K, M, G, T, P, E, Z, Y, R, and Q are powers of 1024, as KiB and so on are, and KB and so on are powers of 1000.

## Exit status

That of COMMAND, 125 if stdbuf fails, 126 if COMMAND cannot be run, and 127 if it is not found.

## Systems

On Linux, for AArch64 and x86-64, stdbuf works with any program that is linked with a shared C library. On Breenix, macOS, and FreeBSD, and on other processors, only a program that reads the three variables obeys them: Wonderland's own programs that buffer their standard streams, and those that use Breenix's C library. There stdbuf runs any other COMMAND after a warning on standard error, because the programs that it starts may obey the variables, as those of a shell do.

## Limits

Nothing changes, and no warning says so on Linux, for a program that is linked statically, that sets its own buffers, as tee does, that uses none, as cat does, or that is set-user-ID for another user. The original has the same limits.

stdbuf writes the library to the home folder, and the original has it installed. Programs that COMMAND starts as another user cannot read it there. They run without the settings, and the system's loader says so on standard error.

The library stays in memory instead when HOME is not set, when anybody but you and root can write to the home folder or one above it, when programs cannot run from there, or when its path has a space, a colon, or a dollar sign. COMMAND and the programs that it starts then hold it open as descriptor 900, or the next free one. One that closes the descriptor, as Python does for the programs that it starts, leaves those without the settings, and the loader says so. Where `/proc` is not mounted either, stdbuf works as on macOS.

## Files

- **`~/.cache/wonderland/libstdbuf-*.so`**\
  The library, on Linux. stdbuf makes it when it is not there.

## Related

[env(1)](env.md), [nohup(1)](nohup.md), setvbuf(3)

[Manual page](../../userland/man/pages/man1/stdbuf.1) · [All commands](README.md)
