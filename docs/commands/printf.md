<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/printf.1. Do not edit it by hand. -->

# printf

Format arguments as text and numbers.

Compared with **GNU Coreutils 9.7**, the version in Debian 13, in all of its [34 test cases](../../userland/printf/suite).

> [!NOTE]
> **Limits:** A floating point value has the 113 bits of a long double of 64-bit ARM, about 34 digits, on each kind of processor. The original has the 64 bits of the x86 format on an x86 processor, and shows them in another way with %a.
>
> Output goes to the standard stream. Shell variable assignment with `-v` is not provided.

## Examples

Print a number with leading zeros, and a word.

```sh
printf '%04d %s\n' 7 apples
```

## Usage

```
printf FORMAT [VALUE]...
```

Reuse FORMAT until the values run out. Include \\n for a newline. Use digits or \* for width and precision and a position such as %2\$s to select a value.

## Options

- **`%s`**, **`%c`**, **`%b`**, **`%q`**\
  Write text, one byte, escape-expanded text or a shell-quoted value. A doubled percent sign prints one percent sign.

- **`%d`**, **`%o`**, **`%x`**, **`%f`**, **`%e`**, **`%g`**\
  Print decimal, octal, or hexadecimal integers, or format floating point values in fixed, exponential, or general notation. %a shows their bits in hexadecimal.

- **`Escapes`**\
  Use \\t for tab, \\xHH for a byte, \\uHHHH for a Unicode value and \\c to stop.

## Environment

- **`LC_ALL`**, **`LC_CTYPE`**, **`LANG`**\
  The first one that is not empty sets what a character is. In `C` and `POSIX`, and without any of them, each byte is one, and those outside ASCII are printed by %q and in messages as octal escapes, and by \\uHHHH as the escape. Otherwise text is UTF-8, also under a name that the original does not find installed and reads as C.

- **`LC_ALL`**, **`LC_NUMERIC`**, **`LANG`**\
  The first one that is not empty names the locale. Its decimal mark is that of the output. A number among the values can have this mark or a point. The flag ', as in %'d, puts the marks of the locale between groups of digits. [locale(1)](locale.md) says where the files of a locale are. If they are not installed, numbers are those of the C locale.

## Related

[echo(1)](echo.md)

[Manual page](../../userland/man/pages/man1/printf.1) · [All commands](README.md)
