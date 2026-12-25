<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/stdbuf.1. Do not edit it by hand. -->

# stdbuf

Run a command with other buffers for its standard streams.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [4 test cases](../../userland/stdbuf/suite).

> [!NOTE]
> See [Limits](#limits) for what is missing or different.

**On this page:** [Examples](#examples) · [Usage](#usage) · [Options](#options) · [Limits](#limits) · [Exit status](#exit-status) · [Systems](#systems) · [Related](#related)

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

## Limits

Nothing changes, and no warning says so on Linux, for a program that is linked statically, that sets its own buffers, as tee does, that uses none, as cat does, or that is set-user-ID for another user. The original has the same limits.

The library is a file in memory, which COMMAND holds open as descriptor 900, or the next free one. It is there only while COMMAND runs and keeps the descriptor. A program that is started after that, or by another user, or in another PID namespace, runs without the settings, and the system's loader says on standard error that it cannot open the library. Where `/proc` is not mounted, stdbuf works as on macOS.

## Exit status

That of COMMAND, 125 if stdbuf fails, 126 if COMMAND cannot be run, and 127 if it is not found.

## Systems

On Linux, for AArch64 and x86-64, stdbuf works with any program that is linked with a shared C library. On Breenix, macOS, and FreeBSD, and on other processors, only a program that reads the three variables obeys them: Wonderland's own programs that buffer their standard streams, and those that use Breenix's C library. There stdbuf runs any other COMMAND after a warning on standard error, because the programs that it starts may obey the variables, as those of a shell do.

## Related

[env(1)](env.md), [nohup(1)](nohup.md), setvbuf(3)

[Manual page](../../userland/man/pages/man1/stdbuf.1) · [All commands](README.md)
