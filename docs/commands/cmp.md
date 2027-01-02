<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/cmp.1. Do not edit it by hand. -->

# cmp

Locate byte differences between two streams.

Compared with **GNU Diffutils 3.10**, the version in Debian 13, in all of its [43 test cases](../../userland/cmp/suite).

## Examples

Compare the first 512 bytes of two files.

```sh
cmp -n 512 first second
```

## Usage

```
cmp [OPTION]... FILE1 [FILE2 [SKIP1 [SKIP2]]]
```

Read standard input for a dash or absent second file. Normally report the first differing position. Status is zero for equality, one for differences, and two for an error. A file or directory that opens equals itself unread.

## Options

- **`-b`**, **`-c`**, **`-l`**\
  Include character representations with `-b` or `-c`. List every difference with octal byte values using `-l`.

- **`-i N[:M]`**, **`-n COUNT`**\
  Skip a common prefix length or different lengths on the two sides. Limit the comparison to COUNT bytes. The largest of several skips counts, and one number skips as much of the second file as of the first. No more than the skipped bytes and COUNT bytes are read from each side, so the rest of standard input is left for the next command. Each number is at most 9223372036854775807. It is octal if it starts with 0, hexadecimal after 0x, and binary after 0b. It can end with one of the units k or K, M, G, T, P, and E, which are powers of 1024. With a B or a D after them (kB, MD, and so on) they are powers of 1000. A unit alone stands for one of them.

- **`-s`**, **`--quiet`**, **`--silent`**\
  Use the exit status alone. Do not combine with a detailed listing. A file that cannot be opened is not reported either, but a directory or a read error is.

## Notes

Two names for one file are equal without a read, when the comparison starts at the same place in both. With `-s`, two regular files are unequal without a read when their sizes differ, unless a skip or COUNT ends the comparison before the end of both. Standard input can be both operands, and then equals itself unread. Different skips make that an error for a file, which has no two places to read from.

When standard output is `/dev/null`, cmp stops at the first difference, as GNU cmp does, also with `-l`.

## Related

[diff(1)](diff.md)

[Manual page](../../userland/man/pages/man1/cmp.1) · [All commands](README.md)
