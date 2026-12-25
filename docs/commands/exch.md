<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/exch.1. Do not edit it by hand. -->

# exch

Swap two files' names in one step.

Compared with **util-linux 2.41.5**, the version in Debian 13, in all of its [9 test cases](../../userland/exch/suite).

[Where it works](#where-it-works) says how the systems differ.

## Usage

```
exch PATH1 PATH2
```

Exchange the files that PATH1 and PATH2 name, atomically: afterwards PATH1 names what PATH2 named and PATH2 names what PATH1 named. Either may be a directory, and they need not be the same kind of file. Both must exist, on the same filesystem. Nothing is copied.

## Options

- **`-h`**, **`--help`**\
  Show a summary of usage and exit.

- **`-V`**, **`--version`**\
  Show the version and exit.

## Exit status

0 when the names were exchanged, 1 otherwise.

## Where it works

Linux and Breenix use renameat2(2) with `RENAME_EXCHANGE`, macOS uses renamex\_np(2) with `RENAME_SWAP`. FreeBSD uses renameat2(2) with `AT_RENAME_EXCHANGE`, which needs a filesystem that has it. UFS does not, and there exch reports that the operation is not supported.

## Related

[mv(1)](mv.md), rename(2)

[Manual page](../../userland/man/pages/man1/exch.1) · [All commands](README.md)
