<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zgrep.1. Do not edit it by hand. -->

# zgrep

Search plain or compressed files for matching lines.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in 33 of its [38 test cases](../../userland/zgrep/suite).

## Examples

Find the lines that start with error in a compressed log, with their numbers.

```sh
zgrep -n '^error' log.gz
```

## Usage

```
zgrep [GREP-OPTION]... [PATTERN] [FILE]...
```

Read each file through the gzip decoder and search the result with `grep`. Patterns use basic regular expressions unless a matcher option selects another syntax. A dash or an empty file list reads standard input. Plain data passes through unchanged. Input files stay in place.

## Options

Options may follow operands. Use `--` to end option processing.

- **`-e PATTERN`**, **`-f FILE`**\
  Supply one or more patterns instead of a positional pattern. Use `-f` `-` to read patterns from standard input.

- **`-H`**, **`-h`**\
  Show or hide the original file name on each line. Names appear by default when you supply several files.

- **`-i`**, **`-n`**, **`-c`**, **`-l`**, **`-q`**\
  Ignore case, number lines, count matching lines, list matching files, or suppress output.

- **`-E`**, **`-F`**, **`-G`**, **`-P`**\
  Read the pattern as an extended, fixed, basic, or Perl expression.

- **`-v`**, **`-w`**, **`-x`**, **`-o`**\
  Select lines that do not match, whole words, or whole lines, or print only the matching text.

- **`-A N`**, **`-B N`**, **`-C N`**, **`-m N`**\
  Show lines after, before, or around each match, or stop after N matches.

These and the other search options work as [grep(1)](grep.md) describes. Recursive search, directory actions, inclusion and exclusion filters, and NUL modes are unsupported. Use `--` before a pattern starting with a dash.

## Environment

`GREP` selects the search executable. It can hold options, separated by white space.

## Exit status

Return 0 for a match, 1 for no matches, or 2 for an error. Of a ZIP file with several entries only the first is searched, with a warning. No match in it is then an error, where the reference says nothing and returns 1.

## Related

[grep(1)](grep.md), [gzip(1)](gzip.md), [zegrep(1)](zegrep.md), [zfgrep(1)](zfgrep.md)

[Manual page](../../userland/man/pages/man1/zgrep.1) · [All commands](README.md)
