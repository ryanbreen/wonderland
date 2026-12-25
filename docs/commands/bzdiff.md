<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bzdiff.1. Do not edit it by hand. -->

# bzdiff

Show line differences between bzip2 files.

Compared with **bzip2 1.0.8**, the version in Debian 13, in all of its [20 test cases](../../userland/bzdiff/suite).

## Examples

Show what changed between two compressed files.

```sh
bzdiff -u before.bz2 after.bz2
```

## Usage

```
bzdiff [OPTION]... FILE [FILE]
```

With one operand, compare a bzip2 file and the plain file named without its suffix. The suffixes are `.bz2` and `.bz`, and `.tbz2` and `.tbz`, which stand for `.tar`. A name without one of them selects the plain file, and `.bz2` is added to find the bzip2 file.

With two operands, expand each one that has such a suffix or holds bzip2 data, and run `diff` on the results. Use a dash to read standard input.

The comparison runs on pipes. Messages from diff can name a pipe or standard input instead of the original file. File names are data. No shell sees them, and no temporary file is written.

## Options

Options go to diff and may follow operands. Use `--` to end option processing.

- **`-u`**, **`-L LABEL`**\
  Show a unified diff. Give `-L` twice to label both sides.

- **`-i`**, **`-w`**\
  Ignore case or white space.

- **`-q`**\
  Report whether the inputs differ without listing changes.

- **`-v`**, **`--version`**, **`--help`**\
  Show the version or a summary, then exit.

## Exit status

Return 0 for equal inputs, 1 for differences, or 2 for trouble. A missing file or a wrong number of operands is described on standard output with status 1, as in bzip2 1.0.8. There is one exception. When the only operand is a bzip2 file and its plain file is missing, diff reports that file on standard error with status 2. Damaged data gives status 2.

## Related

[bzcmp(1)](bzcmp.md), [bzip2(1)](bzip2.md), [diff(1)](diff.md), [zdiff(1)](zdiff.md)

[Manual page](../../userland/man/pages/man1/bzdiff.1) · [All commands](README.md)
