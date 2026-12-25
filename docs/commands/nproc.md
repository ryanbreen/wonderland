<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nproc.1. Do not edit it by hand. -->

# nproc

Count processors available to a command.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [6 test cases](../../userland/nproc/suite).

## Examples

Print the number of processors less one.

```sh
nproc --ignore=1
```

## Usage

```
nproc [--all] [--ignore=N]
```

Count processors available to this process. `OMP_NUM_THREADS` overrides the initial count and `OMP_THREAD_LIMIT` caps it.

## Options

- **`--all`**\
  Use the installed count without process limits.

- **`--ignore=N`**\
  Subtract a nonnegative integer after selecting the count. The answer stays at least one.

## Related

[lscpu(1)](lscpu.md), [taskset(1)](taskset.md)

[Manual page](../../userland/man/pages/man1/nproc.1) · [All commands](README.md)
