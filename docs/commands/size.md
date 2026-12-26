<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/size.1. Do not edit it by hand. -->

# size

Measure ELF section sizes.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in 10 of its [11 test cases](../../userland/size/suite).

> [!NOTE]
> **What's missing:** 32-bit and big-endian files.
>
> **Limits:** This command reads little-endian ELF64 files, and archives of them. It reads no other format, so `--target=binary` is refused.

## Examples

Show how much code and data a program has.

```sh
size app
```

## Usage

```
size [OPTIONS] [FILE ...]
```

Read a.out when no file is specified. For an archive, give each object a separate report with the archive name. Combined totals include every member. The Berkeley report counts read-only data with text and gives a total in two bases.

## Options

- **`-A`**\
  Print section names, sizes, and addresses with a total for each file.

- **`-B`**, **`-G`**\
  Use Berkeley columns or the GNU layout, which groups read-only data with writable data.

- **`-x`**, **`-o`**, **`-d`**\
  Choose hexadecimal, octal, or decimal output.

- **`-t`**\
  Append combined totals in a one-line report.

- **`--common`**\
  Include tentative definitions in the uninitialized storage count.

- **`--target=NAME`**\
  Accept the names of the ELF formats, such as elf64-littleaarch64, and refuse any other. The file itself says which format it has, so NAME changes nothing in the report.

## Related

[nm(1)](nm.md), [objdump(1)](objdump.md), [readelf(1)](readelf.md)

[Manual page](../../userland/man/pages/man1/size.1) · [All commands](README.md)
