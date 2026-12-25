<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/bzgrep.1. Do not edit it by hand. -->

# bzgrep

Search bzip2 or plain files for matching lines.

Compared with **bzip2 1.0.8**, the version in Debian 13, in all of its [37 test cases](../../userland/bzgrep/suite).

## Examples

Find the lines that start with error in a compressed log, with their numbers.

```sh
bzgrep -n '^error' log.bz2
```

## Usage

```
bzgrep [GREP-OPTION]... [PATTERN] [FILE]...
```

Expand each bzip2 file and search the result with `grep`. Any other file is searched as it is. The contents decide, not the name. Patterns use basic regular expressions unless a matcher option selects another syntax. A dash or an empty file list reads standard input. Input files stay in place.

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

Recursive search, directory actions, and inclusion and exclusion filters are unsupported.

## Environment

`GREP` selects the search command. It can hold options, separated by white space, and then replaces the initial matcher.

## Exit status

Return 0 if every file has a match, 1 if some file has none, or 2 for an error. With `-L`, return 0 unless there is an error. A file that does not open is reported and counts as a file without a match. Damaged data is an error.

## Related

[bzegrep(1)](bzegrep.md), [bzfgrep(1)](bzfgrep.md), [bzip2(1)](bzip2.md), [grep(1)](grep.md), [zgrep(1)](zgrep.md)

[Manual page](../../userland/man/pages/man1/bzgrep.1) · [All commands](README.md)
