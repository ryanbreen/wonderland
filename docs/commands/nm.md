<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/nm.1. Do not edit it by hand. -->

# nm

List symbols in ELF objects.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in 40 of its [42 test cases](../../userland/nm/suite).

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
  Include the mapping symbols of Arm files, such as `$x` and `$d`.

- **`--synthetic`**\
  Include a name such as puts@plt for each entry of the procedure linkage table.

- **`-n`**, **`-r`**, **`-p`**, **`--size-sort`**\
  Order by value, reverse the sort, preserve table order, or sort by size.

- **`-A`**, **`-S`**, **`-C`**\
  Include file names, include nonzero sizes, or decode C++ and Rust names.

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

- **`-e`**\
  Accepted for compatibility, without effect.

- **`-X VALUE`**\
  Accepted for compatibility, without effect.

- **`--plugin FILE`**\
  Accepted, without effect, as gcc-nm gives it.

## Link-time optimization

For an object that GCC made with `-flto`, nm lists the names that the linker will see, and needs no plugin of the compiler for it. They have no value or size before the link.

An object made with `-ffat-lto-objects` has machine code too. What that defines beyond the list, such as a name from an asm statement, is shown as well, with its value.

## Exit status

1 when a file could not be read or has no list of names that can be read, and else 0. A damaged member of an archive is named in a message, and the names of the other members are listed.

## Related

[objdump(1)](objdump.md), [readelf(1)](readelf.md), [strip(1)](strip.md)

[Manual page](../../userland/man/pages/man1/nm.1) · [All commands](README.md)
