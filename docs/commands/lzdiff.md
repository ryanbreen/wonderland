<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lzdiff.1. Do not edit it by hand. -->

# lzdiff

Show line differences between compressed files.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [13 test cases](../../userland/lzdiff/suite).

## Examples

Show what changed between two compressed files.

```sh
lzdiff -u before.lzma after.lzma
```

## Usage

```
lzdiff [OPTION]... FILE [FILE]
```

With one operand, which needs a compression suffix, compare the file and the plain file named without the suffix. A suffix such as `.txz` or `.tgz` stands for `.tar`.

With two operands, expand each one that has a compression suffix or holds xz or lzma data, and run `diff` on the results. Use a dash to read standard input.

The suffix of a name selects its format: `.gz`, .z, .Z, `.tgz`, and `.taz` for gzip, `.bz2`, `.tbz`, and `.tbz2` for bzip2, `.lzo` and `.tzo` for lzop, `.zst` and `.tzst` for zstd, and `.lz4` for lz4. The rest, `.xz`, `.lzma`, `.lz`, `.txz`, and `.tlz`, are read by xz.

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

Return 0 for equal inputs, 1 for differences, or 2 for trouble. A missing file, damaged data, or a wrong number of operands gives status 2.

## Related

[diff(1)](diff.md), [lzcmp(1)](lzcmp.md), [xz(1)](xz.md), [zdiff(1)](zdiff.md)

[Manual page](../../userland/man/pages/man1/lzdiff.1) · [All commands](README.md)
