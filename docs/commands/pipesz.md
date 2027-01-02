<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/pipesz.1. Do not edit it by hand. -->

# pipesz

Set or report pipe buffer sizes.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [28 test cases](../../userland/pipesz/suite).

**Where it works:** Linux: yes · macOS: no · FreeBSD: no · Breenix: yes

> [!NOTE]
> **Limits:** Breenix allows at most 1 MiB without privilege, and refuses to shrink a buffer below the bytes it holds.

## Examples

Give the pipe between two commands a buffer of 1 MiB.

```
producer | pipesz -s 1M -- consumer
```

## Usage

```
pipesz [OPTION]... [--set SIZE] [--] [COMMAND [ARGUMENT]...]
pipesz [OPTION]... --get
```

Set the buffer of each named pipe or FIFO to at least SIZE bytes, then run COMMAND if one is given. With `--get`, print each buffer's size and the bytes waiting in it instead. Without `--file` or `--fd`, `--get` reads standard input and a set changes standard output.

## Options

- **`-g`**, **`--get`**\
  Print the name, size, and unread bytes of each buffer, separated by tabs.

- **`-s`**, **`--set SIZE`**\
  The size to set. K, M, and G (or KiB, MiB, and GiB) count 1024s; KB, MB, and GB count 1000s. The default is the limit in `/proc/sys/fs/pipe-max-size`. The kernel rounds the size up.

- **`-f`**, **`--file PATH`**; **`-n`**, **`--fd NUMBER`**\
  Act on a FIFO or pipe by path or by descriptor. Both repeat.

- **`-i`**, **`--stdin`**; **`-o`**, **`--stdout`**; **`-e`**, **`--stderr`**\
  Act on descriptor 0, 1, or 2.

- **`-c`**, **`--check`**\
  Stop at the first failure, without running COMMAND.

- **`-q`**, **`--quiet`**\
  Do not warn about failures that do not stop pipesz.

- **`-v`**, **`--verbose`**\
  With `--get`, print a header line; otherwise report each size set.

## Related

pipe(7), fcntl(2)

[Manual page](../../userland/man/pages/man1/pipesz.1) · [All commands](README.md)
