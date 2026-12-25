<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lzgrep.1. Do not edit it by hand. -->

# lzgrep

Search compressed or plain files for matching lines.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [11 test cases](../../userland/lzgrep/suite).

## Examples

Find the lines that start with error in a compressed log, with their numbers.

```sh
lzgrep -n '^error' log.lzma
```

## Usage

```
lzgrep [GREP-OPTION]... [PATTERN] [FILE]...
```

Expand each file and search the result with `grep`. The suffix of a name selects its format: `.gz`, .z, .Z, `.tgz`, and `.taz` for gzip, `.bz2`, `.tbz`, and `.tbz2` for bzip2, `.lzo` and `.tzo` for lzop, `.zst` and `.tzst` for zstd, and `.lz4` for lz4. Any other file is read as xz, lzma, or lzip data, or as plain text. Patterns use basic regular expressions unless a matcher option selects another syntax. A dash or an empty file list reads standard input. Input files stay in place.

File names are data. No shell sees them, so a name can hold spaces, newlines, quotes, or any other character.

## Options

Options may follow operands. Use `--` to end option processing.

- **`-e PATTERN`**, **`-f FILE`**\
  Supply one or more patterns instead of a positional pattern. Use `-f` `-` to read patterns from standard input.

- **`-H`**, **`-h`**\
  Show or hide the file name on each line. Names appear by default when you supply several files.

- **`-i`**, **`-n`**, **`-c`**, **`-l`**, **`-v`**, **`-q`**\
  Ignore case, number lines, count matching lines, list matching files, select the lines that do not match, or suppress output. Other search options are described in [grep(1)](grep.md).

- **`-V`**, **`--version`**, **`--help`**\
  Show the version or a summary, then exit.

Recursive search, directory actions, inclusion and exclusion filters, and NUL modes are unsupported.

## Environment

`GREP` selects the search command. It can hold options, separated by white space, and then replaces the initial matcher.

## Exit status

Return 0 if some file has a match, 1 if none has, or 2 for an error, which includes a missing file and damaged data.

## Related

[grep(1)](grep.md), [lzegrep(1)](lzegrep.md), [lzfgrep(1)](lzfgrep.md), [xz(1)](xz.md), [zgrep(1)](zgrep.md)

[Manual page](../../userland/man/pages/man1/lzgrep.1) · [All commands](README.md)
