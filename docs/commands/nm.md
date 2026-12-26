<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nm.1. Do not edit it by hand. -->

# nm

List symbols in ELF objects.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in 31 of its [32 test cases](../../userland/nm/suite).

> [!NOTE]
> **What's missing:** 32-bit and big-endian files.
>
> **Limits:** This command reads little-endian ELF64 files. It has no plugins, so the symbols of objects for link-time optimization are those of their symbol table.

## Examples

List the symbols that a program looks for elsewhere.

```sh
nm -u app.o
```

## Usage

```
nm [OPTIONS] [FILE ...]
```

Read the ordinary symbol table of each file in name order. Archive members have separate symbol lists. With no file operands, read a.out. A single @ marks a required or hidden version. Two mark a default definition. A lower-case letter usually indicates a local symbol. An operand `@FILE` is replaced with the words in FILE.

## Options

- **`-s`**, **`--print-armap`**\
  List symbols and their owning members from the archive index first.

- **`--with-symbol-versions`**, **`--without-symbol-versions`**\
  Show or suppress dynamic symbol version suffixes. The default is to show them.

- **`-D`**, **`-g`**, **`-u`**, **`-U`**, **`-W`**\
  Select dynamic symbols, external names, undefined references, definitions, or nonweak symbols.

- **`-a`**, **`--debug-syms`**\
  Include the symbols that name sections and source files.

- **`--special-syms`**\
  Include the mapping symbols of AArch64, such as `$x` and `$d`.

- **`--synthetic`**\
  Include a name such as puts@plt for each entry of the procedure linkage table.

- **`-n`**, **`-r`**, **`-p`**, **`--size-sort`**\
  Order by value, reverse the sort, preserve table order, or sort by size.

- **`-A`**, **`-S`**, **`-C`**\
  Include file names, include nonzero sizes, or decode Itanium C++ names.

- **`-l`**, **`--line-numbers`**\
  Add the source file and line of each symbol, from DWARF debugging data.

- **`-f FORMAT`**, **`--format=FORMAT`**\
  Choose the bsd, sysv, posix, or just-symbols layout.

- **`-B`**, **`-P`**, **`-j`**\
  Use the default columns, use portable columns, or emit only names.

- **`-t d|o|x`**\
  Print values in decimal, octal, or hexadecimal.

- **`--ifunc-chars=CHARS`**\
  Use the first character as the class of a global indirect function, and the second as the class of a local one. With one character, a local one is still i.

- **`--no-demangle`**, **`--recurse-limit`**, **`--no-recurse-limit`**\
  Keep names as they are stored, or choose how deeply `-C` may decode them.

- **`--unicode=METHOD`**\
  Show characters outside ASCII as they are (default or locale), as code points (escape), as bytes (hex), marked as invalid (invalid), or in color on a terminal (highlight).

- **`--target=NAME`**\
  Name the object format. An ELF file of another format than the one named is still read as what it is.

- **`--quiet`**\
  Do not report files without symbols.

- **`-e`**, **`-X VALUE`**\
  Accepted for compatibility, without effect.

## Related

[objdump(1)](objdump.md), [readelf(1)](readelf.md), [strip(1)](strip.md)

[Manual page](../../userland/man/pages/man1/nm.1) · [All commands](README.md)
