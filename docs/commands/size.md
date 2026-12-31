<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/size.1. Do not edit it by hand. -->

# size

Measure ELF section sizes.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in all of its [15 test cases](../../userland/size/suite).

> [!NOTE]
> **Limits:** This command reads ELF files, plain bytes with `--target=binary`, and no other format.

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
  Accept the names of the ELF formats, such as elf64-littleaarch64, and binary. An ELF file itself says which format it has, so an ELF name changes nothing in the report. With binary, any file is one section of data.

## Related

[nm(1)](nm.md), [objdump(1)](objdump.md), [readelf(1)](readelf.md)

[Manual page](../../userland/man/pages/man1/size.1) · [All commands](README.md)
