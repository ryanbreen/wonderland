<!-- Written by `python3 scripts/command-pages.py` from userland/man/pages/man1/addr2line.1. Do not edit it by hand. -->

# addr2line

Map an ELF address to a source location.

Compared with **GNU Binutils 2.44**, the version in Debian 13, in 9 of its [10 test cases](../../userland/addr2line/suite).

> [!NOTE]
> **Limits:** The positions come from DWARF data, in the file or in the file that a debugging link names. Stabs are not read. Compressed debugging sections are expanded when they are needed, up to 1 GiB for one and 2 GiB for all. This command does not fetch debug information from servers.

## Examples

Name the function, the file, and the line of two addresses of a program.

```sh
addr2line -afCpi -e app 1200 1270
```

Do the same for an address within one section of an object file.

```sh
addr2line -j .text -e item.o 4
```

## Usage

```
addr2line [OPTIONS] [ADDRESS...]
```

Supply hexadecimal addresses, symbol names, or symbols followed by a plus sign and an offset. Without arguments, enter one address per line on standard input. Each answer gives the source path and line number. An unknown path appears as two question marks. An unknown line appears as zero, or as a question mark where the symbol table still names the function. An operand `@FILE` is replaced with the words in FILE.

## Options

- **`-e FILE`**, **`--exe=FILE`**\
  Read FILE instead of a.out.

- **`-j NAME`**, **`--section=NAME`**\
  Start counting at the beginning of section NAME. A symbol given by name keeps its own section.

- **`-a`**, **`--addresses`**\
  Print each input address in hexadecimal.

- **`-f`**, **`--functions`**\
  Include the function name when available.

- **`-C`**, **`--demangle[=STYLE]`**\
  Decode C++ and Rust names. STYLE is auto, gnu-v3, or rust.

- **`-i`**, **`--inlines`**\
  Follow an inline call back through its enclosing functions.

- **`-s`**, **`--basenames`**\
  Remove directories from file names.

- **`-p`**, **`--pretty-print`**\
  Keep the address, function, and location together on one line.

- **`-b FORMAT`**, **`--target=FORMAT`**\
  Accept the names of the ELF formats, such as elf64-littleaarch64. The file itself says which format it has.

- **`-r`**, **`-R`**\
  Raise or restore the nesting limit of names.

- **`-H`**, **`-V`**\
  Print usage or the version.

## Related

[c++filt(1)](c++filt.md), [nm(1)](nm.md), [readelf(1)](readelf.md)

[Manual page](../../userland/man/pages/man1/addr2line.1) · [All commands](README.md)
