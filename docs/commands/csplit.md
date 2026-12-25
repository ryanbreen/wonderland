<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/csplit.1. Do not edit it by hand. -->

# csplit

Cut a file into numbered pieces at line boundaries.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [25 test cases](../../userland/csplit/suite).

> [!NOTE]
> **Limits:** A bracket range that runs backward, such as \[b-a], is an error. The original takes it for a range without characters.

## Examples

Start a piece at every line beginning with BEGIN.

```sh
csplit -z log '/^BEGIN/' '{*}'
```

## Usage

```
csplit [OPTION]... FILE PATTERN...
```

Read FILE or use a dash for standard input. Each pattern finishes a piece. Write the remainder as a final piece. Print one byte count per output file.

A positive line number makes that line the start of the next piece. Enclose a basic regular expression in slashes to cut before a matching line. Use percent signs instead to discard the piece before the cut. Append a signed line offset to adjust either cut.

Follow a pattern with {N} for N further cuts or {\*} to continue through the input. Repeating a line number advances by that many lines.

Line numbers cannot go back: a smaller one than the one before it is an error, and nothing is written. The same number twice is allowed, with a warning, and gives an empty piece. So does a number that an expression in front of it has passed already.

## Options

- **`-f TEXT`**\
  Use TEXT in place of the default xx prefix.

- **`-n N`**\
  Pad sequence numbers with zeros to at least N digits. The default is two.

- **`-z`**\
  Omit empty output files and keep the numbering consecutive. A file that is already at a number that stays unused is left alone, where the original removes it.

- **`-s`**, **`-q`**\
  Suppress the byte counts.

- **`-k`**\
  Keep the pieces written before an error or a signal such as that of Control-C. Without this option, either removes them, but not a file that another program has put in the place of one.

- **`--suppress-matched`**\
  Skip the boundary line at each cut.

## Notes

A piece never replaces the input: csplit stops with an error instead, and the input keeps its text. The original empties the file, and removes it if a pattern is not found.

[Manual page](../../userland/man/pages/man1/csplit.1) · [All commands](README.md)
