<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/lzmadec.1. Do not edit it by hand. -->

# lzmadec

Expand `.lzma` files to standard output.

Compared with **XZ Utils 5.8.1**, the version in Debian 13, in all of its [32 test cases](../../userland/lzmadec/suite).

> [!NOTE]
> **Limitations:** The sum of the literal context and literal position bits must be at most four, as for xz.

## Examples

Count the lines of a compressed file.

```sh
lzmadec notes.lzma | wc -l
```

## Usage

```
lzmadec [OPTION]... [FILE]...
```

Expand each `.lzma` file in turn and write the data to standard output. A dash or no operands reads standard input. Input files stay in place. Each file holds one stream with an end marker or a stored size. The format has no checksum, so some damage goes unnoticed.

Only this format is read, and no option comes from `XZ_DEFAULTS` or `XZ_OPT`. lzmadec stops at the first failure. The data before the fault may already be written, so check the exit status before using the result.

## Options

- **`-d`**, **`--decompress`**, **`--uncompress`**, **`-k`**, **`--keep`**, **`-c`**, **`--stdout`**, **`--to-stdout`**, **`-Q`**, **`--no-warn`**\
  Accepted for compatibility with xz. They select what lzmadec always does.

- **`-q`**, **`--quiet`**\
  Give this twice to hide errors. Wrong options are still reported.

- **`-h`**, **`--help`**, **`-V`**, **`--version`**\
  Show a summary or the version, then exit.

## Exit status

Return 0 if every file was expanded, or 1 for an error.

## Related

[lzcat(1)](lzcat.md), [xz(1)](xz.md), [xzdec(1)](xzdec.md)

[Manual page](../../userland/man/pages/man1/lzmadec.1) · [All commands](README.md)
