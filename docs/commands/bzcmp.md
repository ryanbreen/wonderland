<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bzcmp.1. Do not edit it by hand. -->

# bzcmp

Compare the bytes of bzip2 files.

Compared with **bzip2 1.0.8**, the version in Debian 13, in all of its [13 test cases](../../userland/bzcmp/suite).

## Examples

Tell by the exit status alone whether two files have the same contents.

```sh
bzcmp -s old.bz2 new
```

## Usage

```
bzcmp [OPTION]... FILE [FILE]
```

With one operand, compare a bzip2 file and the plain file named without its suffix. The suffixes are `.bz2` and `.bz`, and `.tbz2` and `.tbz`, which stand for `.tar`. A name without one of them selects the plain file, and `.bz2` is added to find the bzip2 file.

With two operands, expand each one that has such a suffix or holds bzip2 data, and run `cmp` on the results. Use a dash to read standard input.

The comparison runs on pipes. Messages from cmp can name a pipe or standard input instead of the original file. File names are data. No shell sees them, and no temporary file is written.

## Options

Options go to cmp and may follow operands. Use `--` to end option processing.

- **`-s`**\
  Print nothing. The exit status gives the result.

- **`-l`**\
  List each byte that differs.

- **`-n N`**, **`-i N`**\
  Compare at most N bytes, or skip the first N bytes of both inputs.

- **`-v`**, **`--version`**, **`--help`**\
  Show the version or a summary, then exit.

## Exit status

Return 0 for equal inputs, 1 for differences, or 2 for trouble. A missing file or a wrong number of operands is described on standard output with status 1, as in bzip2 1.0.8. There is one exception. When the only operand is a bzip2 file and its plain file is missing, cmp reports that file on standard error with status 2. Damaged data gives status 2.

## Related

[bzdiff(1)](bzdiff.md), [bzip2(1)](bzip2.md), [cmp(1)](cmp.md), [zcmp(1)](zcmp.md)

[Manual page](../../userland/man/pages/man1/bzcmp.1) · [All commands](README.md)
