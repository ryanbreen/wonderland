<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/split.1. Do not edit it by hand. -->

# split

Divide a stream into named pieces.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in 41 of its [42 test cases](../../userland/split/suite).

> [!NOTE]
> **Limits:** `-n` l/CHUNKS makes as many files as it names, also where there are more of them than bytes. The original can go on to the last name that there is, and then fails.

## Examples

Cut a file into pieces of 500 lines: part-00, part-01, and so on.

```sh
split -l 500 -d data part-
```

## Usage

```
split [OPTION]... [INPUT [PREFIX]]
```

Read standard input by default. Write groups of 1000 lines under names starting with x unless a different size or prefix is given.

## Options

- **`-l N`**, **`-b SIZE`**, **`-C SIZE`**\
  Count lines, cut at byte boundaries, or fit complete lines into a byte limit when possible. Digits among the letters of an option word, as in `-3` and `-d3`, are the old form of `-l`.

- **`-n [l/|r/][K/]N`**\
  Divide into N pieces by size. Use l/ to align records or r/ to distribute them cyclically. K/ selects a single piece.

- **`-t SEP`**, **`-u`**, **`-e`**\
  Change the record separator, flush each record, or suppress empty pieces.

- **`-a N`**, **`-d`**, **`-x`**\
  Set suffix length or select decimal or hexadecimal digits. `--numeric-suffixes=FROM` and `--hex-suffixes=FROM` choose the start. `--additional-suffix=TEXT` appends more text.

- **`--filter=COMMAND`**, **`--verbose`**\
  Pipe each part to COMMAND with FILE set to its name. Request name reports with `--verbose`. On a terminal, the report of a command comes before what it writes. Elsewhere the reports come when there are 4096 bytes of them, and at the end.

## Notes

A piece never replaces the input, even if the input is a file on standard input: split stops with an error before that file changes.

With `-n`, suffixes have room for the last piece. The original counts only the digits of the start or of the number of pieces, so that `-n` 12 with `--numeric-suffixes=95` ends with an error after five pieces. A start that has the letters of another base, as in `--hex-suffixes=a` `-d`, is an error, and with `-x` after it the count goes on from the start. The original writes names with other characters there.

With `--hex-suffixes=f`, x10 comes after x0f. The names of the original go on with other letters after a start that has one.

## Related

[cat(1)](cat.md)

[Manual page](../../userland/man/pages/man1/split.1) · [All commands](README.md)
