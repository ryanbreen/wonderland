<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nl.1. Do not edit it by hand. -->

# nl

Number selected lines by page section.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [17 test cases](../../userland/nl/suite).

> [!NOTE]
> **Limits:** Only the first mistake in the options is reported. The original names each of them.

## Examples

Number all lines, with four digits.

```sh
nl -ba -nrz -w4 notes
```

## Usage

```
nl [OPTION]... [FILE]...
```

Number nonempty body lines by default. A section delimiter repeated three, two or one times on a line starts a header, body or footer respectively.

## Options

- **`-b STYLE`**, **`-h STYLE`**, **`-f STYLE`**\
  Choose body, header or footer numbering. Use a for all, t for nonempty, n for none or p followed by a basic regular expression.

- **`-d TEXT`**, **`-p`**\
  Set the delimiter (normally \\:) or continue numbering across pages.

- **`-v N`**, **`-i N`**, **`-l N`**\
  Choose the starting number, increment or number of adjacent blank lines counted as one.

- **`-n STYLE`**, **`-w N`**, **`-s TEXT`**\
  Align left with ln, right with rn or right with zero padding with rz. Set the field width and the following separator.

## Related

[cat(1)](cat.md)

[Manual page](../../userland/man/pages/man1/nl.1) · [All commands](README.md)
