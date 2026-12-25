<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lzcmp.1. Do not edit it by hand. -->

# lzcmp

Compare the bytes of compressed files.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [13 test cases](../../userland/lzcmp/suite).

## Examples

Tell by the exit status alone whether two files have the same contents.

```sh
lzcmp -s old.lzma new
```

## Usage

```
lzcmp [OPTION]... FILE [FILE]
```

With one operand, which needs a compression suffix, compare the file and the plain file named without the suffix. A suffix such as `.txz` or `.tgz` stands for `.tar`.

With two operands, expand each one that has a compression suffix or holds xz or lzma data, and run `cmp` on the results. Use a dash to read standard input.

The suffix of a name selects its format: `.gz`, .z, .Z, `.tgz`, and `.taz` for gzip, `.bz2`, `.tbz`, and `.tbz2` for bzip2, `.lzo` and `.tzo` for lzop, `.zst` and `.tzst` for zstd, and `.lz4` for lz4. The rest, `.xz`, `.lzma`, `.lz`, `.txz`, and `.tlz`, are read by xz.

The comparison runs on pipes. Messages from cmp can name a pipe or standard input instead of the original file. The name of a pipe is `/dev/fd/N`. FreeBSD without fdescfs(4) has no such name above 2, and there it is a named pipe in a private directory under TMPDIR, which is gone at the end. File names are data. No shell sees them, and no temporary file is written.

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

Return 0 for equal inputs, 1 for differences, or 2 for trouble. A missing file, damaged data, or a wrong number of operands gives status 2.

## Related

[cmp(1)](cmp.md), [lzdiff(1)](lzdiff.md), [xz(1)](xz.md), [zcmp(1)](zcmp.md)

[Manual page](../../userland/man/pages/man1/lzcmp.1) · [All commands](README.md)
