<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bzip2recover.1. Do not edit it by hand. -->

# bzip2recover

Save the blocks of a damaged bzip2 file.

Compared with **bzip2 1.0.8**, the version in Debian 13, in all of its [12 test cases](../../userland/bzip2recover/suite).

## Examples

Save each block of a damaged file in a file of its own.

```sh
bzip2recover damaged.bz2
```

See which of them are sound.

```sh
bzip2 -t rec*damaged.bz2
```

Remove those that are not, and join the text of the others.

```sh
bzip2 -dc rec*damaged.bz2 > recovered
```

## Usage

```
bzip2recover FILE
```

A bzip2 file is a series of blocks that expand independently, each with a checksum of its own. Find the blocks of FILE by their marks and write each one to a file of its own, which bzip2 can test and expand by itself.

Block 1 of file.bz2 goes to rec00001file.bz2, block 2 to rec00002file.bz2, and so on, in the directory of FILE. The names sort in the order of the blocks. The suffix `.bz2` is added if FILE does not have it. Only the owner can read the new files, and an existing file is never replaced. A block that the end of the file cuts off is reported and not written.

FILE stays in place. A file with one block has nothing to recover if that block is damaged.

## Options

A single argument of `--help` or `--version` shows a summary or the version. Put ./ before a file with such a name.

## Exit status

Return 0 if every complete block was written. Return 1 if no block was found, a file could not be read or written, or the number of operands is not one.

## Related

[bzip2(1)](bzip2.md)

[Manual page](../../userland/man/pages/man1/bzip2recover.1) · [All commands](README.md)
