<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zcmp.1. Do not edit it by hand. -->

# zcmp

Compare compressed files byte by byte.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 6 of its [8 test cases](../../userland/zcmp/suite).

## Examples

Tell by the exit status alone whether two files have the same contents.

```sh
zcmp -s before.gz after.gz
```

## Usage

```
zcmp [OPTION]... FILE [FILE]
```

With two operands, expand each file whose name ends in `.gz`, `-gz`, .z, `-z`, .Z, `.tgz`, or `.taz` and run `cmp` on the results. It reads any other file itself. Use a dash to read standard input, which is expanded if compressed.  With one operand, strip the compression suffix to find the plain file. For example, a.z, a-gz, a-z, and a.tgz each select a. With a bare name, append `.gz` to find the compressed copy. The compressed copy comes first in the comparison. Input files are left intact.

The comparison runs on pipes. Messages from cmp can name a pipe or standard input instead of the original file.

## Options

Options may follow operands. Use `--` to end option processing.

- **`-s`**\
  Report the result by exit status alone.

- **`-n N`**, **`-i N`**\
  Compare at most N bytes or skip N initial bytes on each side.

- **`-l`**\
  List differing positions and byte values.

## Exit status

Return 0 for equal inputs, 1 for differences, or 2 for trouble.

## Related

[cmp(1)](cmp.md), [gzip(1)](gzip.md), [zdiff(1)](zdiff.md)

[Manual page](../../userland/man/pages/man1/zcmp.1) · [All commands](README.md)
