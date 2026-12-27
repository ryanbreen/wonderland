<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/xzdec.1. Do not edit it by hand. -->

# xzdec

Expand `.xz` files to standard output.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [32 test cases](../../userland/xzdec/suite).

## Examples

Count the lines of a compressed file.

```sh
xzdec notes.xz | wc -l
```

## Usage

```
xzdec [OPTION]... [FILE]...
```

Expand each `.xz` file in turn and write the data to standard output. A dash or no operands reads standard input. Input files stay in place. A file can hold several streams, with padding between them. Every integrity check is verified.

Only this format is read, and no option comes from `XZ_DEFAULTS` or `XZ_OPT`. xzdec stops at the first failure. The data before the fault may already be written, so check the exit status before using the result. Code that a filter for a processor changed has its true addresses up to the damage, where the reference writes some that the filter did not change back. A file that is cut off in such code lacks up to 15 of the last bytes before the cut, as with the reference.

## Options

- **`-d`**, **`--decompress`**, **`--uncompress`**, **`-k`**, **`--keep`**, **`-c`**, **`--stdout`**, **`--to-stdout`**, **`-Q`**, **`--no-warn`**\
  Accepted for compatibility with xz. They select what xzdec always does.

- **`-q`**, **`--quiet`**\
  Give this twice to hide errors. Wrong options are still reported.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Show a summary or the version, then exit.

## Exit status

Return 0 if every file was expanded, or 1 for an error.

## Related

[lzmadec(1)](lzmadec.md), [xz(1)](xz.md), [xzcat(1)](xzcat.md)

[Manual page](../../userland/man/pages/man1/xzdec.1) · [All commands](README.md)
