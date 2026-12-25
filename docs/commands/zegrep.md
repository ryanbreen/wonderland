<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/zegrep.1. Do not edit it by hand. -->

# zegrep

Search compressed text with extended regular expressions.

Compared with **GNU Gzip 1.13**, the version in Debian 13, in all of its [2 test cases](../../userland/zegrep/suite).

## Examples

Find either of two words in a compressed log, with line numbers.

```sh
zegrep -n '(error|warning):' log.gz
```

## Usage

```
zegrep [GREP-OPTION]... [PATTERN] [FILE]...
```

Read each file through the gzip decoder and search the result with `grep`. The initial matcher is grep `-E`. Parentheses group alternatives, and a vertical bar separates them. A dash or an empty file list reads standard input. Plain data passes through unchanged. Input files stay in place.

## Options

Options may follow operands. Use `--` to end option processing.

- **`-e PATTERN`**, **`-f FILE`**\
  Supply one or more patterns instead of a positional pattern. Use `-f` `-` to read patterns from standard input.

- **`-H`**, **`-h`**\
  Show or hide the original file name on each line. Names appear by default when you supply several files.

- **`-i`**, **`-n`**, **`-c`**, **`-l`**, **`-q`**\
  Ignore case, number lines, count matching lines, list matching files, or suppress output. Other search options are described in [grep(1)](grep.md).

Recursive search, directory actions, inclusion and exclusion filters, and NUL modes are unsupported. Use `--` before a pattern starting with a dash.

## Environment

`GREP` selects the search executable. It can hold options, separated by white space.

## Exit status

Return 0 for a match, 1 for no matches, or 2 for an error. Of a ZIP file with several entries only the first is searched, with a warning. No match in it is then an error, where the reference says nothing and returns 1.

## Related

[grep(1)](grep.md), [gzip(1)](gzip.md), [zgrep(1)](zgrep.md)

[Manual page](../../userland/man/pages/man1/zegrep.1) · [All commands](README.md)
